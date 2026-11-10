//! A bounded cache of scored candidate pools.
//!
//! Building a pool is several corpus queries (`pool_by_tags` twice, `neighbours`,
//! `collab_pool`, `tags_for_works` for up to 1,600 works). Ranking that pool is
//! arithmetic. So the expensive part is cached per `(seed, pool_cap, corpus)` and
//! every algorithm — every `?algo=`, every `&w.signal=` tweak — re-ranks the same
//! pool without touching the database.
//!
//! The raw signal values are stored unweighted on purpose: they are a property of
//! the corpus, not of an algorithm. Multiplying by weights is the cheap part that
//! produces an algorithm's answer.
//!
//! Bounded and FIFO: 16 pools, because a pool holds up to thousands of works and an
//! unbounded cache on a 15 GB box with 7 GB swapped is how a service dies.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use crate::model::WorkId;

/// Which pool source produced a candidate. A bitmask rather than first-attribution,
/// because a work is usually reachable several ways and the question that matters is
/// "what would we lose if this source went away" — which is answerable only if overlap
/// is visible. Measured by `eval --pool-recall`; nothing on the request path reads it.
pub const SRC_TAG: u8 = 1;
pub const SRC_COLLAB: u8 = 2;
pub const SRC_NEIGHBOUR: u8 = 4;
/// Every source. A request that does not restrict its pool uses this.
pub const SRC_ALL: u8 = SRC_TAG | SRC_COLLAB | SRC_NEIGHBOUR;

/// One candidate: its id, its tag set (for MMR), its raw signal values, and the
/// bitmask of the sources that proposed it.
#[derive(Debug, Clone)]
pub struct PoolRow {
    pub id: WorkId,
    pub tags: Vec<i64>,
    pub raws: std::collections::BTreeMap<String, f64>,
    pub source: u8,
}

#[derive(Debug, Clone)]
pub struct PoolData {
    pub rows: Vec<PoolRow>,
    /// Signals that could not be computed for this pool at all.
    pub degraded: Vec<String>,
    /// Counts for `meta.pool`, kept here so a cache hit reports the same numbers
    /// as the build that produced it.
    pub tag_candidates: usize,
    pub neighbour_candidates: usize,
    pub collab_candidates: usize,
}

pub const CAPACITY: usize = 16;

#[derive(Default)]
pub struct PoolCache {
    entries: Mutex<VecDeque<(u64, Arc<PoolData>)>>,
}

impl PoolCache {
    pub fn new() -> Self {
        Self {
            entries: Mutex::new(VecDeque::with_capacity(CAPACITY)),
        }
    }

    pub fn get(&self, key: u64) -> Option<Arc<PoolData>> {
        let entries = match self.entries.lock() {
            Ok(e) => e,
            Err(p) => p.into_inner(),
        };
        entries
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| Arc::clone(v))
    }

    pub fn put(&self, key: u64, data: Arc<PoolData>) {
        let mut entries = match self.entries.lock() {
            Ok(e) => e,
            Err(p) => p.into_inner(),
        };
        if let Some(slot) = entries.iter_mut().find(|(k, _)| *k == key) {
            slot.1 = data;
            return;
        }
        while entries.len() >= CAPACITY {
            entries.pop_front();
        }
        entries.push_back((key, data));
    }

    /// Drop every cached pool. Called on a mirror reload: a pool is a set of rows from
    /// the corpus, so after the corpus changes it is not stale, it is wrong.
    pub fn clear(&self) {
        if let Ok(mut m) = self.entries.lock() {
            m.clear();
        }
    }

    pub fn len(&self) -> usize {
        match self.entries.lock() {
            Ok(e) => e.len(),
            Err(p) => p.into_inner().len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The cache key: seed, pool cap, and the corpus identity, so a rebuilt index or a
/// different mirror can never be served stale signal values.
pub fn key(seed: WorkId, pool_cap: usize, corpus_works: usize, corpus_max_id: i64) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    seed.hash(&mut h);
    pool_cap.hash(&mut h);
    corpus_works.hash(&mut h);
    corpus_max_id.hash(&mut h);
    h.finish()
}
