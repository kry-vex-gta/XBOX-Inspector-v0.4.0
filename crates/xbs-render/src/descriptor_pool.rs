//! Generation-checked descriptor allocation.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DescriptorHandle {
    pub index: u32,
    pub generation: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DescriptorError {
    Exhausted,
    InvalidHandle,
    DoubleFree,
}

#[derive(Debug, Clone, Copy)]
struct Slot {
    generation: u32,
    occupied: bool,
}

#[derive(Debug)]
pub struct DescriptorPool {
    slots: Vec<Slot>,
    free: Vec<u32>,
    allocations: u64,
    releases: u64,
    reuses: u64,
}

impl DescriptorPool {
    pub fn new(capacity: u32) -> Self {
        let slots = (0..capacity)
            .map(|_| Slot {
                generation: 1,
                occupied: false,
            })
            .collect::<Vec<_>>();
        let free = (0..capacity).rev().collect();
        Self {
            slots,
            free,
            allocations: 0,
            releases: 0,
            reuses: 0,
        }
    }

    pub fn alloc(&mut self) -> Result<DescriptorHandle, DescriptorError> {
        let index = self.free.pop().ok_or(DescriptorError::Exhausted)?;
        let slot = &mut self.slots[index as usize];
        if slot.occupied {
            return Err(DescriptorError::InvalidHandle);
        }
        if slot.generation > 1 {
            self.reuses += 1;
        }
        slot.occupied = true;
        self.allocations += 1;
        Ok(DescriptorHandle {
            index,
            generation: slot.generation,
        })
    }

    pub fn free(&mut self, handle: DescriptorHandle) -> Result<(), DescriptorError> {
        let slot = self
            .slots
            .get_mut(handle.index as usize)
            .ok_or(DescriptorError::InvalidHandle)?;
        if !slot.occupied || slot.generation != handle.generation {
            return Err(if slot.generation == handle.generation {
                DescriptorError::DoubleFree
            } else {
                DescriptorError::InvalidHandle
            });
        }
        slot.occupied = false;
        slot.generation = slot.generation.wrapping_add(1).max(1);
        self.free.push(handle.index);
        self.releases += 1;
        Ok(())
    }

    pub fn validate(&self, handle: DescriptorHandle) -> bool {
        self.slots
            .get(handle.index as usize)
            .is_some_and(|slot| slot.occupied && slot.generation == handle.generation)
    }

    pub fn capacity(&self) -> usize {
        self.slots.len()
    }

    pub fn live(&self) -> usize {
        self.slots.iter().filter(|slot| slot.occupied).count()
    }

    pub fn stats(&self) -> (u64, u64, u64) {
        (self.allocations, self.releases, self.reuses)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generation_invalidates_stale_handles() {
        let mut pool = DescriptorPool::new(1);
        let first = pool.alloc().unwrap();
        assert!(pool.validate(first));
        pool.free(first).unwrap();
        assert!(!pool.validate(first));
        let second = pool.alloc().unwrap();
        assert_eq!(second.index, first.index);
        assert_ne!(second.generation, first.generation);
        assert_eq!(pool.free(first), Err(DescriptorError::InvalidHandle));
        assert_eq!(pool.stats(), (2, 1, 1));
    }

    #[test]
    fn exhaustion_and_double_free_are_explicit() {
        let mut pool = DescriptorPool::new(1);
        let handle = pool.alloc().unwrap();
        assert_eq!(pool.alloc(), Err(DescriptorError::Exhausted));
        pool.free(handle).unwrap();
        assert_eq!(pool.free(handle), Err(DescriptorError::InvalidHandle));
    }
}
