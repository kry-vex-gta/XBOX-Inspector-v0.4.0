//! Deduplicating PSO wait queue shared by frame and pipeline code.

use std::collections::{BTreeSet, VecDeque};

pub type PsoKey = u64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PsoRequest<T> {
    pub key: PsoKey,
    pub payload: T,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedPso<T> {
    pub key: PsoKey,
    pub payload: T,
}

#[derive(Debug)]
pub struct PsoWaitQueue<T> {
    pending: VecDeque<PsoRequest<T>>,
    ready: BTreeSet<PsoKey>,
    capacity: usize,
    entries: usize,
    duplicate_keys: u64,
}

impl<T> PsoWaitQueue<T> {
    pub fn new(capacity: usize) -> Self {
        Self {
            pending: VecDeque::new(),
            ready: BTreeSet::new(),
            capacity: capacity.max(1),
            entries: 0,
            duplicate_keys: 0,
        }
    }

    pub fn enqueue(&mut self, request: PsoRequest<T>) -> Result<(), &'static str> {
        if self.entries >= self.capacity {
            return Err("pso wait queue capacity exhausted");
        }
        if self
            .pending
            .iter()
            .any(|pending| pending.key == request.key)
        {
            self.duplicate_keys += 1;
        }
        self.pending.push_back(request);
        self.entries += 1;
        Ok(())
    }

    pub fn resolve_ready(&mut self, mut is_ready: impl FnMut(PsoKey) -> bool) {
        for key in self
            .pending
            .iter()
            .map(|request| request.key)
            .collect::<BTreeSet<_>>()
        {
            if is_ready(key) {
                self.ready.insert(key);
            }
        }
    }

    pub fn drain_ready(&mut self) -> Vec<ResolvedPso<T>> {
        let mut output = Vec::with_capacity(self.entries);
        let mut retained = VecDeque::with_capacity(self.entries);
        while let Some(request) = self.pending.pop_front() {
            if self.ready.contains(&request.key) {
                self.entries -= 1;
                output.push(ResolvedPso {
                    key: request.key,
                    payload: request.payload,
                });
            } else {
                retained.push_back(request);
            }
        }
        self.pending = retained;
        self.ready.clear();
        output
    }

    pub fn pending_count(&self) -> usize {
        self.entries
    }

    pub fn pending_keys(&self) -> usize {
        self.pending.len()
    }

    pub fn duplicate_keys(&self) -> u64 {
        self.duplicate_keys
    }

    /// A pipeline failed to compile: every request waiting on `key` leaves
    /// the queue and the caller gets one error naming the key, the shader
    /// hash and the reason. There is no fallback pipeline here; a stand-in is
    /// only for fixture/offscreen modes, and diagnostics must see the failure.
    pub fn fail(&mut self, key: PsoKey, shader_hash: [u8; 32], reason: &str) -> PsoError {
        let before = self.pending.len();
        self.pending.retain(|request| request.key != key);
        let dropped = before - self.pending.len();
        self.entries -= dropped;
        self.ready.remove(&key);
        PsoError {
            key,
            shader_hash,
            reason: reason.to_string(),
            waiting_requests: dropped,
        }
    }
}

/// A pipeline that failed to compile, as reported to the frame code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PsoError {
    pub key: PsoKey,
    pub shader_hash: [u8; 32],
    pub reason: String,
    pub waiting_requests: usize,
}

impl std::fmt::Display for PsoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "pso 0x{:016X} shader ", self.key)?;
        for b in &self.shader_hash {
            write!(f, "{b:02x}")?;
        }
        write!(f, ": {} ({} waiting)", self.reason, self.waiting_requests)
    }
}

/// Compiled pipelines by key, tagged with the cache generation they were
/// built in. A new generation (driver change, shader set change) makes every
/// older entry stale; a single key can be invalidated on its own.
#[derive(Debug, Default)]
pub struct PsoCache<T> {
    generation: u32,
    entries: std::collections::BTreeMap<PsoKey, (u32, T)>,
}

impl<T> PsoCache<T> {
    pub fn new() -> Self {
        Self {
            generation: 0,
            entries: std::collections::BTreeMap::new(),
        }
    }

    pub fn insert(&mut self, key: PsoKey, value: T) {
        self.entries.insert(key, (self.generation, value));
    }

    /// Only entries from the current generation are returned.
    pub fn get(&self, key: PsoKey) -> Option<&T> {
        self.entries
            .get(&key)
            .filter(|(g, _)| *g == self.generation)
            .map(|(_, v)| v)
    }

    pub fn invalidate(&mut self, key: PsoKey) -> bool {
        self.entries.remove(&key).is_some()
    }

    /// Start a new generation and drop every stale entry.
    pub fn invalidate_all(&mut self) -> usize {
        self.generation = self.generation.wrapping_add(1);
        let before = self.entries.len();
        let generation = self.generation;
        self.entries.retain(|_, (g, _)| *g == generation);
        before - self.entries.len()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failure_removes_waiters_and_names_key_and_shader() {
        let mut queue = PsoWaitQueue::new(8);
        for payload in 0..3 {
            queue.enqueue(PsoRequest { key: 0xAB, payload }).unwrap();
        }
        queue
            .enqueue(PsoRequest {
                key: 0xCD,
                payload: 9,
            })
            .unwrap();
        let mut hash = [0u8; 32];
        hash[0] = 0x5a;
        let error = queue.fail(0xAB, hash, "E_INVALIDARG");
        assert_eq!(error.key, 0xAB);
        assert_eq!(error.waiting_requests, 3);
        assert_eq!(error.shader_hash[0], 0x5a);
        let text = error.to_string();
        assert!(
            text.contains("0x00000000000000AB")
                && text.contains("5a00")
                && text.contains("E_INVALIDARG")
        );
        assert_eq!(queue.pending_count(), 1);
        queue.resolve_ready(|_| true);
        assert_eq!(
            queue.drain_ready(),
            vec![ResolvedPso {
                key: 0xCD,
                payload: 9
            }]
        );
    }

    #[test]
    fn cache_invalidation_by_key_and_generation() {
        let mut cache = PsoCache::new();
        cache.insert(1, "a");
        cache.insert(2, "b");
        assert_eq!(cache.get(1), Some(&"a"));
        assert!(cache.invalidate(1));
        assert_eq!(cache.get(1), None);
        assert!(!cache.invalidate(1));
        assert_eq!(cache.invalidate_all(), 1);
        assert_eq!(cache.get(2), None);
        assert!(cache.is_empty());
        cache.insert(2, "c");
        assert_eq!(cache.get(2), Some(&"c"));
    }

    #[test]
    fn duplicate_pso_keys_are_coalesced_but_payloads_are_preserved() {
        let mut queue = PsoWaitQueue::new(4);
        queue
            .enqueue(PsoRequest {
                key: 7,
                payload: 10,
            })
            .unwrap();
        queue
            .enqueue(PsoRequest {
                key: 7,
                payload: 11,
            })
            .unwrap();
        queue
            .enqueue(PsoRequest {
                key: 8,
                payload: 12,
            })
            .unwrap();
        queue.resolve_ready(|key| key == 7);
        assert_eq!(
            queue.drain_ready(),
            vec![
                ResolvedPso {
                    key: 7,
                    payload: 10
                },
                ResolvedPso {
                    key: 7,
                    payload: 11
                },
            ]
        );
        assert_eq!(queue.pending_count(), 1);
        assert_eq!(queue.duplicate_keys(), 1);
    }

    #[test]
    fn capacity_is_hard() {
        let mut queue = PsoWaitQueue::new(1);
        queue
            .enqueue(PsoRequest {
                key: 1,
                payload: (),
            })
            .unwrap();
        assert_eq!(
            queue.enqueue(PsoRequest {
                key: 2,
                payload: ()
            }),
            Err("pso wait queue capacity exhausted")
        );
    }
}
