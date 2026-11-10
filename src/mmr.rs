//! Maximal marginal relevance — the arithmetic now lives in `polaris-candidates`.
//!
//! This file is the adapter, kept so the engine's call sites and their tests did not have to
//! change shape during the extraction. The two properties that matter are documented where the
//! code is: normalisation by the list's top score before the lambda blend (otherwise a weight's
//! SCALE becomes a ranking decision), and a deterministic tie-break by position.

pub use polaris_candidates::select as apply;

/// Jaccard overlap of two sorted, deduplicated id lists.
///
/// Local on purpose: kindred's tags are `u32` and the crate's are `i64`, and converting 1,200
/// candidates' tag sets per comparison to reuse a twelve-line function would cost more than it
/// saves. The crate carries the same function for callers whose ids are `i64`.
pub fn jaccard(a: &[u32], b: &[u32]) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let (mut i, mut j, mut inter) = (0usize, 0usize, 0usize);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                inter += 1;
                i += 1;
                j += 1;
            }
        }
    }
    let union = a.len() + b.len() - inter;
    if union == 0 {
        0.0
    } else {
        inter as f64 / union as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jaccard_is_symmetric_and_bounded() {
        let a = vec![1, 2, 3];
        let b = vec![2, 3, 4];
        let j = jaccard(&a, &b);
        assert!((j - 0.5).abs() < 1e-9);
        assert_eq!(j, jaccard(&b, &a));
        assert_eq!(jaccard(&a, &a), 1.0);
        assert_eq!(jaccard(&a, &[]), 0.0);
    }

    #[test]
    fn mmr_keeps_members_and_is_deterministic() {
        let items = vec![
            (1u32, 1.0, vec![1u32, 2]),
            (2, 0.9, vec![1, 2]),
            (3, 0.5, vec![9, 10]),
        ];
        let run = || apply(items.clone(), 3, 0.75, |a: &Vec<u32>, b: &Vec<u32>| jaccard(a, b));
        let out = run();
        assert_eq!(out, run());
        assert_eq!(out.len(), 3);
        assert_eq!(out[0], 1, "the top-scoring item is always first");
        assert_eq!(out[1], 2);
        let diverse = apply(items, 3, 0.5, |a: &Vec<u32>, b: &Vec<u32>| jaccard(a, b));
        assert_eq!(diverse[1], 3);
    }
}
