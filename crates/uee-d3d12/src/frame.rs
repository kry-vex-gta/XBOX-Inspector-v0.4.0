//! One frame lifecycle for the whole runtime.
//!
//! `FrameContext` owns the command allocators and lists for every frame in flight
//! and the fence value that closes each one. Offscreen rendering and the windowed
//! swap chain both go through this type, so there is a single frame object in the
//! engine and a single place where a frame begins, is recorded and is submitted.
//!
//! A draw whose pipeline state is not ready yet is queued, not dropped: it waits in
//! `PsoQueue` until the compiler publishes that PSO.

use crate::gpu::{hr, out, Com, P};
use crate::queue::CommandQueue;
use std::collections::VecDeque;
use uee_core::{Result, UeeError};
use xbs_render::profile::{GpuProfile, RuntimePolicy};
use xbs_render::pso_queue::{PsoRequest, PsoWaitQueue};
use xbs_render::unified_memory::{DirtyPageSet, UploadBatch};

/// State of the windowed presentation path owned by the frame context.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PresentState {
    #[default]
    Uninitialized,
    Ready,
    Presented {
        count: u64,
    },
    Occluded,
    DeviceRemoved,
}

/// A draw waiting for its pipeline state object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending<T> {
    /// PSO identity the draw needs. `T` is whatever the caller records for it.
    pub pso: u64,
    pub payload: T,
}

/// Bounded wait list. It refuses new entries when full instead of discarding a draw,
/// because a silently dropped draw is a missing model on screen.
#[derive(Debug)]
pub struct PsoQueue<T> {
    pending: VecDeque<Pending<T>>,
    capacity: usize,
    stalled_total: u64,
}

impl<T> PsoQueue<T> {
    pub fn new(capacity: usize) -> Self {
        Self {
            pending: VecDeque::new(),
            capacity: capacity.max(1),
            stalled_total: 0,
        }
    }

    /// Queue a draw. An error here means the caller must wait and retry; the draw is
    /// never lost.
    pub fn push(&mut self, pso: u64, payload: T) -> Result<()> {
        if self.pending.len() >= self.capacity {
            self.stalled_total += 1;
            return Err(UeeError::InvalidState(format!(
                "pso wait queue full ({} entries); the draw was kept by the caller",
                self.capacity
            )));
        }
        self.pending.push_back(Pending { pso, payload });
        Ok(())
    }

    /// Release every draw whose PSO is ready, in submission order. A draw behind a
    /// not-yet-ready one keeps its place: order is preserved across frames.
    pub fn drain_ready<F: Fn(u64) -> bool>(&mut self, ready: F) -> Vec<T> {
        let mut released = Vec::new();
        while let Some(front) = self.pending.front() {
            if !ready(front.pso) {
                break;
            }
            let entry = self.pending.pop_front().expect("front exists");
            released.push(entry.payload);
        }
        released
    }

    pub fn len(&self) -> usize {
        self.pending.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    pub fn stalled_total(&self) -> u64 {
        self.stalled_total
    }
}

struct Slot {
    allocator: Com,
    list: Com,
    fence: u64,
}

/// The single frame object: slots in flight, fence per slot, PSO wait list.
pub struct FrameContext {
    slots: Vec<Slot>,
    pso: PsoWaitQueue<u64>,
    upload: UploadBatch,
    dirty_pages: DirtyPageSet,
    policy: RuntimePolicy,
    present: PresentState,
    frame_index: u64,
    cpu_slot: usize,
    submitted: u64,
}

impl FrameContext {
    /// Create `in_flight` allocator/list pairs up front. One context per run.
    pub(crate) fn new(device: &Com, in_flight: u32) -> Result<Self> {
        if !(1..=8).contains(&in_flight) {
            return Err(UeeError::InvalidState(
                "frame: in_flight must be 1..=8".into(),
            ));
        }
        let mut slots = Vec::with_capacity(in_flight as usize);
        for _ in 0..in_flight {
            let mut allocator = out();
            unsafe {
                let f: unsafe extern "system" fn(P, u32, *const crate::gpu::GUID, *mut P) -> i32 =
                    device.f(9);
                hr(
                    "CreateCommandAllocator(frame)",
                    f(
                        device.raw(),
                        0,
                        &crate::gpu::IID_ID3D12CommandAllocator,
                        &mut allocator,
                    ),
                )?;
            }
            let allocator = Com(allocator);
            let mut list = out();
            unsafe {
                let f: unsafe extern "system" fn(
                    P,
                    u32,
                    u32,
                    P,
                    P,
                    *const crate::gpu::GUID,
                    *mut P,
                ) -> i32 = device.f(12);
                hr(
                    "CreateCommandList(frame)",
                    f(
                        device.raw(),
                        0,
                        0,
                        allocator.raw(),
                        out(),
                        &crate::gpu::IID_ID3D12GraphicsCommandList,
                        &mut list,
                    ),
                )?;
                let l = Com(list);
                let close: unsafe extern "system" fn(P) -> i32 = l.f(9);
                hr("Close(initial frame list)", close(l.raw()))?;
                slots.push(Slot {
                    allocator,
                    list: l,
                    fence: 0,
                });
            }
        }
        let policy = RuntimePolicy::from_env();
        Ok(Self {
            slots,
            pso: PsoWaitQueue::new(4096),
            upload: UploadBatch::new(policy.max_upload_bytes_per_frame),
            dirty_pages: DirtyPageSet::default(),
            policy,
            present: PresentState::Uninitialized,
            frame_index: 0,
            cpu_slot: 0,
            submitted: 0,
        })
    }

    pub fn in_flight(&self) -> usize {
        self.slots.len()
    }

    pub fn frame_index(&self) -> u64 {
        self.frame_index
    }

    pub fn gpu_profile(&self) -> GpuProfile {
        self.policy.profile
    }

    pub fn runtime_policy(&self) -> RuntimePolicy {
        self.policy
    }

    pub fn upload_batch(&self) -> &UploadBatch {
        &self.upload
    }

    pub fn upload_batch_mut(&mut self) -> &mut UploadBatch {
        &mut self.upload
    }

    pub fn dirty_pages(&self) -> &DirtyPageSet {
        &self.dirty_pages
    }

    pub fn dirty_pages_mut(&mut self) -> &mut DirtyPageSet {
        &mut self.dirty_pages
    }

    pub fn present_state(&self) -> PresentState {
        self.present
    }

    pub fn mark_presented(&mut self) {
        let count = match self.present {
            PresentState::Presented { count } => count.saturating_add(1),
            _ => 1,
        };
        self.present = PresentState::Presented { count };
    }

    pub fn mark_present_ready(&mut self) {
        self.present = PresentState::Ready;
    }

    pub fn mark_occluded(&mut self) {
        self.present = PresentState::Occluded;
    }

    pub fn mark_device_removed(&mut self) {
        self.present = PresentState::DeviceRemoved;
    }

    /// Slot of the frame being recorded.
    pub fn slot(&self) -> usize {
        self.cpu_slot
    }

    pub fn slot_fence(&self, slot: usize) -> u64 {
        self.slots.get(slot).map_or(0, |s| s.fence)
    }

    /// Wait for the frame that used this slot, then reset allocator and list.
    /// Returns the list pointer to record into.
    pub(crate) fn begin(
        &mut self,
        queue: &CommandQueue,
        pso: P,
        err: &mut dyn FnMut(&str) -> UeeError,
    ) -> Result<P> {
        let slot = self.cpu_slot;
        let fence = self.slots[slot].fence;
        if fence != 0 {
            queue.wait_for(fence, 10_000, err)?;
        }
        let s = &self.slots[slot];
        unsafe {
            let reset_a: unsafe extern "system" fn(P) -> i32 = s.allocator.f(8);
            hr("CommandAllocator::Reset(frame)", reset_a(s.allocator.raw()))?;
            let reset: unsafe extern "system" fn(P, P, P) -> i32 = s.list.f(10);
            hr(
                "CommandList::Reset(frame)",
                reset(s.list.raw(), s.allocator.raw(), pso),
            )?;
        }
        Ok(s.list.raw())
    }

    /// The list currently being recorded.
    pub fn list(&self) -> P {
        self.slots[self.cpu_slot].list.raw()
    }

    /// The list as a COM owner, for recording calls that take `&Com`.
    pub(crate) fn list_com(&self) -> &Com {
        &self.slots[self.cpu_slot].list
    }

    /// Close, execute on the single queue and signal. Advances to the next slot.
    pub fn submit(&mut self, queue: &CommandQueue) -> Result<u64> {
        let slot = self.cpu_slot;
        let l = self.slots[slot].list.raw();
        unsafe {
            let close: unsafe extern "system" fn(P) -> i32 = self.slots[slot].list.f(9);
            hr("CommandList::Close(frame)", close(l))?;
        }
        queue.execute(&[l]);
        let value = queue.signal()?;
        self.slots[slot].fence = value;
        self.submitted += 1;
        self.frame_index += 1;
        self.upload.reset();
        self.cpu_slot = (self.cpu_slot + 1) % self.slots.len();
        Ok(value)
    }

    /// Queue a draw whose PSO is still compiling. It is not dropped.
    pub fn defer_draw(&mut self, pso: u64, payload: u64) -> Result<()> {
        self.pso
            .enqueue(PsoRequest { key: pso, payload })
            .map_err(|detail| UeeError::InvalidState(detail.into()))
    }

    /// Draws whose PSO became ready since the last call, in submission order.
    pub fn take_ready_draws<F: Fn(u64) -> bool>(&mut self, ready: F) -> Vec<u64> {
        self.pso.resolve_ready(ready);
        self.pso
            .drain_ready()
            .into_iter()
            .map(|resolved| resolved.payload)
            .collect()
    }

    pub fn pending_draws(&self) -> usize {
        self.pso.pending_count()
    }

    /// Wait for every submitted frame to finish (end of run / resize).
    pub fn finish(
        &mut self,
        queue: &CommandQueue,
        err: &mut dyn FnMut(&str) -> UeeError,
    ) -> Result<()> {
        if self.submitted == 0 {
            return Ok(());
        }
        queue.wait_idle(err)?;
        for slot in &mut self.slots {
            slot.fence = 0;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_draw_without_a_pipeline_state_waits_and_is_not_dropped() {
        let mut q: PsoQueue<u32> = PsoQueue::new(4);
        q.push(1, 10).unwrap();
        q.push(2, 20).unwrap();
        assert_eq!(q.drain_ready(|pso| pso == 2), Vec::<u32>::new());
        assert_eq!(q.len(), 2, "nothing is dropped while the PSO is missing");
        assert_eq!(q.drain_ready(|pso| pso == 1), vec![10]);
        assert_eq!(q.drain_ready(|pso| pso != 0), vec![20]);
        assert!(q.is_empty());
    }

    #[test]
    fn release_order_follows_submission_order() {
        let mut q: PsoQueue<u32> = PsoQueue::new(8);
        for (pso, payload) in [(3, 1), (1, 2), (3, 3)] {
            q.push(pso, payload).unwrap();
        }
        assert_eq!(
            q.drain_ready(|pso| pso == 1),
            Vec::<u32>::new(),
            "the head still waits"
        );
        assert_eq!(q.drain_ready(|_| true), vec![1, 2, 3]);
    }

    #[test]
    fn a_full_queue_refuses_new_draws_instead_of_discarding_them() {
        let mut q: PsoQueue<u32> = PsoQueue::new(1);
        q.push(1, 1).unwrap();
        let err = q.push(1, 2).unwrap_err();
        assert!(err.detail().contains("full"), "{}", err.detail());
        assert_eq!(q.len(), 1);
        assert_eq!(q.stalled_total(), 1);
    }
}
