//! Glicko-2, ported from Glickman's paper (glicko.net/glicko/glicko2.pdf,
//! rev. 22 March 2022) and pinned to its published worked example.
//!
//! This is the rating maths the archived Go build used. It was ported line for
//! line rather than re-derived, because W6's hard gate is numeric parity with the
//! ratings already in `kindred.db`: a re-derivation that "looks right" would fail
//! that gate for reasons nobody could debug, and a port that passes it proves the
//! two implementations agree on the 15 ratings that exist.
//!
//! The five things that make a Glicko-2 implementation wrong in a way that still
//! looks plausible — v's published form, mu' using the new phi, the f(x) bracket,
//! the asymmetric bracket search, and the absence of an ln(10) — are each stated
//! at the function they live in.

use std::f64::consts::PI;

/// Glicko <-> Glicko-2 conversion factor (400 / ln 10).
pub const SCALE: f64 = 173.7178;
/// Constrains how fast volatility may move.
pub const TAU: f64 = 0.5;
/// Glickman's convergence tolerance for the volatility iteration.
pub const EPS: f64 = 1e-6;

pub const MU_INIT: f64 = 1500.0;
pub const PHI_INIT: f64 = 350.0;
pub const SIGMA_INIT: f64 = 0.06;

/// A draw is a DRAW, not an absence: the arena's "neither" is a judgement that
/// neither is preferable, and discarding it would bias ratings toward works that
/// only ever get compared decisively.
pub const WIN: f64 = 1.0;
pub const LOSS: f64 = 0.0;
pub const DRAW: f64 = 0.5;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rating {
    pub mu: f64,
    pub phi: f64,
    pub sigma: f64,
}

impl Rating {
    pub fn initial() -> Self {
        Rating {
            mu: MU_INIT,
            phi: PHI_INIT,
            sigma: SIGMA_INIT,
        }
    }
}

/// One opponent in a rating period. Volatility is deliberately absent: the paper
/// states the opponents' volatilities are not relevant.
#[derive(Debug, Clone, Copy)]
pub struct Opponent {
    pub mu: f64,
    pub phi: f64,
    pub score: f64,
    /// The voter's influence on this result, 0..1. Zero means UNSET, not silent —
    /// a caller that wants silence must drop the opponent before building the list.
    pub weight: f64,
}

fn weight_of(o: &Opponent) -> f64 {
    if o.weight <= 0.0 {
        1.0
    } else {
        o.weight
    }
}

fn g(phi: f64) -> f64 {
    1.0 / (1.0 + 3.0 * phi * phi / (PI * PI)).sqrt()
}

fn reduce_phi(phi: f64) -> f64 {
    phi / SCALE
}

fn reduced(mu: f64, phi: f64) -> (f64, f64) {
    ((mu - MU_INIT) / SCALE, reduce_phi(phi))
}

fn unreduced(mu: f64, phi: f64) -> (f64, f64) {
    (SCALE * mu + MU_INIT, SCALE * phi)
}

/// E(mu, mu_j, phi_j): the probability that `mu` beats `mu_j`. All inputs on the
/// Glicko scale; the gap and phi are reduced here, and only here.
pub fn expected(mu: f64, mu_j: f64, phi_j: f64) -> f64 {
    1.0 / (1.0 + (-g(reduce_phi(phi_j)) * (mu - mu_j) / SCALE).exp())
}

/// sum w_j g(phi_j)(s_j - E) — the evidence in the period.
pub fn residual_sum(mu: f64, ops: &[Opponent]) -> f64 {
    ops.iter()
        .map(|o| {
            weight_of(o) * g(reduce_phi(o.phi)) * (o.score - expected(mu, o.mu, o.phi))
        })
        .sum()
}

/// Step 3 in its PUBLISHED form: each opponent weighted by how decisive the game
/// was, v = [sum w_j g(phi_j)^2 E(1-E)]^-1. The pre-2012 draft form
/// 1/(1 + sum g^2) treats an expected result as informative as an upset.
pub fn variance(mu: f64, ops: &[Opponent]) -> f64 {
    let sum: f64 = ops
        .iter()
        .map(|o| {
            let e = expected(mu, o.mu, o.phi);
            let gp = g(reduce_phi(o.phi));
            weight_of(o) * gp * gp * e * (1.0 - e)
        })
        .sum();
    if sum == 0.0 {
        // Every comparison exactly 50/50 against a certain opponent: no
        // information. A large v is the honest answer, and it makes Update a
        // no-op rather than a division by zero.
        return f64::INFINITY;
    }
    1.0 / sum
}

pub fn delta(mu: f64, ops: &[Opponent]) -> f64 {
    variance(mu, ops) * residual_sum(mu, ops)
}

/// The paper's volatility objective. Discontinuous at the root, which is why step
/// 4 needs a bracketed iteration rather than Newton.
fn f(x: f64, a: f64, phi2: f64, v: f64, d: f64) -> f64 {
    let ex = x.exp();
    let den = phi2 + v + ex;
    ex * (d * d - phi2 - v - ex) / (2.0 * den * den) - (x - a) / (TAU * TAU)
}

/// Step 4, the Illinois variant of regula falsi. The bracket is asymmetric: A is
/// always ln(sigma^2), B is ln(delta^2 - phi^2 - v) when that is positive, and
/// otherwise a - k*tau found by searching LEFT.
pub fn volatility(phi: f64, sigma: f64, v: f64, d: f64) -> f64 {
    let phi2 = phi * phi;
    let a = (sigma * sigma).ln();
    let mut big_a = a;
    let mut big_b;
    if d * d > phi2 + v {
        big_b = (d * d - phi2 - v).ln();
    } else {
        let mut k = 1;
        while k < 100 && f(a - k as f64 * TAU, a, phi2, v, d) < 0.0 {
            k += 1;
        }
        if k >= 100 {
            return sigma;
        }
        big_b = a - k as f64 * TAU;
    }
    let mut fa = f(big_a, a, phi2, v, d);
    let mut fb = f(big_b, a, phi2, v, d);
    if fa.is_nan() || fb.is_nan() {
        return sigma;
    }
    if fa * fb > 0.0 {
        // No sign change, so no bracketed root. For finite inputs the branch
        // conditions guarantee one; this is defensive.
        return sigma;
    }
    if big_a > big_b {
        std::mem::swap(&mut big_a, &mut big_b);
        std::mem::swap(&mut fa, &mut fb);
    }
    let mut i = 0;
    while (big_b - big_a).abs() > EPS {
        if i > 200 {
            break;
        }
        let den = fb - fa;
        if den == 0.0 {
            break;
        }
        let c = big_a + (big_a - big_b) * fa / den;
        let fc = f(c, a, phi2, v, d);
        if fc * fb <= 0.0 {
            big_a = big_b;
            fa = fb;
        } else {
            fa /= 2.0;
        }
        big_b = c;
        fb = fc;
        i += 1;
    }
    (big_a / 2.0).exp()
}

fn finite(r: &Rating) -> bool {
    r.mu.is_finite() && r.phi.is_finite() && r.sigma.is_finite()
}

/// Steps 5–8: ONE call for the whole rating period. A per-click update moves a
/// rating several times further for the same results, which is the classic mistake
/// this batch form exists to avoid.
pub fn update(r: Rating, ops: &[Opponent]) -> Rating {
    if ops.is_empty() || !finite(&r) {
        return r;
    }
    // A single non-finite opponent would poison every later period that includes
    // this work, so non-finite opponents are DROPPED rather than aborting.
    let ops: Vec<Opponent> = ops
        .iter()
        .copied()
        .filter(|o| o.mu.is_finite() && o.phi.is_finite() && o.phi > 0.0)
        .collect();
    if ops.is_empty() {
        return r;
    }
    let v = variance(r.mu, &ops);
    if !v.is_finite() {
        return r;
    }
    let (mu, phi) = reduced(r.mu, r.phi);
    let d = delta(r.mu, &ops);
    let new_sigma = volatility(phi, r.sigma, v, d);

    // Step 6 caps phi pre-convergence; step 7 uses the NEW phi.
    let phi_star = (phi * phi + new_sigma * new_sigma).sqrt();
    let phi_new = 1.0 / (1.0 / (phi_star * phi_star) + 1.0 / v).sqrt();
    let mu_new = mu + phi_new * phi_new * residual_sum(r.mu, &ops);
    let (mu_new, phi_new) = unreduced(mu_new, phi_new);
    Rating {
        mu: mu_new,
        phi: phi_new,
        sigma: new_sigma,
    }
}

/// The paper's example: r 1500 / RD 200 / sigma 0.06 against (1400,30,W),
/// (1550,100,L), (1700,300,L) → r' 1464.06, RD' 151.52, sigma' 0.05999,
/// v 1.7785, delta -0.4834.
pub fn reference_example() -> (Rating, f64, f64) {
    let ops = [
        Opponent { mu: 1400.0, phi: 30.0, score: WIN, weight: 1.0 },
        Opponent { mu: 1550.0, phi: 100.0, score: LOSS, weight: 1.0 },
        Opponent { mu: 1700.0, phi: 300.0, score: LOSS, weight: 1.0 },
    ];
    let r = Rating { mu: 1500.0, phi: 200.0, sigma: 0.06 };
    (update(r, &ops), variance(r.mu, &ops), delta(r.mu, &ops))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_glickmans_worked_example() {
        let (r, v, d) = reference_example();
        assert!((v - 1.7785).abs() < 0.001, "v = {v}");
        assert!((d + 0.4834).abs() < 0.001, "delta = {d}");
        assert!((r.mu - 1464.06).abs() < 0.5, "mu = {}", r.mu);
        assert!((r.phi - 151.52).abs() < 0.5, "phi = {}", r.phi);
        assert!((r.sigma - 0.05999).abs() < 0.0005, "sigma = {}", r.sigma);
    }

    #[test]
    fn a_win_moves_a_rating_up_and_a_loss_down() {
        let r = Rating::initial();
        let win = update(r, &[Opponent { mu: 1500.0, phi: 350.0, score: WIN, weight: 1.0 }]);
        let loss = update(r, &[Opponent { mu: 1500.0, phi: 350.0, score: LOSS, weight: 1.0 }]);
        assert!(win.mu > 1500.0, "win mu {}", win.mu);
        assert!(loss.mu < 1500.0, "loss mu {}", loss.mu);
        assert!((win.mu - 1500.0) + (loss.mu - 1500.0) < 1e-9, "the pair is symmetric");
    }

    /// The bound that makes W6's parity failure diagnosable: one comparison moves a
    /// fresh rating's deviation from 350 to no lower than **247.19** (measured here
    /// over the most extreme opponents and results in the data). A stored row
    /// claiming `comparisons = 1` and `phi = 222.57` therefore cannot be the product
    /// of one fold, whatever the opponent was — which is why the replay disagrees
    /// with the table, and why the table, not the port, is the thing that is wrong.
    #[test]
    fn one_comparison_cannot_tighten_a_fresh_rating_below_245() {
        let mut best = f64::INFINITY;
        for opp_phi in [30.0, 100.0, 193.53, 300.0, 350.0] {
            for gap in [-400.0, 0.0, 100.0] {
                for score in [WIN, DRAW, LOSS] {
                    let r = update(
                        Rating::initial(),
                        &[Opponent { mu: 1500.0 + gap, phi: opp_phi, score, weight: 1.0 }],
                    );
                    best = best.min(r.phi);
                }
            }
        }
        assert!(best > 245.0, "best single-fold phi was {best}");
    }

    #[test]
    fn no_opponents_leave_the_rating_alone() {
        let r = Rating::initial();
        assert_eq!(update(r, &[]), r);
    }
}
