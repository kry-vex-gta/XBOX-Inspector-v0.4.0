//! The single D3D12 command queue of the process.
//!
//! Every submission — offscreen scene, window back buffer, texture upload — goes
//! through this one queue and this one fence. Present is issued from here as well,
//! so there is exactly one timeline to reason about.

use crate::gpu::{hr, Com, P};
use std::cell::Cell;
use std::time::Instant;
use uee_core::{Result, UeeError};

/// Owns the queue, its fence and the wait event. Dropping it closes the event.
pub struct CommandQueue {
    raw: Com,
    fence: Com,
    event: P,
    next: Cell<u64>,
}

/// Public architectural name used by the unified runtime contract. The existing
/// `CommandQueue` name remains available for compatibility with the proof code.
pub type GpuQueue = CommandQueue;

impl CommandQueue {
    pub(crate) fn new(raw: Com, fence: Com, event: P) -> Self {
        Self {
            raw,
            fence,
            event,
            next: Cell::new(0),
        }
    }

    pub fn raw(&self) -> P {
        self.raw.raw()
    }

    /// GPU timestamp frequency of this queue (ticks per second).
    pub fn timestamp_frequency(&self) -> Result<u64> {
        let mut freq = 0u64;
        unsafe {
            let f: unsafe extern "system" fn(P, *mut u64) -> Hresult = self.raw.f(16);
            hr("GetTimestampFrequency", f(self.raw.raw(), &mut freq))?;
        }
        Ok(freq)
    }

    /// `ExecuteCommandLists` for a batch that is already closed.
    pub fn execute(&self, lists: &[P]) {
        if lists.is_empty() {
            return;
        }
        unsafe {
            let f: unsafe extern "system" fn(P, u32, *const P) = self.raw.f(10);
            f(self.raw.raw(), lists.len() as u32, lists.as_ptr());
        }
    }

    /// Signal the queue and return the timeline value that covers everything
    /// submitted so far.
    pub fn signal(&self) -> Result<u64> {
        let value = self.next.get() + 1;
        unsafe {
            let f: unsafe extern "system" fn(P, P, u64) -> Hresult = self.raw.f(14);
            hr(
                "ID3D12CommandQueue::Signal",
                f(self.raw.raw(), self.fence.raw(), value),
            )?;
        }
        self.next.set(value);
        Ok(value)
    }

    /// Last value the GPU has completed.
    pub fn completed(&self) -> u64 {
        unsafe {
            let f: unsafe extern "system" fn(P) -> u64 = self.fence.f(8);
            f(self.fence.raw())
        }
    }

    /// Completed submission under the unified queue contract.
    pub fn completed_submission(&self) -> u64 {
        self.completed()
    }

    /// Wait until `value` is complete. `err` turns a failure into a GPU diagnostic
    /// (the caller attaches `GetDeviceRemovedReason`).
    pub fn wait_for(
        &self,
        value: u64,
        timeout_ms: u32,
        err: &mut dyn FnMut(&str) -> UeeError,
    ) -> Result<()> {
        let start = Instant::now();
        loop {
            match self.completed() {
                u64::MAX => return Err(err("fence reports UINT64_MAX (device removed)")),
                done if done >= value => return Ok(()),
                _ => {}
            }
            let remaining =
                timeout_ms as u128 - start.elapsed().as_millis().min(timeout_ms as u128);
            if remaining == 0 {
                return Err(err("fence wait timed out"));
            }
            unsafe {
                let on: unsafe extern "system" fn(P, u64, P) -> Hresult = self.fence.f(9);
                hr(
                    "SetEventOnCompletion",
                    on(self.fence.raw(), value, self.event),
                )?;
                if WaitForSingleObject(self.event, remaining as u32) != 0 {
                    return Err(err("fence wait event did not signal"));
                }
            }
        }
    }

    /// Wait for a submission under the unified queue contract.
    pub fn wait_submission(
        &self,
        id: u64,
        timeout_ms: u32,
        err: &mut dyn FnMut(&str) -> UeeError,
    ) -> Result<()> {
        self.wait_for(id, timeout_ms, err)
    }

    /// Issue Present on this queue's swap chain and report the raw Hresult.
    ///
    /// `IDXGISwapChain::Present` is slot 8 of the swap chain vtable
    /// (IUnknown 0..2, IDXGIObject 3..6, IDXGIDeviceSubObject 7).
    pub(crate) fn present(&self, swap: P, sync_interval: u32, flags: u32) -> i32 {
        type Present = unsafe extern "system" fn(P, u32, u32) -> i32;
        unsafe {
            let vtable = *(swap as *const *const usize);
            let f: Present = std::mem::transmute(*vtable.add(8));
            f(swap, sync_interval, flags)
        }
    }

    /// Signal and wait: everything submitted before this call has finished.
    pub fn wait_idle(&self, err: &mut dyn FnMut(&str) -> UeeError) -> Result<u64> {
        let value = self.signal()?;
        self.wait_for(value, 10_000, err)?;
        Ok(value)
    }
}

impl Drop for CommandQueue {
    fn drop(&mut self) {
        // Block until the GPU is done with objects that are about to be released.
        if self.next.get() > 0 {
            let value = self.next.get();
            let _ = self.wait_for(value, 10_000, &mut |m| {
                UeeError::ResourceUnavailable(m.into())
            });
        }
        unsafe { CloseHandle(self.event) };
    }
}

extern "system" {
    fn WaitForSingleObject(h: P, ms: u32) -> u32;
    fn CloseHandle(h: P) -> i32;
}

type Hresult = i32;

/// Pure fence timeline: which submissions are complete, in what order.
///
/// The queue number is the only ordering authority; a completion value covers every
/// earlier submission. Kept separate from the COM object so it can be tested.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Timeline {
    next: u64,
    completed: u64,
}

impl Timeline {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reserve the next value for a submission.
    pub fn ticket(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    /// Report a completed value; late reports never move the mark backwards.
    pub fn complete(&mut self, value: u64) {
        self.completed = self.completed.max(value.min(self.next));
    }

    pub fn is_done(&self, value: u64) -> bool {
        value <= self.completed
    }

    pub fn pending(&self) -> u64 {
        self.next.saturating_sub(self.completed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tickets_are_monotonic_and_one_completion_covers_earlier_ones() {
        let mut t = Timeline::new();
        let (a, b, c) = (t.ticket(), t.ticket(), t.ticket());
        assert_eq!((a, b, c), (1, 2, 3));
        assert_eq!(t.pending(), 3);
        t.complete(b);
        assert!(t.is_done(a) && t.is_done(b) && !t.is_done(c));
        assert_eq!(t.pending(), 1);
    }

    #[test]
    fn a_late_report_never_moves_the_mark_backwards() {
        let mut t = Timeline::new();
        t.ticket();
        t.ticket();
        t.complete(2);
        t.complete(1);
        assert!(t.is_done(2));
        assert_eq!(t.pending(), 0);
    }

    #[test]
    fn completion_is_clamped_to_submitted_work() {
        let mut t = Timeline::new();
        t.ticket();
        t.complete(99);
        assert!(t.is_done(1));
        assert_eq!(t.pending(), 0);
    }
}
