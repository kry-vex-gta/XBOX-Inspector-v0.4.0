//! Texture placement and staging reuse inside the single [`MemoryPool`].
//!
//! Stage 2 node: the residency work of `kelvaroq` (`native/kelvaroq-render`),
//! carried in as `xbs-render` and bound here to the one memory owner Stage 1
//! built. The pool keeps the budget; this module keeps the *policy* inside it:
//!
//! - one placed heap per run ([`HeapRanges`]), so a texture costs a placement
//!   instead of a committed resource;
//! - staging buffers by size class, reused instead of created per upload
//!   ([`xbs_render::upload_pool`]);
//! - the dirty set of a resource as bounded, merged ranges
//!   ([`DirtyRanges`]) rather than one span from first to last byte;
//! - the residency probe of a texture as 64 KiB block samples
//!   ([`xbs_render::residency`]) with the page-granular address it asks for.
//!
//! All of it is accounting and policy: no method here calls the device, which
//! is what lets every rule be tested without a GPU.

use std::collections::BTreeMap;

use uee_core::Result;
use xbs_render::dirty_ranges::DirtyRanges;
use xbs_render::heap_ranges::HeapRanges;
use xbs_render::residency;
use xbs_render::upload_pool::{class, Pool};

use crate::memory::{Allocation, MemoryPool, PageClass};

/// Ranges kept per resource before the dirty set starts bridging gaps.
pub const DIRTY_RANGES: usize = 256;

/// Bytes of staging buffers kept for reuse, per run.
pub const STAGING_LIMIT: u64 = 256 << 20;

/// A range inside the placed heap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slot {
    /// Offset in the heap, not a GPU virtual address.
    pub offset: u64,
    pub len: u64,
    pub align: u64,
}

/// A staging buffer that came from the pool, with the capacity it was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Staging {
    pub allocation: Allocation,
    pub capacity: u64,
}

/// Observable state of the placement layer, written into reports.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlacementStats {
    pub heap_bytes: u64,
    pub heap_used: u64,
    pub placed: usize,
    pub staging_bytes: u64,
    pub dirty_ranges: usize,
    pub residency_samples: u64,
    pub resident_bytes: u64,
}

/// One placed heap, one staging pool, one dirty set.
pub struct Residency {
    heap: HeapRanges,
    heap_allocation: Allocation,
    staging: Pool<u64>,
    dirty: BTreeMap<u64, DirtyRanges<DIRTY_RANGES>>,
    placed: usize,
    samples: u64,
    resident: u64,
}

impl Residency {
    /// Reserve the heap from the pool and start the placement layer over it.
    /// The heap lives as long as the run, like the pool's other persistent
    /// allocations, and is the only reservation this module makes.
    pub fn new(pool: &mut MemoryPool, heap_bytes: u64) -> Result<Self> {
        let heap_allocation = pool.reserve(PageClass::ShaderVisible, heap_bytes)?;
        Ok(Self {
            heap: HeapRanges::new(heap_bytes),
            heap_allocation,
            staging: Pool::new(STAGING_LIMIT),
            dirty: BTreeMap::new(),
            placed: 0,
            samples: 0,
            resident: 0,
        })
    }

    pub fn heap_bytes(&self) -> u64 {
        self.heap.size()
    }

    pub fn heap_used(&self) -> u64 {
        self.heap.used()
    }

    /// Reserve `bytes` at `align` (a power of two) in the heap. `None` when the
    /// heap has no such hole; the caller decides whether that is a smaller
    /// heap or a fatal allocation, so nothing is silently evicted.
    pub fn place(&mut self, bytes: u64, align: u64) -> Option<Slot> {
        let offset = self.heap.alloc(bytes, align)?;
        self.placed += 1;
        Some(Slot {
            offset,
            len: bytes,
            align,
        })
    }

    /// Give a placed range back. The neighbours merge, so a frame of textures
    /// released in any order leaves the heap whole again.
    pub fn release(&mut self, slot: Slot) {
        self.heap.release(slot.offset, slot.len);
        self.placed = self.placed.saturating_sub(1);
    }

    /// A staging buffer of `bytes`, from the pool when one of the class is
    /// kept, otherwise reserved from the pool. The buffer is charged to the
    /// pool's per-frame upload class, as Stage 1 accounted uploads.
    pub fn staging(&mut self, pool: &mut MemoryPool, bytes: u64) -> Result<Staging> {
        let capacity = class(bytes);
        let allocation = pool.reserve(PageClass::Upload, capacity)?;
        if let Some(kept) = self.staging.take(bytes) {
            debug_assert!(kept <= capacity);
        }
        Ok(Staging {
            allocation,
            capacity,
        })
    }

    /// Keep a staging buffer for the next upload of its class. The pool
    /// releases the accounting either way; the memory itself is what is kept.
    pub fn recycle(&mut self, pool: &mut MemoryPool, staging: Staging) {
        pool.release(staging.allocation.id);
        // The kept value is the class size; the buffer is reused by class, so
        // what matters is the class, not which reservation it came from.
        let _ = self.staging.give(staging.capacity, staging.capacity);
    }

    /// Drop the kept staging buffers (end of a scene, or a lower limit).
    pub fn trim_staging(&mut self, limit: u64) -> usize {
        self.staging.set_limit(limit).len()
    }

    /// Record that `[start, start + len)` of `resource` changed. Returns true
    /// when the bounded set had to bridge a clean gap to hold every byte.
    pub fn mark_changed(&mut self, resource: u64, start: u64, len: u64) -> bool {
        if len == 0 {
            return false;
        }
        self.dirty
            .entry(resource)
            .or_default()
            .insert(start, start.saturating_add(len))
    }

    /// Next residency pass: the merged ranges of every resource, smallest
    /// representation first, and the byte count they cover.
    pub fn take_dirty(&mut self) -> (Vec<(u64, u64, u64)>, u64) {
        let dirty = std::mem::take(&mut self.dirty);
        let mut out = Vec::new();
        let mut bytes = 0;
        for (resource, ranges) in dirty {
            for (start, end) in ranges.into_ranges() {
                bytes += end - start;
                out.push((resource, start, end - start));
            }
        }
        (out, bytes)
    }

    /// Bytes of `[start, start + len)` whose 64 KiB blocks the probe reports
    /// mapped. The probe is handed whole pages, the granularity the OS answers
    /// at, and is never asked for a byte the caller may then dereference:
    /// this is an estimate for placement, not a licence to read title memory.
    pub fn resident_bytes(
        &mut self,
        start: u64,
        len: u64,
        mut probe: impl FnMut(&[usize], &mut [bool]),
    ) -> u64 {
        let (Ok(start), Ok(len)) = (usize::try_from(start), usize::try_from(len)) else {
            return 0;
        };
        let mut batches = 0u64;
        let bytes = residency::mapped_block_bytes(start, len, |addresses, mapped| {
            batches += 1;
            probe(addresses, mapped);
        });
        self.samples += batches;
        self.resident += bytes;
        bytes
    }

    pub fn stats(&self) -> PlacementStats {
        PlacementStats {
            heap_bytes: self.heap.size(),
            heap_used: self.heap.used(),
            placed: self.placed,
            staging_bytes: self.staging.bytes(),
            dirty_ranges: self.dirty.values().map(DirtyRanges::len).sum(),
            residency_samples: self.samples,
            resident_bytes: self.resident,
        }
    }

    /// The pool reservation the heap is accounted as, for reports.
    pub fn heap_allocation(&self) -> Allocation {
        self.heap_allocation
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::DEFAULT_VRAM_BUDGET;

    const K64: u64 = 64 << 10;

    fn residency(heap: u64) -> (MemoryPool, Residency) {
        let mut pool = MemoryPool::new(DEFAULT_VRAM_BUDGET);
        let residency = Residency::new(&mut pool, heap).unwrap();
        (pool, residency)
    }

    #[test]
    fn the_heap_is_one_pool_reservation_and_placements_stay_inside_it() {
        let (pool, mut residency) = residency(4 * K64);
        assert_eq!(residency.heap_allocation().len, 4 * K64);
        assert_eq!(
            pool.reserved(),
            4 * K64,
            "the pool is charged once, not per texture"
        );
        assert_eq!(residency.place(0, K64), None, "a zero-byte placement");
        assert_eq!(
            residency.place(1, 3),
            None,
            "an alignment that is not a power of two"
        );
        let a = residency.place(K64, K64).unwrap();
        let b = residency.place(2 * K64, K64).unwrap();
        assert_eq!((a.offset, b.offset), (0, K64));
        assert_eq!(residency.heap_used(), 3 * K64);
        assert_eq!(residency.place(2 * K64, K64), None, "the heap is full");
        assert_eq!(
            pool.reserved(),
            4 * K64,
            "a refused placement charges nothing"
        );
    }

    #[test]
    fn released_placements_merge_back_into_one_hole() {
        let (pool, mut residency) = residency(4 * K64);
        let slots: Vec<_> = (0..4).map(|_| residency.place(K64, K64).unwrap()).collect();
        assert_eq!(residency.place(1, 1), None);
        residency.release(slots[1]);
        residency.release(slots[2]);
        assert_eq!(residency.place(2 * K64, K64).unwrap().offset, K64);
        for slot in [slots[0], slots[3]] {
            residency.release(slot);
        }
        assert_eq!(residency.heap_used(), 2 * K64);
        residency.release(Slot {
            offset: K64,
            len: 2 * K64,
            align: K64,
        });
        assert_eq!(residency.heap_used(), 0);
        assert_eq!(
            residency.place(4 * K64, K64).unwrap().offset,
            0,
            "one hole again"
        );
        assert_eq!(residency.stats().placed, 1);
        assert_eq!(pool.reserved(), 4 * K64);
    }

    #[test]
    fn staging_is_reused_by_class_and_charged_to_the_frame() {
        let (mut pool, mut residency) = residency(K64);
        let first = residency.staging(&mut pool, 100_000).unwrap();
        assert_eq!(first.capacity, class(100_000));
        assert_eq!(pool.stats().live_allocations, 2, "heap + one staging");
        residency.recycle(&mut pool, first);
        assert_eq!(
            pool.stats().live_allocations,
            1,
            "the frame's charge is released"
        );
        assert_eq!(
            residency.stats().staging_bytes,
            class(100_000),
            "the memory is kept"
        );
        let second = residency.staging(&mut pool, 100_000).unwrap();
        assert_eq!(second.capacity, first.capacity);
        assert_eq!(pool.stats().live_allocations, 2);
        assert_eq!(
            residency.stats().staging_bytes,
            0,
            "the kept buffer is in use again, not still kept"
        );
        residency.recycle(&mut pool, second);
        assert_eq!(
            residency.trim_staging(0),
            1,
            "the limit lets the kept buffer go"
        );
        assert_eq!(residency.stats().staging_bytes, 0);
    }

    #[test]
    fn a_staging_overflow_is_refused_by_the_pool_not_swallowed() {
        let mut pool = MemoryPool::new(2 * K64);
        let mut residency = Residency::new(&mut pool, K64).unwrap();
        let err = residency.staging(&mut pool, 4 * K64).unwrap_err();
        let text = err.detail().to_string();
        assert!(text.contains("budget"), "{text}");
        assert_eq!(pool.reserved(), K64, "the heap is still all there is");
        assert_eq!(residency.stats().staging_bytes, 0);
    }

    #[test]
    fn the_dirty_set_merges_in_any_order_and_keeps_holes() {
        let (_, mut residency) = residency(K64);
        assert!(!residency.mark_changed(7, 10, 10));
        assert!(!residency.mark_changed(7, 40, 10));
        assert!(
            !residency.mark_changed(7, 20, 10),
            "bridges 20..30 into the middle"
        );
        assert!(
            !residency.mark_changed(7, 0, 0),
            "a zero-length write is not a change"
        );
        let (ranges, bytes) = residency.take_dirty();
        assert_eq!(
            ranges,
            vec![(7, 10, 20), (7, 40, 10)],
            "the hole at 30..40 stays clean"
        );
        assert_eq!(bytes, 30);
        assert!(
            residency.take_dirty().0.is_empty(),
            "a pass consumes the set"
        );
    }

    #[test]
    fn a_full_dirty_set_bridges_the_smaller_gap_rather_than_dropping_bytes() {
        let (_, mut residency) = residency(K64);
        for i in 0..DIRTY_RANGES as u64 {
            residency.mark_changed(1, i * 100, 1);
        }
        assert!(residency.mark_changed(1, 100_000, 1), "the set is full");
        let (ranges, _) = residency.take_dirty();
        assert!(ranges.len() <= DIRTY_RANGES);
        assert!(
            ranges
                .iter()
                .any(|&(_, start, len)| start <= 100_000 && 100_000 < start + len),
            "the new write survives: {ranges:?}"
        );
    }

    #[test]
    fn residency_counts_only_blocks_the_probe_reports_mapped() {
        let (_, mut residency) = residency(K64);
        let len = 4 * K64;
        // Every other 64 KiB block is mapped.
        let bytes = residency.resident_bytes(0, len, |addresses, mapped| {
            for (&address, out) in addresses.iter().zip(mapped) {
                *out = (address / K64 as usize) % 2 == 0;
            }
        });
        assert_eq!(bytes, 2 * K64);
        let stats = residency.stats();
        assert_eq!(stats.residency_samples, 1);
        assert_eq!(stats.resident_bytes, 2 * K64);
        // An unmapped span counts nothing and does not error.
        assert_eq!(
            residency.resident_bytes(0, len, |_, mapped| mapped.fill(false)),
            0
        );
        // An empty range is not a probe.
        assert_eq!(
            residency.resident_bytes(0, 0, |_, _| panic!("empty range")),
            0
        );
    }

    #[test]
    fn a_placement_that_cannot_be_charged_is_refused_at_construction() {
        let mut pool = MemoryPool::new(K64);
        let err = match Residency::new(&mut pool, 2 * K64) {
            Ok(_) => panic!("a heap larger than the budget must be refused"),
            Err(error) => error,
        };
        assert!(err.detail().to_string().contains("budget"));
        assert_eq!(pool.reserved(), 0);
    }
}
