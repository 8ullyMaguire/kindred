//! Held-out evaluation with a paired bootstrap, and the promotion rule built on it.
//!
//! The question `/eval` answers is not "which algorithm is better" but "is the
//! difference between these two bigger than the noise in this corpus". So every
//! number here is a paired comparison over the same readers and the same seeds:
//! for each reader one work is held out, both algorithms recommend from it, and we
//! count how many of that reader's other works come back.
//!
//! The rule is fixed before the data arrives:
//!
//! * fewer than [`MIN_READERS`] readers → NO VERDICT, whatever the means say;
//! * a 95% bootstrap interval on the paired difference that straddles zero → NO
//!   VERDICT;
//! * otherwise the interval's sign decides.
//!
//! A pair of means is not a result. On this corpus 6,262 readers hold 180,697
//! interactions, but the distribution is brutally skewed (the top reader has 301
//! bookmarks), so sampling error dominates any small effect — which is exactly why
//! the interval, not the mean, gates the decision.

use std::collections::HashSet;

use crate::engine::{Engine, RecReq};
use crate::error::AppResult;
use crate::model::{WorkId, WorkLite};

/// Below this many paired readers the answer is "come back with more data".
pub const MIN_READERS: usize = 30;
/// Bootstrap resamples. 2,000 gives a stable 95% interval and costs microseconds.
pub const RESAMPLES: usize = 2000;

#[derive(Debug, Clone)]
pub struct Report {
    pub readers: usize,
    pub k: usize,
    pub algo_a: String,
    pub algo_b: String,
    pub recall_a: f64,
    pub recall_b: f64,
    pub diff: f64,
    pub ci_lo: f64,
    pub ci_hi: f64,
    /// "promote" | "reject" | "no-verdict"
    pub verdict: &'static str,
    pub why: String,
}

impl Report {
    pub fn is_verdict(&self) -> bool {
        self.verdict != "no-verdict"
    }
}

fn arm_for(algo: &str, k: usize, pool: usize) -> RecReq {
    RecReq::new(k, pool, "full".to_string()).with_algo(if algo.is_empty() || algo == "full" {
        None
    } else {
        Some(algo.to_string())
    })
}

/// Share of the reader's held-out works that the algorithm returned in the top k.
fn recall_for(engine: &Engine, seed: WorkId, held: &HashSet<WorkId>, req: &RecReq) -> f64 {
    let Ok(rec) = engine.recommend(seed, req) else {
        return 0.0;
    };
    let hits = rec
        .items
        .iter()
        .filter(|item| held.contains(&item.card.id))
        .count();
    let denom = held.len().min(req.n.max(1));
    if denom == 0 {
        0.0
    } else {
        hits as f64 / denom as f64
    }
}

/// One deterministic seed per reader: the most recently added work they have (the
/// table has no ordering guarantee, so we take the smallest id — stable across runs
/// and independent of the algorithm being judged).
fn seed_for(works: &[WorkId], index: &crate::index::Index) -> Option<WorkId> {
    works
        .iter()
        .copied()
        .filter(|id| index.work(*id).is_some())
        .min()
}

pub fn run(
    engine: &Engine,
    algo_a: &str,
    algo_b: &str,
    max_readers: usize,
    k: usize,
    min_readers: usize,
) -> AppResult<Report> {
    let lists = engine.corpus.reader_lists(3, max_readers)?;
    let req_a = arm_for(algo_a, k, engine.cfg_pool_cap());
    let req_b = arm_for(algo_b, k, engine.cfg_pool_cap());

    let mut deltas: Vec<f64> = Vec::new();
    let mut sum_a = 0.0;
    let mut sum_b = 0.0;

    for (_user, works) in &lists {
        let Some(seed) = seed_for(works, &engine.index) else {
            continue;
        };
        let held: HashSet<WorkId> = works.iter().copied().filter(|w| *w != seed).collect();
        if held.len() < 2 {
            continue;
        }
        let a = recall_for(engine, seed, &held, &req_a);
        let b = recall_for(engine, seed, &held, &req_b);
        sum_a += a;
        sum_b += b;
        deltas.push(a - b);
    }

    let n = deltas.len();
    let (recall_a, recall_b) = if n == 0 {
        (0.0, 0.0)
    } else {
        (sum_a / n as f64, sum_b / n as f64)
    };
    let diff = recall_a - recall_b;
    let (lo, hi) = bootstrap_ci(&deltas);

    let (verdict, why) = if n < min_readers {
        (
            "no-verdict",
            format!(
                "only {n} paired readers; the floor is {min_readers}. NO VERDICT — \
                 this is not evidence, it is a sample."
            ),
        )
    } else if lo <= 0.0 && hi >= 0.0 {
        (
            "no-verdict",
            format!(
                "the 95% interval on the paired difference [{lo:+.4}, {hi:+.4}] \
                 straddles zero. NO VERDICT — the ranking may as well be unchanged."
            ),
        )
    } else if diff > 0.0 {
        (
            "promote",
            format!("{algo_a} beats {algo_b}: [{lo:+.4}, {hi:+.4}] excludes zero."),
        )
    } else {
        (
            "reject",
            format!("{algo_a} loses to {algo_b}: [{lo:+.4}, {hi:+.4}] excludes zero."),
        )
    };

    Ok(Report {
        readers: n,
        k,
        algo_a: if algo_a.is_empty() { "full".into() } else { algo_a.into() },
        algo_b: if algo_b.is_empty() { "full".into() } else { algo_b.into() },
        recall_a,
        recall_b,
        diff,
        ci_lo: lo,
        ci_hi: hi,
        verdict,
        why,
    })
}

/// Percentile bootstrap over the paired differences. Deterministic (a fixed LCG),
/// so two runs over the same data print the same interval.
pub fn bootstrap_ci(deltas: &[f64]) -> (f64, f64) {
    if deltas.is_empty() {
        return (0.0, 0.0);
    }
    let mut state: u64 = 0x2545_F491_4F6C_DD1D;
    let mut means: Vec<f64> = Vec::with_capacity(RESAMPLES);
    for _ in 0..RESAMPLES {
        let mut sum = 0.0;
        for _ in 0..deltas.len() {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let idx = ((state >> 33) as usize) % deltas.len();
            sum += deltas[idx];
        }
        means.push(sum / deltas.len() as f64);
    }
    means.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let lo = means[(0.025 * means.len() as f64) as usize];
    let hi = means[((0.975 * means.len() as f64) as usize).min(means.len() - 1)];
    (lo, hi)
}

/// A held-out dump, for the `--dump-users` flag: one line per reader with the seed,
/// how many works were held out, and the recall of each arm.
pub fn dump_line(user: i64, seed: WorkId, held: usize, a: f64, b: f64) -> String {
    format!("{{\"user\":{user},\"seed\":{seed},\"held_out\":{held},\"a\":{a:.4},\"b\":{b:.4}}}")
}

/// Works a reader bookmarked, for the dump. Kept here so the CLI does not have to
/// know the corpus layout.
pub fn describe(work: Option<&WorkLite>) -> String {
    work.map(|w| w.title.clone()).unwrap_or_else(|| "-".into())
}
