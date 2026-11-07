//! Association statistics that survive small counts.
//!
//! Lift (`observed / expected`) is the readable number, and it is a bad number on
//! its own: with two expected shared works, observing four gives "lift 2.0×" and
//! that is noise. So every pair also carries:
//!
//! * **NPMI**, normalised pointwise mutual information, bounded to [-1, 1] so two
//!   pairs can be compared without caring how rare they are. The limit at zero
//!   co-occurrence is -1 (maximally negative), which is what `co == 0` returns.
//! * **G²**, the log-likelihood ratio over the 2×2 contingency table. It is the
//!   statistic to quote when a cell is small — unlike a ratio, it does not blow up
//!   on a denominator of one.
//! * **A shrunken lift**: `co/(co+k)` of the raw lift plus `k/(co+k)` of 1.0, i.e.
//!   a handful of extra co-occurrences cannot produce a confident ratio. Five
//!   shared works pull a lift of 40 back to 5; five hundred leave it at 39.6.
//!
//! Not applied: a significance test per pair. With 2,232 head tags there are 2.5M
//! pairs, and at any sane alpha a few thousand will be "significant" by chance.
//! G² is reported as a magnitude, not as a verdict.

/// One pair's numbers. `underpowered` is set when the expected co-occurrence is
/// below five: the page says so instead of printing a confident ratio.
#[derive(Debug, Clone, Copy)]
pub struct Stats {
    pub lift: f64,
    pub npmi: f64,
    pub g2: f64,
    pub shrunk: f64,
    pub expected: f64,
    pub underpowered: bool,
}

/// Pseudo-count for the Dirichlet-style shrinkage, in shared works.
pub const SHRINK_K: f64 = 5.0;
/// Below this many expected shared works a ratio is noise, not evidence.
pub const MIN_EXPECTED: f64 = 5.0;

pub fn stats(co: u32, a: f64, b: f64, n: f64) -> Stats {
    stats_with(co, a, b, n, SHRINK_K)
}

pub fn stats_with(co: u32, a: f64, b: f64, n: f64, k: f64) -> Stats {
    let co_f = co as f64;
    let expected = if n > 0.0 { a * b / n } else { 0.0 };
    let lift = if expected > 0.0 { co_f / expected } else { 0.0 };

    // NPMI = PMI / -ln(p_ab), with p_ab the observed joint probability.
    let npmi = if co == 0 || a <= 0.0 || b <= 0.0 || n <= 0.0 {
        -1.0
    } else {
        let p_ab = co_f / n;
        let p_a = a / n;
        let p_b = b / n;
        if p_ab >= 1.0 {
            // Both tags accompany every work in the mirror.
            0.0
        } else {
            let pmi = (p_ab / (p_a * p_b)).ln();
            (pmi / -p_ab.ln()).clamp(-1.0, 1.0)
        }
    };

    // G² over the 2×2 table: both, A only, B only, neither.
    let e11 = expected;
    let cells = [
        (co_f, e11),
        ((a - co_f).max(0.0), (a - e11).max(0.0)),
        ((b - co_f).max(0.0), (b - e11).max(0.0)),
        ((n - a - b + co_f).max(0.0), (n - a - b + e11).max(0.0)),
    ];
    let g2 = 2.0
        * cells
            .iter()
            .map(|(o, e)| if *o > 0.0 && *e > 0.0 { o * (o / e).ln() } else { 0.0 })
            .sum::<f64>();

    let weight = if co_f + k > 0.0 { co_f / (co_f + k) } else { 0.0 };
    let shrunk = weight * lift + (1.0 - weight) * 1.0;

    Stats {
        lift,
        npmi,
        g2,
        shrunk,
        expected,
        underpowered: expected < MIN_EXPECTED,
    }
}
