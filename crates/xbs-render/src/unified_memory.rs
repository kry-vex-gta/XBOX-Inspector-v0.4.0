//! Common page, dirty-range and upload-budget primitives.
//!
//! These are deliberately independent of D3D12 and of a specific GPU vendor.
//! The Windows backend can map them to placed heaps, while an AMD profile can
//! choose a different physical implementation without changing callers.

use std::collections::BTreeSet;

pub const PAGE_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageState {
    Free,
    Reserved,
    Resident,
    Dirty,
    Retiring,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MemoryPageId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryPage {
    pub id: MemoryPageId,
    pub gpu_address: u64,
    pub size: u64,
    pub state: PageState,
    pub owner: u64,
}

impl MemoryPage {
    pub fn new(id: MemoryPageId, gpu_address: u64, owner: u64) -> Self {
        Self {
            id,
            gpu_address,
            size: PAGE_BYTES,
            state: PageState::Reserved,
            owner,
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct DirtyPageSet {
    pages: BTreeSet<MemoryPageId>,
    total_marks: u64,
}

impl DirtyPageSet {
    pub fn mark(&mut self, page: MemoryPageId) {
        self.total_marks = self.total_marks.saturating_add(1);
        self.pages.insert(page);
    }

    pub fn drain_sorted(&mut self) -> Vec<MemoryPageId> {
        std::mem::take(&mut self.pages).into_iter().collect()
    }

    pub fn contains(&self, page: MemoryPageId) -> bool {
        self.pages.contains(&page)
    }

    pub fn len(&self) -> usize {
        self.pages.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pages.is_empty()
    }

    pub fn total_marks(&self) -> u64 {
        self.total_marks
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UploadRange {
    pub offset: u64,
    pub size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UploadBatch {
    capacity: u64,
    reserved: u64,
    committed: u64,
}

impl UploadBatch {
    pub const fn new(capacity: u64) -> Self {
        Self {
            capacity,
            reserved: 0,
            committed: 0,
        }
    }

    pub const fn capacity(&self) -> u64 {
        self.capacity
    }

    pub const fn reserved(&self) -> u64 {
        self.reserved
    }

    pub const fn committed(&self) -> u64 {
        self.committed
    }

    pub fn reserve(&mut self, bytes: u64) -> Option<UploadRange> {
        if bytes == 0 || bytes > self.capacity.saturating_sub(self.reserved) {
            return None;
        }
        let range = UploadRange {
            offset: self.reserved,
            size: bytes,
        };
        self.reserved += bytes;
        Some(range)
    }

    pub fn commit(&mut self, range: UploadRange) -> bool {
        let end = range.offset.saturating_add(range.size);
        if range.size == 0 || end > self.reserved || range.offset < self.committed {
            return false;
        }
        self.committed = end;
        true
    }

    pub fn reset(&mut self) {
        self.reserved = 0;
        self.committed = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dirty_pages_are_unique_and_sorted() {
        let mut set = DirtyPageSet::default();
        set.mark(MemoryPageId(4));
        set.mark(MemoryPageId(2));
        set.mark(MemoryPageId(4));
        assert_eq!(set.len(), 2);
        assert_eq!(set.drain_sorted(), vec![MemoryPageId(2), MemoryPageId(4)]);
        assert!(set.is_empty());
        assert_eq!(set.total_marks(), 3);
    }

    #[test]
    fn upload_batch_enforces_budget_and_commit_order() {
        let mut batch = UploadBatch::new(100);
        let first = batch.reserve(40).unwrap();
        let second = batch.reserve(60).unwrap();
        assert!(batch.reserve(1).is_none());
        assert!(batch.commit(first));
        assert!(batch.commit(second));
        assert!(!batch.commit(first));
        batch.reset();
        assert_eq!(batch.reserved(), 0);
    }
}
