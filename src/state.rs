use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

use crate::config::Config;
use crate::corpus::Corpus;
use crate::index::Index;

/// Shared server state.
///
/// The corpus is the only thing that holds a SQLite connection, and every
/// connection it holds is opened read-only. That is the offline invariant,
/// expressed as a type layout rather than as a convention.
/// The startup probe: one recommendation against a known seed, recorded so
/// `/api/v1/health` can answer "does this build actually rank?" rather than "is the
/// index pointer non-null?". R18.
#[derive(Debug, Clone, Default)]
pub struct SelfTest {
    pub seed: i64,
    pub items: usize,
    pub took_ms: u64,
    pub ok: bool,
}

pub struct AppState {
    pub cfg: Config,
    pub corpus: Arc<Corpus>,
    pub index: RwLock<Option<Arc<Index>>>,
    pub ready: AtomicBool,
    pub started: Instant,
    pub version: &'static str,
    pub limiter: RateLimiter,
    /// The Go build's state database, opened READ-ONLY. `None` when the path is
    /// not configured or not readable: the pages that need it say so instead of
    /// failing the whole server.
    pub state_db: Option<Arc<crate::state_db::StateDb>>,
    /// The landing page's precomputed shelves (ROADMAP R4). `None` when the sidecar is
    /// absent: the page then falls back to the index order and says why the work is there
    /// from the counters the index already holds.
    pub lists: Option<Arc<crate::lists::Lists>>,
    /// Fandom-level verdicts over the freeform vocabulary (ROADMAP A7). None means the
    /// neighbours page shows only the co-occurrence half and says nothing about taste.
    pub fandom_edges: Option<Arc<crate::fandoms::Edges>>,
    /// The owner's taste profile (SPEC §6a). None means the prior cannot apply and every
    /// response says so instead of leaning invisibly.
    pub owner_profile: Option<Arc<crate::profile::OwnerProfile>>,
    /// Precomputed tag -> works graph (ROADMAP P2). None means pools fall back to the mirror.
    pub tag_graph: Option<Arc<crate::taggraph::TagGraph>>,
    /// Precomputed text embeddings (`kindred-embed`). `None` means no sidecar: every surface
    /// then says the axis is absent instead of scoring against an empty vector.
    pub embed: Option<Arc<crate::embed::Embedding>>,
    /// Set when the sidecar's stamp disagrees with the live mirror. Sticky: the file is fixed by
    /// running `kindred-embed`, not by waiting.
    pub embed_off: AtomicBool,
    /// AO3's media taxonomy from the harvest catalogue. `None` when absent.
    pub catalog: Option<Arc<crate::catalog::Catalog>>,
    /// Full-mirror tag association. Empty until the first request that needs it:
    /// building it is a full pass over `work_tags`, and a batch job must never be
    /// able to hold readiness at 503 (it did, once).
    pub assoc: Arc<Assoc>,
    /// Scored candidate pools, keyed by (seed, cap, corpus identity). One pool
    /// serves every algorithm on that seed.
    pub pool_cache: Arc<crate::pool_cache::PoolCache>,
    pub self_test: Arc<std::sync::RwLock<SelfTest>>,
    /// Set while a mirror reload is building its index, so two reloads can never run at
    /// once (and so health can say "a reload is in flight" rather than "the numbers are
    /// odd").
    pub reloading: std::sync::atomic::AtomicBool,
    /// How many reloads have completed since boot, and how long the last one took.
    /// Exposed by `/api/v1/health` because a live corpus makes "when did this process
    /// last look at the file?" a question an operator actually asks.
    pub reloads: std::sync::atomic::AtomicU64,
    pub last_reload_ms: std::sync::atomic::AtomicU64,
}

#[derive(Default)]
pub struct Assoc {
    matrix: std::sync::RwLock<Option<Arc<crate::assoc::HeadMatrix>>>,
    building: std::sync::atomic::AtomicBool,
}

impl Assoc {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self) -> Option<Arc<crate::assoc::HeadMatrix>> {
        self.matrix.read().ok().and_then(|g| g.clone())
    }

    /// Forget the association matrix: a reload means the head matrix was computed over
    /// rows that may no longer exist.
    pub fn reset(&self) {
        if let Ok(mut m) = self.matrix.write() {
            *m = None;
        }
    }

    pub fn set(&self, m: crate::assoc::HeadMatrix) {
        if let Ok(mut g) = self.matrix.write() {
            *g = Some(Arc::new(m));
        }
        self.building
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }

    /// Only one thread may build; the rest get `false` and render "computing".
    pub fn try_start_build(&self) -> bool {
        !self
            .building
            .swap(true, std::sync::atomic::Ordering::SeqCst)
    }

    pub fn end_build(&self) {
        self.building
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

impl AppState {
    pub fn index(&self) -> Option<Arc<Index>> {
        self.index.read().ok().and_then(|g| g.clone())
    }
}

/// A fixed-window limiter per client key.
///
/// It counts SUCCESSFUL requests only: a 404 or a malformed seed must not
/// consume a reader's budget. That means the check happens before the work and
/// the record happens after a 2xx, which is why the two calls are separate.
pub struct RateLimiter {
    inner: Mutex<std::collections::HashMap<String, Window>>,
    hour: u32,
    day: u32,
    page_hour: u32,
    page_day: u32,
}

struct Window {
    hour_start: u64,
    day_start: u64,
    hour_count: u32,
    day_count: u32,
}

pub struct Limit {
    pub allowed: bool,
    pub retry_after: u64,
}

impl RateLimiter {
    pub fn new(hour: u32, day: u32) -> Self {
        Self {
            inner: Mutex::new(Default::default()),
            hour,
            day,
            page_hour: 1200,
            page_day: 20_000,
        }
    }

    /// A limiter whose HTML budget is explicit. One bucket, two budgets: the HTML
    /// surfaces build the same pools as the API and therefore need the same ceiling —
    /// they just need a much higher one, because a reader clicking through
    /// recommendations is doing the thing the site is for.
    pub fn with_page_limits(mut self, hour: u32, day: u32) -> Self {
        self.page_hour = hour;
        self.page_day = day;
        self
    }

    /// The budget for `/recommend` and `/works/{id}`.
    ///
    /// Keyed under a `page:` prefix in the same map: two windows per client, one per
    /// surface, so an API client exhausting 120/hour does not lock the reader out of
    /// the HTML pages and vice versa.
    pub fn check_page(&self, key: &str) -> Limit {
        self.check_scoped(&format!("page:{key}"), self.page_hour, self.page_day)
    }

    pub fn record_page(&self, key: &str) {
        self.record_scoped(&format!("page:{key}"), self.page_hour, self.page_day)
    }

    fn now() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }

    fn entry<'a>(
        guard: &'a mut std::collections::HashMap<String, Window>,
        key: &str,
        now: u64,
    ) -> &'a mut Window {
        let w = guard.entry(key.to_string()).or_insert(Window {
            hour_start: now,
            day_start: now,
            hour_count: 0,
            day_count: 0,
        });
        if now.saturating_sub(w.hour_start) >= 3600 {
            w.hour_start = now;
            w.hour_count = 0;
        }
        if now.saturating_sub(w.day_start) >= 86_400 {
            w.day_start = now;
            w.day_count = 0;
        }
        w
    }

    pub fn check(&self, key: &str) -> Limit {
        self.check_scoped(key, self.hour, self.day)
    }

    pub fn record(&self, key: &str) {
        self.record_scoped(key, self.hour, self.day)
    }

    fn check_scoped(&self, key: &str, hour: u32, day: u32) -> Limit {
        let now = Self::now();
        let mut guard = match self.inner.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        let w = Self::entry(&mut guard, key, now);
        if w.hour_count >= hour {
            return Limit {
                allowed: false,
                retry_after: 3600 - now.saturating_sub(w.hour_start),
            };
        }
        if w.day_count >= day {
            return Limit {
                allowed: false,
                retry_after: 86_400 - now.saturating_sub(w.day_start),
            };
        }
        Limit {
            allowed: true,
            retry_after: 0,
        }
    }

    fn record_scoped(&self, key: &str, _hour: u32, _day: u32) {
        let now = Self::now();
        let mut guard = match self.inner.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        let w = Self::entry(&mut guard, key, now);
        w.hour_count += 1;
        w.day_count += 1;
    }
}
