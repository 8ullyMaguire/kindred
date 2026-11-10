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
    /// The pool source masks the two arms ran with. Two arms that differ only by mask have the
    /// SAME algo name, so without this a report reads "full vs full" and the number is
    /// unattributable — which is exactly how the first R4 run printed.
    pub sources_a: u8,
    pub sources_b: u8,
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

/// A pool source mask as a word. Two arms differing only by mask share an algo name, so the
/// report has to name the mask or it prints "full beats full".
fn mask_label(mask: u8) -> String {
    if mask & crate::pool_cache::SRC_ALL == crate::pool_cache::SRC_ALL {
        return "all".to_string();
    }
    if mask == 0 {
        return "none".to_string();
    }
    let mut parts: Vec<&str> = Vec::new();
    if mask & crate::pool_cache::SRC_TAG != 0 {
        parts.push("tags");
    }
    if mask & crate::pool_cache::SRC_COLLAB != 0 {
        parts.push("collab");
    }
    if mask & crate::pool_cache::SRC_NEIGHBOUR != 0 {
        parts.push("neighbours");
    }
    parts.join("+")
}

fn arm_for(algo: &str, k: usize, pool: usize, sources: u8) -> RecReq {
    RecReq::new(k, pool, "full".to_string())
        .with_algo(if algo.is_empty() || algo == "full" {
            None
        } else {
            Some(algo.to_string())
        })
        .with_sources(sources)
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
    sources_a: u8,
    sources_b: u8,
) -> AppResult<Report> {
    let lists = engine.corpus.reader_lists(3, max_readers)?;
    let req_a = arm_for(algo_a, k, engine.cfg_pool_cap(), sources_a);
    // A source mask is a POOL change, not a weighting one: the two arms may therefore also
    // differ only by mask, which is what row R4 measures (`docs/ROADMAP.md`).
    let req_b = arm_for(algo_b, k, engine.cfg_pool_cap(), sources_b);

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

    // Named BEFORE the verdict, because both arms are commonly called "full" and an empty
    // name printed "VERDICT: PROMOTE —  beats :" on the first R4 run.
    let name_a = if algo_a.is_empty() { "full" } else { algo_a };
    let name_b = if algo_b.is_empty() { "full" } else { algo_b };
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
            format!(
                "A ({}, pool {}) beats B ({}, pool {}): [{lo:+.4}, {hi:+.4}] excludes zero.",
                name_a,
                mask_label(sources_a),
                name_b,
                mask_label(sources_b)
            ),
        )
    } else {
        (
            "reject",
            format!(
                "A ({}, pool {}) loses to B ({}, pool {}): [{lo:+.4}, {hi:+.4}] excludes zero.",
                name_a,
                mask_label(sources_a),
                name_b,
                mask_label(sources_b)
            ),
        )
    };

    Ok(Report {
        sources_a,
        sources_b,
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

/// Percentile bootstrap over the paired differences.
///
/// The arithmetic now lives in `polaris-eval` (K5) so two products cannot publish two
/// intervals for the same two dumps. This wrapper is kept because it is the name every call
/// site and test in this repo already uses, and the delegation is asserted by
/// `tests/eval_parity_test.rs`, not assumed.
pub fn bootstrap_ci(deltas: &[f64]) -> (f64, f64) {
    polaris_eval::paired::bootstrap_ci(deltas)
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

/// What fraction of a reader's held-out bookmarks was even a CANDIDATE.
///
/// This is the ceiling on every ranking number the site reports: a recommendation
/// surface cannot return work 4 if work 4 was never in the pool. It is measured by
/// building the real pool (`Engine::pool_members`) for each reader's seed and asking
/// membership — not by re-scoring, so the answer is independent of every weight.
///
/// The per-source columns are "any" (the work was reachable this way, possibly among
/// several) and "only" (dropping this source would lose it). "Only" is the column a
/// pool change has to be argued against.
#[derive(Debug, Clone, Default)]
pub struct PoolRecall {
    pub readers: usize,
    pub pairs: usize,
    pub in_pool: usize,
    pub recall: f64,
    pub ci_lo: f64,
    pub ci_hi: f64,
    /// Any-attribution counts, in the order tag / collab / neighbour.
    pub any: [usize; 3],
    /// Exclusive counts: the target was in the pool through this source and no other.
    pub only: [usize; 3],
    /// Distinct works the sampled pools reach, and the corpus they are drawn from.
    pub reached: usize,
    pub corpus: usize,
    /// Mean pool size of the sampled seeds, so the denominator is stated.
    pub pool_size: f64,
}

const SRC_BITS: [u8; 3] = [
    crate::pool_cache::SRC_TAG,
    crate::pool_cache::SRC_COLLAB,
    crate::pool_cache::SRC_NEIGHBOUR,
];

/// Build a pool per reader and ask, for every held-out work, whether it was in it.
///
/// Cost is one pool build per reader (11 s cold / 0.3 s warm on the reference host at
/// cap 1,200), so `max_readers` is a wall-clock knob, not a statistical one: the
/// interval is reported either way and the floor is [`MIN_READERS`].
pub fn pool_recall(engine: &Engine, max_readers: usize, pool_cap: usize) -> AppResult<PoolRecall> {
    let lists = engine.corpus.reader_lists(3, max_readers)?;
    let mut out = PoolRecall {
        corpus: engine.index.total_works as usize,
        ..Default::default()
    };
    let mut per_reader: Vec<f64> = Vec::new();
    let mut reached: HashSet<WorkId> = HashSet::new();
    let mut pool_sizes: Vec<usize> = Vec::new();

    for (_user, works) in &lists {
        let Some(seed) = seed_for(works, &engine.index) else {
            continue;
        };
        let held: Vec<WorkId> = works.iter().copied().filter(|w| *w != seed).collect();
        if held.len() < 2 {
            continue;
        }
        let Ok(members) = engine.pool_members(seed, pool_cap, crate::pool_cache::SRC_ALL) else {
            continue;
        };
        pool_sizes.push(members.len());
        for (id, _) in &members {
            reached.insert(*id);
        }
        let by_id: std::collections::HashMap<WorkId, u8> = members.into_iter().collect();
        let mut hits = 0usize;
        for target in &held {
            out.pairs += 1;
            match by_id.get(target) {
                Some(bits) => {
                    hits += 1;
                    out.in_pool += 1;
                    for (i, bit) in SRC_BITS.iter().enumerate() {
                        if bits & bit != 0 {
                            out.any[i] += 1;
                        }
                    }
                    if bits.count_ones() == 1 {
                        for (i, bit) in SRC_BITS.iter().enumerate() {
                            if bits & bit != 0 {
                                out.only[i] += 1;
                            }
                        }
                    }
                }
                None => {
                    // Not a candidate at all, by any path. This is the number the
                    // pool discussion is about.
                }
            }
        }
        out.readers += 1;
        per_reader.push(hits as f64 / held.len() as f64);
    }

    out.reached = reached.len();
    out.pool_size = if pool_sizes.is_empty() {
        0.0
    } else {
        pool_sizes.iter().sum::<usize>() as f64 / pool_sizes.len() as f64
    };
    out.recall = if out.pairs == 0 {
        0.0
    } else {
        out.in_pool as f64 / out.pairs as f64
    };
    let (lo, hi) = bootstrap_ci(&per_reader);
    out.ci_lo = lo;
    out.ci_hi = hi;
    Ok(out)
}
