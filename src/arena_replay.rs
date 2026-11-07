//! Offline replay of the recorded arena, for W6's parity gate.
//!
//! The hard question before enabling any write is: does the Rust rating maths
//! reproduce the ratings already in `kindred.db`? This module answers it by reading
//! a **copy** of the state DB — never the live file, and never on a request path —
//! replaying `arena_comparisons` through [`crate::glicko`], and comparing the result
//! work by work against `arena_ratings`.
//!
//! Two things make the comparison meaningful rather than decorative:
//!
//! * the period is the whole recorded set, from `Initial()`, because the Go build
//!   folded these 16 judgements in a single batch (period 2);
//! * the voter's influence is `agreement^2` with the floor the Go build used
//!   (`agreeFloor = 0.05`), applied to BOTH sides of a comparison, because the
//!   influence belongs to the result and not to one of the two works.
//!
//! A work that the replay touches but the table does not (or the reverse) is
//! reported rather than silently skipped: a parity check that quietly compares
//! fewer rows than exist is a check that passes for the wrong reason.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use rusqlite::Connection;

use crate::error::{AppError, AppResult};
use crate::glicko::{self, Opponent, Rating};

/// Below this influence a comparison is dropped from the period entirely.
pub const AGREE_FLOOR: f64 = 0.05;

#[derive(Debug, Clone)]
pub struct Judged {
    pub id: i64,
    pub judged_at: String,
    pub work_a: i64,
    pub work_b: i64,
    pub choice: String,
    pub agreement: f64,
}

pub fn influence_of(agreement: f64) -> f64 {
    if agreement <= 0.0 {
        0.0
    } else {
        agreement * agreement
    }
}

/// Read the judged comparisons from a state-DB **copy**, in id order.
///
/// The path is required and is checked to exist before anything is opened: this
/// function must never be pointed at the live database by accident, so it takes an
/// argument instead of reading configuration.
pub fn load(path: &Path) -> AppResult<Vec<Judged>> {
    if !path.is_file() {
        return Err(AppError::BadRequest(format!(
            "arena replay needs a state DB copy, {} does not exist",
            path.display()
        )));
    }
    let conn = Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let mut st = conn.prepare(
        "SELECT id, work_a, work_b, choice, agreement, judged_at \
         FROM arena_comparisons \
         WHERE judged_at IS NOT NULL AND choice IS NOT NULL ORDER BY judged_at, id",
    )?;
    let rows = st.query_map([], |r| {
        Ok(Judged {
            id: r.get(0)?,
            work_a: r.get(1)?,
            work_b: r.get(2)?,
            choice: r.get(3)?,
            agreement: r.get(4)?,
            judged_at: r.get(5)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// The stored ratings, keyed by work.
pub fn stored(path: &Path) -> AppResult<HashMap<i64, (f64, f64, i64)>> {
    let conn = Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let mut st = conn.prepare("SELECT work_id, mu, phi, comparisons FROM arena_ratings")?;
    let rows = st.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?))))?;
    let mut out = HashMap::new();
    for row in rows {
        let (id, v) = row?;
        out.insert(id, v);
    }
    Ok(out)
}

/// The period boundaries, from `arena_rating_history`: the batch wrote one history
/// row per work per period, all sharing the period's timestamp. Those timestamps
/// are the only record of where one rating period ended and the next began, and a
/// replay that ignores them folds five periods into one and produces ratings that
/// differ from the stored ones by tens of points (measured: max |dmu| 107.1).
pub fn periods(path: &Path) -> AppResult<Vec<(i64, String)>> {
    let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut st = conn.prepare(
        "SELECT period, MAX(at) FROM arena_rating_history GROUP BY period ORDER BY period",
    )?;
    let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// Apply one period's comparisons to `pre`, returning the new ratings. Works that
/// did not compete keep their rating: the paper's inactivity step is a separate,
/// explicit call, and the batch does not decay works it just rated.
pub fn apply_period(
    pre: &HashMap<i64, Rating>,
    judged: &[&Judged],
) -> HashMap<i64, Rating> {
    let mut opponents: HashMap<i64, Vec<Opponent>> = HashMap::new();
    for j in judged {
        let influence = influence_of(j.agreement);
        if influence < AGREE_FLOOR {
            continue;
        }
        let (winner, loser, score) = match j.choice.as_str() {
            "a" => (j.work_a, j.work_b, glicko::WIN),
            "b" => (j.work_b, j.work_a, glicko::WIN),
            "neither" => (j.work_a, j.work_b, glicko::DRAW),
            _ => continue,
        };
        // The opponents' PRE-period ratings, for both sides. Using updated ratings
        // here makes the result depend on iteration order.
        let rw = pre.get(&winner).copied().unwrap_or_else(Rating::initial);
        let rl = pre.get(&loser).copied().unwrap_or_else(Rating::initial);
        opponents.entry(winner).or_default().push(Opponent {
            mu: rl.mu,
            phi: rl.phi,
            score,
            weight: influence,
        });
        opponents.entry(loser).or_default().push(Opponent {
            mu: rw.mu,
            phi: rw.phi,
            score: 1.0 - score,
            weight: influence,
        });
    }

    let mut out = pre.clone();
    for (work, ops) in opponents {
        let cur = pre.get(&work).copied().unwrap_or_else(Rating::initial);
        out.insert(work, glicko::update(cur, &ops));
    }
    out
}

/// Replay every period in order, from `Initial()`.
///
/// `folds` exists to test a hypothesis about the data, not as a feature: the stored
/// ratings look like a period applied TWICE, which is what the archived Go build's
/// own comment describes ("an inclusive `>=` bound ... folds the same game into two
/// periods and the rating moves twice for one judgement"). With `folds = 2` this
/// reproduces that, so a parity failure can name its cause instead of saying
/// "numbers differ".
pub fn replay_with(judged: &[Judged], bounds: &[(i64, String)], folds: usize) -> HashMap<i64, Rating> {
    let mut state: HashMap<i64, Rating> = HashMap::new();
    let mut prev: Option<String> = None;
    for (_period, at) in bounds {
        let in_period: Vec<&Judged> = judged
            .iter()
            .filter(|j| j.judged_at.as_str() > prev.as_deref().unwrap_or("") && j.judged_at <= *at)
            .collect();
        if in_period.is_empty() {
            prev = Some(at.clone());
            continue;
        }
        for _ in 0..folds.max(1) {
            state = apply_period(&state, &in_period);
        }
        prev = Some(at.clone());
    }
    state
}

#[derive(Debug, Clone)]
pub struct Disagreement {
    pub work: i64,
    pub mu_new: f64,
    pub mu_stored: f64,
    pub phi_new: f64,
    pub phi_stored: f64,
}

#[derive(Debug, Default)]
pub struct Parity {
    pub compared: usize,
    pub max_dmu: f64,
    pub max_dphi: f64,
    pub rows: Vec<Disagreement>,
    pub replay_only: Vec<i64>,
    pub stored_only: Vec<i64>,
}

impl Parity {
    pub fn passes(&self, tol: f64) -> bool {
        self.compared > 0
            && self.max_dmu < tol
            && self.max_dphi < tol
            && self.replay_only.is_empty()
            && self.stored_only.is_empty()
    }
}

/// Compare a replay against the stored table at an absolute tolerance.
pub fn replay(judged: &[Judged], bounds: &[(i64, String)]) -> HashMap<i64, Rating> {
    replay_with(judged, bounds, 1)
}

pub fn compare_with(path: &Path, tol: f64, folds: usize) -> AppResult<Parity> {
    let judged = load(path)?;
    let bounds = periods(path)?;
    let replay = replay_with(&judged, &bounds, folds);
    let stored = stored(path)?;

    let mut out = Parity::default();
    let replay_ids: HashSet<i64> = replay.keys().copied().collect();
    let stored_ids: HashSet<i64> = stored.keys().copied().collect();
    out.replay_only = replay_ids.difference(&stored_ids).copied().collect();
    out.stored_only = stored_ids.difference(&replay_ids).copied().collect();
    out.replay_only.sort_unstable();
    out.stored_only.sort_unstable();

    for (work, r) in &replay {
        let Some((mu, phi, _)) = stored.get(work) else {
            continue;
        };
        out.compared += 1;
        out.max_dmu = out.max_dmu.max((r.mu - mu).abs());
        out.max_dphi = out.max_dphi.max((r.phi - phi).abs());
        out.rows.push(Disagreement {
            work: *work,
            mu_new: r.mu,
            mu_stored: *mu,
            phi_new: r.phi,
            phi_stored: *phi,
        });
    }
    out.rows.sort_by_key(|d| d.work);
    let _ = tol;
    Ok(out)
}

pub fn compare(path: &Path, tol: f64) -> AppResult<Parity> {
    compare_with(path, tol, 1)
}
