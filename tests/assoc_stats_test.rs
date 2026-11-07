//! The statistics behind the neighbours page, tested on cases with known answers.
//!
//! These matter because a wrong formula here is invisible: the page still renders
//! numbers, they still look like statistics, and nobody notices that NPMI left its
//! range or that G² is measuring something else.

use kindred_rs::assoc_stats::{stats, stats_with, MIN_EXPECTED};

const N: f64 = 116_433.0;

/// Independent tags: co-occurrence exactly as often as chance would produce.
#[test]
fn independence_gives_lift_one_and_npmi_zero() {
    let a = 12_000.0;
    let b = 5_000.0;
    let co = (a * b / N).round() as u32; // 515
    let s = stats(co, a, b, N);
    assert!((s.lift - 1.0).abs() < 0.01, "lift {} should be ~1", s.lift);
    assert!(s.npmi.abs() < 0.02, "npmi {} should be ~0", s.npmi);
    assert!(s.g2 < 1.0, "g2 {} should be ~0 under independence", s.g2);
}

/// A strong association: lift above 1 and NPMI inside (0, 1].
#[test]
fn strong_association_is_positive_and_bounded() {
    let s = stats(592, 12_000.0, 1_010.0, N);
    assert!(s.lift > 5.0, "lift {}", s.lift);
    assert!(s.npmi > 0.0 && s.npmi <= 1.0, "npmi {}", s.npmi);
    assert!(s.g2 > 10.0, "g2 {}", s.g2);
}

/// NPMI never leaves [-1, 1], however lopsided the pair.
#[test]
fn npmi_stays_in_range() {
    for &(co, a, b) in &[
        (0u32, 100.0, 100.0),
        (1, 100_000.0, 50.0),
        (100, 100.0, 100.0),
        (500, 12_000.0, 1_010.0),
        (90_000, 100_000.0, 100_000.0),
    ] {
        let s = stats(co, a, b, N);
        assert!(
            (-1.0..=1.0).contains(&s.npmi),
            "npmi {} out of range for co={co}",
            s.npmi
        );
    }
}

/// Zero observed with a large expectation: the limit of NPMI is -1, and the
/// shrunk lift must not pretend there is a ratio to report.
#[test]
fn zero_occurrence_is_maximally_negative_and_shrinks_to_one() {
    let s = stats(0, 12_000.0, 1_010.0, N);
    assert_eq!(s.npmi, -1.0);
    assert_eq!(s.lift, 0.0);
    assert!((s.shrunk - 1.0).abs() < 1e-9, "shrunk {}", s.shrunk);
}

/// Shrinkage pulls small counts toward "no effect" and leaves large ones alone.
#[test]
fn shrinkage_respects_evidence() {
    let small = stats_with(5, 100.0, 100.0, N, 5.0);
    let large = stats_with(500, 12_000.0, 1_010.0, N, 5.0);
    assert!(
        (small.shrunk - 1.0).abs() < (small.lift - 1.0).abs(),
        "small sample must move toward 1: lift {} shrunk {}",
        small.lift,
        small.shrunk
    );
    assert!(
        (large.shrunk - large.lift).abs() < large.lift * 0.02,
        "large sample must be left alone: lift {} shrunk {}",
        large.lift,
        large.shrunk
    );
}

/// The under-powered flag is what stops the page printing a confident ratio for a
/// pair with two expected shared works.
#[test]
fn underpowered_below_the_threshold() {
    let weak = stats(3, 200.0, 200.0, 200_000.0); // expected 0.2
    let strong = stats(592, 12_000.0, 1_010.0, N); // expected 104
    assert!(weak.underpowered, "expected {} should be underpowered", weak.expected);
    assert!(!strong.underpowered);
    assert!(MIN_EXPECTED >= 5.0);
}
