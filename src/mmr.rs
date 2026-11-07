/// Maximal marginal relevance.
///
/// Scores are normalised by the list's top score BEFORE the lambda blend. The Go
/// tree measured this: without normalisation, a tune with different absolute
/// scale ranked differently even when the ratios were identical, which made
/// every pre-2026-10-24 ablation suspect. The same bug is not being re-imported.
pub fn apply<T: Clone, S, V>(items: Vec<(T, f64, V)>, k: usize, lambda: f64, similarity: S) -> Vec<T>
where
    S: Fn(&V, &V) -> f64,
{
    if items.is_empty() || k == 0 {
        return Vec::new();
    }
    let top = items.iter().map(|(_, s, _)| *s).fold(f64::MIN, f64::max);
    let normalise = |s: f64| if top > 0.0 { s / top } else { 0.0 };

    let mut remaining: Vec<usize> = (0..items.len()).collect();
    let mut chosen: Vec<usize> = Vec::with_capacity(k.min(items.len()));

    while chosen.len() < k && !remaining.is_empty() {
        let mut best: Option<(usize, f64)> = None;
        for (pos, &idx) in remaining.iter().enumerate() {
            let (_, score, ref vec) = items[idx];
            let relevance = normalise(score);
            let max_sim = chosen
                .iter()
                .map(|&c| similarity(vec, &items[c].2))
                .fold(0.0f64, f64::max);
            let value = lambda * relevance - (1.0 - lambda) * max_sim;
            if best.map(|(_, b)| value > b).unwrap_or(true) {
                best = Some((pos, value));
            }
        }
        let Some((pos, _)) = best else { break };
        let idx = remaining.remove(pos);
        chosen.push(idx);
    }

    chosen.into_iter().map(|i| items[i].0.clone()).collect()
}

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
        let run = || {
            apply(items.clone(), 3, 0.75, |a: &Vec<u32>, b: &Vec<u32>| jaccard(a, b))
        };
        let out = run();
        assert_eq!(out, run());
        assert_eq!(out.len(), 3);
        assert_eq!(out[0], 1, "the top-scoring item is always first");
        // At lambda 0.75 a near-duplicate still outranks a diverse, weaker item...
        assert_eq!(out[1], 2);
        // ...but at 0.5 the diversity penalty pushes it behind.
        let diverse = apply(items.clone(), 3, 0.5, |a: &Vec<u32>, b: &Vec<u32>| jaccard(a, b));
        assert_eq!(diverse[1], 3);
    }
}
