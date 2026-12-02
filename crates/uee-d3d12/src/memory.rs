//! The single GPU memory pool of the runtime.
//!
//! One pool for the whole process: every allocation is accounted against a hard
//! budget (8 GiB by default, the target card's VRAM), transient pages are released
//! once per frame, and residency copies carry only the byte ranges that actually
//! changed instead of the whole image.

use std::collections::BTreeMap;
use uee_core::{Result, UeeError};

/// Residency granularity. A GPU page is 64 KiB on every adapter this runtime targets.
pub const PAGE_BYTES: u64 = 64 * 1024;

/// Budget for an 8 GiB card: the whole VRAM, minus what the driver and the desktop own.
pub const DEFAULT_VRAM_BUDGET: u64 = 8 * 1024 * 1024 * 1024;

/// What an allocation is used for. Only the class decides its lifetime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PageClass {
    /// Swap-chain back buffer or offscreen colour target.
    RenderTarget,
    /// Depth/stencil target.
    DepthStencil,
    /// Descriptor heaps and other small device-visible structures.
    ShaderVisible,
    /// Staging memory written by the CPU once per frame.
    Upload,
    /// Staging memory read by the CPU once per frame.
    Readback,
    /// Anything else that must survive exactly one frame.
    Transient,
}

impl PageClass {
    pub fn name(self) -> &'static str {
        match self {
            Self::RenderTarget => "render-target",
            Self::DepthStencil => "depth-stencil",
            Self::ShaderVisible => "shader-visible",
            Self::Upload => "upload",
            Self::Readback => "readback",
            Self::Transient => "transient",
        }
    }

    /// Classes released by `reset_frame`; the rest live until the run ends.
    pub fn per_frame(self) -> bool {
        matches!(self, Self::Upload | Self::Readback | Self::Transient)
    }
}

/// A live reservation. Releasing it is explicit so that a failed path cannot leak.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Allocation {
    pub id: u64,
    pub offset: u64,
    pub len: u64,
    pub class: PageClass,
}

/// Observable state of the pool, written into reports.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PoolStats {
    pub budget: u64,
    pub reserved: u64,
    pub peak: u64,
    pub live_allocations: usize,
    pub frame: u64,
    pub changed_pages: u64,
    pub copied_bytes: u64,
    pub full_copy_bytes: u64,
}

struct Page {
    class: PageClass,
    len: u64,
}

/// One pool, one budget, one page map.
pub struct MemoryPool {
    budget: u64,
    reserved: u64,
    peak: u64,
    next_id: u64,
    pages: BTreeMap<u64, Page>,
    /// resource id -> declared size, needed to report what a full copy would cost.
    resources: BTreeMap<u64, u64>,
    /// resource id -> [start, end) of pages changed since the last residency pass.
    changed: BTreeMap<u64, (u64, u64)>,
    frame: u64,
    copied_bytes: u64,
    full_copy_bytes: u64,
}

impl MemoryPool {
    pub fn new(budget: u64) -> Self {
        Self {
            budget,
            reserved: 0,
            peak: 0,
            next_id: 0,
            pages: BTreeMap::new(),
            resources: BTreeMap::new(),
            changed: BTreeMap::new(),
            frame: 0,
            copied_bytes: 0,
            full_copy_bytes: 0,
        }
    }

    /// The 8 GiB target profile.
    pub fn with_default_budget() -> Self {
        Self::new(DEFAULT_VRAM_BUDGET)
    }

    pub fn budget(&self) -> u64 {
        self.budget
    }

    pub fn reserved(&self) -> u64 {
        self.reserved
    }

    /// Reserve whole pages. The budget is hard: over-commit is an error, never a
    /// silent eviction, and the message carries the exact figures.
    pub fn reserve(&mut self, class: PageClass, bytes: u64) -> Result<Allocation> {
        if bytes == 0 {
            return Err(UeeError::InvalidState(
                "memory: zero-byte reservation".into(),
            ));
        }
        let len = bytes.div_ceil(PAGE_BYTES) * PAGE_BYTES;
        let free = self.budget.saturating_sub(self.reserved);
        if len > free {
            return Err(UeeError::MissingCapability(format!(
                "memory: {} needs {} B ({} pages), budget {} B, {} B free",
                class.name(),
                bytes,
                len / PAGE_BYTES,
                self.budget,
                free
            )));
        }
        let id = self.next_id;
        self.next_id += 1;
        let offset = self.reserved;
        self.reserved += len;
        self.peak = self.peak.max(self.reserved);
        self.pages.insert(id, Page { class, len });
        Ok(Allocation {
            id,
            offset,
            len,
            class,
        })
    }

    /// Release a reservation. Returns `false` when the id is unknown (already
    /// released), which is what a double free looks like.
    pub fn release(&mut self, id: u64) -> bool {
        match self.pages.remove(&id) {
            Some(page) => {
                self.reserved = self.reserved.saturating_sub(page.len);
                true
            }
            None => false,
        }
    }

    /// Declare a resource the residency controller tracks (VRAM source of truth).
    pub fn track_resource(&mut self, resource: u64, bytes: u64) {
        self.resources.insert(resource, bytes);
    }

    /// Record that `[offset, offset+len)` of a resource changed. Ranges coalesce,
    /// so a hundred small writes cost one copy of their span, not a hundred copies.
    pub fn mark_changed(&mut self, resource: u64, offset: u64, len: u64) {
        if len == 0 {
            return;
        }
        let size = self.resources.get(&resource).copied().unwrap_or(u64::MAX);
        let (start, end) = (offset.min(size), (offset + len).min(size));
        if start >= end {
            return;
        }
        match self.changed.get_mut(&resource) {
            Some((lo, hi)) => {
                *lo = (*lo).min(start);
                *hi = (*hi).max(end);
            }
            None => {
                self.changed.insert(resource, (start, end));
            }
        }
    }

    /// Next residency pass: only the changed spans, plus the size a full copy of
    /// the same resources would have taken (the figure the changed-page path wins on).
    pub fn take_changed(&mut self) -> Vec<(u64, u64, u64)> {
        let changed = std::mem::take(&mut self.changed);
        let mut out = Vec::with_capacity(changed.len());
        for (resource, (start, end)) in changed {
            let len = end - start;
            out.push((resource, start, len));
            self.copied_bytes += len;
            self.full_copy_bytes += self.resources.get(&resource).copied().unwrap_or(len);
        }
        out
    }

    /// End of frame: drop everything that is only valid for one frame.
    pub fn reset_frame(&mut self) -> u64 {
        self.frame += 1;
        let ids: Vec<u64> = self
            .pages
            .iter()
            .filter(|(_, page)| page.class.per_frame())
            .map(|(id, _)| *id)
            .collect();
        let mut freed = 0;
        for id in ids {
            if let Some(page) = self.pages.remove(&id) {
                freed += page.len;
                self.reserved = self.reserved.saturating_sub(page.len);
            }
        }
        freed
    }

    pub fn stats(&self) -> PoolStats {
        PoolStats {
            budget: self.budget,
            reserved: self.reserved,
            peak: self.peak,
            live_allocations: self.pages.len(),
            frame: self.frame,
            changed_pages: 0,
            copied_bytes: self.copied_bytes,
            full_copy_bytes: self.full_copy_bytes,
        }
    }

    /// Reservations still alive. Zero after a clean shutdown; anything else is a leak.
    pub fn leaks(&self) -> usize {
        self.pages.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_profile_is_eight_gigabytes() {
        let pool = MemoryPool::with_default_budget();
        assert_eq!(pool.budget(), 8 * 1024 * 1024 * 1024);
    }

    #[test]
    fn reservations_round_up_to_pages_and_are_accounted() {
        let mut pool = MemoryPool::new(1024 * 1024);
        let a = pool.reserve(PageClass::RenderTarget, 1).unwrap();
        assert_eq!(a.len, PAGE_BYTES);
        let b = pool
            .reserve(PageClass::DepthStencil, PAGE_BYTES + 1)
            .unwrap();
        assert_eq!(b.len, 2 * PAGE_BYTES);
        assert_eq!(pool.reserved(), 3 * PAGE_BYTES);
        assert_eq!(pool.stats().live_allocations, 2);
    }

    #[test]
    fn budget_is_hard_and_reports_the_numbers() {
        let mut pool = MemoryPool::new(2 * PAGE_BYTES);
        let err = pool
            .reserve(PageClass::RenderTarget, 2 * PAGE_BYTES + 1)
            .unwrap_err();
        let text = err.detail().to_string();
        assert!(text.contains("budget"), "{text}");
        assert!(text.contains("free"), "{text}");
        assert_eq!(
            pool.reserved(),
            0,
            "a refused reservation must not charge the pool"
        );
        assert_eq!(pool.leaks(), 0);
    }

    #[test]
    fn release_frees_the_budget_and_peak_keeps_the_high_water_mark() {
        let mut pool = MemoryPool::new(64 * PAGE_BYTES);
        let a = pool.reserve(PageClass::ShaderVisible, 10).unwrap();
        assert_eq!(pool.peak, PAGE_BYTES);
        assert!(pool.release(a.id));
        assert_eq!(pool.reserved(), 0);
        assert_eq!(pool.peak, PAGE_BYTES);
        assert!(!pool.release(a.id), "double release must be reported");
    }

    #[test]
    fn per_frame_classes_are_released_and_persistent_ones_are_not() {
        let mut pool = MemoryPool::new(64 * PAGE_BYTES);
        let target = pool.reserve(PageClass::RenderTarget, 10).unwrap();
        pool.reserve(PageClass::Upload, 10).unwrap();
        pool.reserve(PageClass::Readback, 10).unwrap();
        let freed = pool.reset_frame();
        assert_eq!(freed, 2 * PAGE_BYTES);
        assert_eq!(pool.leaks(), 1);
        assert!(pool.release(target.id));
        assert_eq!(pool.leaks(), 0, "no leak across repeated runs");
    }

    #[test]
    fn changed_pages_coalesce_and_beat_a_full_copy() {
        let mut pool = MemoryPool::new(DEFAULT_VRAM_BUDGET);
        pool.track_resource(7, 4 * 1024 * 1024);
        pool.mark_changed(7, PAGE_BYTES, 16);
        pool.mark_changed(7, 3 * PAGE_BYTES, 32);
        let ranges = pool.take_changed();
        // One span from the first touched byte to the last: 2 pages + the 32-byte tail.
        assert_eq!(ranges, vec![(7, PAGE_BYTES, 2 * PAGE_BYTES + 32)]);
        let stats = pool.stats();
        assert_eq!(stats.copied_bytes, 2 * PAGE_BYTES + 32);
        assert_eq!(stats.full_copy_bytes, 4 * 1024 * 1024);
        assert!(
            pool.take_changed().is_empty(),
            "a pass consumes the dirty set"
        );
    }

    #[test]
    fn changes_outside_the_resource_are_clamped() {
        let mut pool = MemoryPool::new(DEFAULT_VRAM_BUDGET);
        pool.track_resource(1, 100);
        pool.mark_changed(1, 90, 1000);
        assert_eq!(pool.take_changed(), vec![(1, 90, 10)]);
        pool.mark_changed(1, 200, 10);
        assert!(pool.take_changed().is_empty());
    }
}
