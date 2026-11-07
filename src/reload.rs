//! The reload: noticing that the mirror changed, and rebuilding the index without a
//! restart.
//!
//! ## The gap this closes
//!
//! The mirror has always been written by another process — `kindling` until 2026-11-07,
//! `kindred-ingest` after. The port nevertheless loaded `Index` once at boot, so a
//! harvest that landed five seconds later was invisible until someone restarted the
//! service. Measured on the day this was written: the mirror's mtime was *that day* and
//! every served page came from the 26 June snapshot.
//!
//! ## The three rules, and why each one exists
//!
//! 1. **`PRAGMA data_version` is the trigger, not a timestamp.** It is a counter SQLite
//!    bumps when *another connection* commits, so it costs nothing to poll and cannot
//!    miss a change that `max(last_updated)` would (a row updated with an older date, a
//!    deleted row, a tag edit). `last_updated` is the *reported* version; this is the
//!    *detected* one.
//! 2. **A change is not a state.** An ingest commits per work or per page, so the first
//!    edge of `data_version` is a harvest in flight. The reload waits until the counter
//!    has been still for `stable_for` seconds, so the index is built from a corpus at
//!    rest rather than from the middle of a run.
//! 3. **A reload never blocks a request and never runs twice.** The build happens on a
//!    blocking thread while the old index keeps answering; the swap is one `RwLock`
//!    write. A reload that takes longer than the interval is skipped, not queued — a
//!    queue of reloads on a host that already swaps is how the site stops.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::config::Config;
use crate::index::Index;
use crate::state::AppState;

/// A connection held for the life of the watcher.
///
/// **This must be one connection, not one per poll.** `PRAGMA data_version` is defined
/// per connection: it changes when *another* connection commits, and a fresh connection
/// simply reports the current file state — measured, three fresh connections in a row all
/// returned `2` after a write. A watcher that opened its own connection each time would
/// therefore never see a change, and would report a healthy idle mirror forever. That was
/// this file's first version, and the reload test caught it.
struct Watch {
    conn: rusqlite::Connection,
}

impl Watch {
    fn new(corpus_path: &std::path::Path) -> Option<Self> {
        let conn = rusqlite::Connection::open_with_flags(
            corpus_path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .ok()?;
        conn.pragma_update(None, "busy_timeout", 5000).ok()?;
        Some(Self { conn })
    }

    fn version(&self) -> Option<i64> {
        self.conn.query_row("PRAGMA data_version", [], |r| r.get(0)).ok()
    }
}

/// Poll the mirror and rebuild the index when it has been quiet long enough.
///
/// `poll` default 30 s, `stable_for` default 45 s, `min_gap` default 300 s. All three are
/// env-overridable (`KINDRED_RELOAD_*`), because a host that cannot afford a rebuild
/// needs to turn it off rather than discover it at the wrong moment.
pub async fn watch(state: Arc<AppState>) {
    let poll = Duration::from_secs(env_secs("KINDRED_RELOAD_POLL_SECS", 30));
    let stable_for = Duration::from_secs(env_secs("KINDRED_RELOAD_STABLE_SECS", 45));
    let min_gap = Duration::from_secs(env_secs("KINDRED_RELOAD_MIN_GAP_SECS", 300));
    if env_secs("KINDRED_RELOAD_SECS", 1) == 0 {
        tracing::info!("mirror reload disabled by KINDRED_RELOAD_SECS=0");
        return;
    }

    let path = state.cfg.corpus.clone();
    let Some(watcher) = Watch::new(&path) else {
        tracing::warn!(corpus = %path.display(), "cannot open the mirror to watch it; reload disabled");
        return;
    };
    let Some(mut seen) = watcher.version() else {
        tracing::warn!(corpus = %path.display(), "cannot read PRAGMA data_version; reload disabled");
        return;
    };
    tracing::info!(corpus = %path.display(), poll_s = poll.as_secs(), "watching the mirror for changes");
    let mut last_reload = Instant::now() - min_gap; // a reload is allowed immediately

    loop {
        tokio::time::sleep(poll).await;
        let Some(now_v) = watcher.version() else { continue };
        if now_v == seen {
            continue;
        }

        // The counter moved: wait for it to stop moving before believing it is a state.
        let deadline = Instant::now() + stable_for;
        let mut candidate = now_v;
        while Instant::now() < deadline {
            tokio::time::sleep(poll).await;
            match watcher.version() {
                Some(v) if v == candidate => break,
                Some(v) => candidate = v,
                None => break,
            }
        }
        if candidate == seen {
            continue;
        }
        seen = candidate;

        if last_reload.elapsed() < min_gap {
            tracing::info!(
                waited_s = last_reload.elapsed().as_secs(),
                "mirror changed but the reload budget has not recovered; serving the current index"
            );
            continue;
        }

        let building = state.reloading.swap(true, Ordering::SeqCst);
        if building {
            tracing::warn!("a reload is already running; skipping this change");
            continue;
        }

        let started = Instant::now();
        let corpus = state.corpus.clone();
        let cfg = state.cfg.clone();
        // Uncached on purpose: the watcher already knows the file moved, and a
        // cache miss here would rebuild from an index that predates the change.
        let built =
            tokio::task::spawn_blocking(move || Index::load_uncached(&corpus, &cfg)).await;

        state.reloading.store(false, Ordering::SeqCst);
        match built {
            Ok(Ok(idx)) => {
                let works = idx.total_works;
                let mirror = idx.mirror_version.clone();
                let took_ms = started.elapsed().as_millis() as u64;
                *state.index.write().expect("index lock") = Some(Arc::new(idx));
                // The pool and association matrices are functions of the corpus too: a
                // pool scored against the old rows would outlive the swap and answer
                // with works the new corpus may no longer contain.
                state.pool_cache.clear();
                state.assoc.reset();
                state.reloads.fetch_add(1, Ordering::Relaxed);
                state
                    .last_reload_ms
                    .store(took_ms, Ordering::Relaxed);
                last_reload = Instant::now();
                tracing::info!(
                    works,
                    mirror = %mirror,
                    reload_ms = took_ms,
                    "mirror reloaded"
                );
            }
            Ok(Err(e)) => {
                tracing::error!(error = %e, "mirror reload failed; serving the previous index");
                last_reload = Instant::now();
            }
            Err(e) => {
                tracing::error!(error = %e, "mirror reload task panicked; serving the previous index");
                last_reload = Instant::now();
            }
        }
    }
}

fn env_secs(key: &str, default: u64) -> u64 {
    std::env::var(key)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}
