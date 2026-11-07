//! The repel rule, tested where it can fail quietly.
//!
//! These are the cases the live page cannot be relied on to exercise: the mirror
//! has few fandom-type assignments (13,732 rows against 3.9M freeform), so a
//! fandom seed often has no same-kind neighbour to show. The rule still has to be
//! right, because getting it wrong is what made the page call a Batman tag "the
//! opposite of" a BTS tag.

use kindred_rs::pages_extra::verdict_of;

#[test]
fn meeting_below_chance_is_opposition() {
    assert_eq!(verdict_of(12, 40.0, false, "freeforms", "freeforms"), "opposed");
}

#[test]
fn generic_tags_that_never_meet_are_opposed() {
    // Both are used across the corpus; expecting 50 shared works and seeing none
    // is avoidance, not geography.
    assert_eq!(verdict_of(0, 50.2, false, "freeforms", "freeforms"), "opposed");
}

#[test]
fn two_fandoms_that_never_meet_are_different_shelves() {
    // The bug this fixes: BTS vs Batman is a crossover nobody wrote.
    assert_eq!(verdict_of(0, 211.5, false, "fandoms", "fandoms"), "different shelf");
}

#[test]
fn a_fandom_against_a_freeform_is_a_different_shelf() {
    assert_eq!(verdict_of(0, 30.0, false, "freeforms", "fandoms"), "different shelf");
    assert_eq!(verdict_of(0, 30.0, false, "fandoms", "freeforms"), "different shelf");
}

#[test]
fn shared_neighbours_make_a_zero_evidence_of_repulsion() {
    // No shared works, but the same tags keep them company: readers overlap.
    assert_eq!(verdict_of(0, 40.0, true, "characters", "characters"), "opposed");
}

#[test]
fn a_weak_expectation_is_not_evidence() {
    // Below five expected shared works, a zero is noise and must not be sold as
    // opposition.
    assert_eq!(verdict_of(0, 4.9, false, "freeforms", "freeforms"), "different shelf");
}
