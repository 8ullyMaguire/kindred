//! The bootstrap is adopted from `polaris-eval`, and this test is the adoption proof.
//!
//! A delegation that nobody asserts is a comment. The properties that matter:
//!
//! * the numbers did not move (the extraction is a refactor);
//! * the reported interval is a property of the DATA, not of the caller's iteration order —
//!   the bug that made the same two dumps print two different intervals;
//! * NO VERDICT is reported as NO VERDICT, with a reason, rather than as a tie.
//!
//! Note what is deliberately NOT asserted: `bootstrap_ci(&[...])` on a reversed slice gives a
//! different (equally valid) interval, because a bootstrap resamples positions. Determinism
//! comes from `compare`, which sorts the paired deltas before resampling. Asserting the wrong
//! layer would have made this test either false or tautological.

use kindred_rs::eval::bootstrap_ci;

#[test]
fn the_interval_is_the_estate_crates_arithmetic() {
    let deltas: Vec<f64> = (0..120).map(|i| ((i % 11) as f64 - 5.0) / 100.0).collect();
    assert_eq!(bootstrap_ci(&deltas), polaris_eval::paired::bootstrap_ci(&deltas));
}

#[test]
fn the_reported_interval_does_not_depend_on_the_callers_order() {
    use polaris_eval::paired::{compare, Arm, MIN_READERS};
    let a: Arm = (0..60).map(|i| (i as i64, (i % 7) as f64 * 0.01)).collect();
    let b: Arm = (0..60).map(|i| (i as i64, (i % 7) as f64 * 0.02)).collect();
    let reversed_b: Arm = b.iter().rev().map(|(k, v)| (*k, *v)).collect();
    let first = compare(&a, &b, MIN_READERS);
    let second = compare(&a, &reversed_b, MIN_READERS);
    assert_eq!(first.ci_lo, second.ci_lo, "resampling must index the data, not the caller");
    assert_eq!(first.ci_hi, second.ci_hi);
}

#[test]
fn an_empty_sample_is_zero_not_a_panic() {
    assert_eq!(bootstrap_ci(&[]), (0.0, 0.0));
}

#[test]
fn a_one_sided_sample_has_a_one_sided_interval() {
    let deltas = vec![0.02f64; 60];
    let (lo, hi) = bootstrap_ci(&deltas);
    assert!(lo > 0.0 && hi > 0.0);
    assert!((lo - 0.02).abs() < 1e-9 && (hi - 0.02).abs() < 1e-9);
}

#[test]
fn a_thin_sample_is_no_verdict_even_when_the_gap_is_perfect() {
    use polaris_eval::paired::{compare, Arm, MIN_READERS, Verdict};
    let a: Arm = (0..8).map(|i| (i as i64, 0.0)).collect();
    let b: Arm = (0..8).map(|i| (i as i64, 1.0)).collect();
    let p = compare(&a, &b, MIN_READERS);
    assert_eq!(p.verdict, Verdict::NoVerdict);
    assert!(p.why.contains("floor is 30"));
}
