use std::collections::{HashMap, HashSet};

use crate::model::TagId;

/// Every signal returns a value in roughly [0,1] or `None`.
///
/// `None` means the signal could not be computed and the caller names it in
/// `meta.degraded`; returning 0.0 would read as "this candidate is bad at this
/// dimension", which is a different statement.
pub fn tag_overlap(seed: &[TagId], cand: &[TagId], idf: impl Fn(TagId) -> f64) -> Option<f64> {
    if seed.is_empty() || cand.is_empty() {
        return None;
    }
    let s: HashSet<TagId> = seed.iter().copied().collect();
    let mut shared = 0.0;
    let mut union = 0.0;
    for t in &s {
        let w = idf(*t);
        union += w;
        if cand.contains(t) {
            shared += w;
        }
    }
    for t in cand {
        if !s.contains(t) {
            union += idf(*t);
        }
    }
    if union <= 0.0 {
        return None;
    }
    Some((shared / union).clamp(0.0, 1.0))
}

/// Association votes from the seed's tags, saturated so one enormous
/// co-occurrence count cannot dominate a weighted ensemble.
pub fn neighbourhood(cand: &[TagId], votes: &HashMap<TagId, u32>) -> Option<f64> {
    if votes.is_empty() {
        return None;
    }
    let raw: u32 = cand.iter().filter_map(|t| votes.get(t)).sum();
    if raw == 0 {
        return None;
    }
    let raw = raw as f64;
    Some(raw / (raw + 100.0))
}

pub fn collab(shared: u32, max_shared: u32) -> Option<f64> {
    if max_shared == 0 || shared == 0 {
        return None;
    }
    Some(((1.0 + shared as f64).ln() / (1.0 + max_shared as f64).ln()).clamp(0.0, 1.0))
}

pub fn popularity(kudos: u32, max_kudos: u32) -> Option<f64> {
    if max_kudos == 0 {
        return None;
    }
    Some(((1.0 + kudos as f64).log10() / (1.0 + max_kudos as f64).log10()).clamp(0.0, 1.0))
}

pub fn quality(kudos: u32, words: u32, max_ratio: f64) -> Option<f64> {
    if words == 0 || max_ratio <= 0.0 {
        return None;
    }
    let ratio = kudos as f64 / (words as f64 / 1000.0);
    Some(((1.0 + ratio).ln() / (1.0 + max_ratio).ln()).clamp(0.0, 1.0))
}

pub fn recency(days_ago: i64) -> Option<f64> {
    if days_ago < 0 {
        return None;
    }
    Some((-((days_ago as f64) / 730.0)).exp())
}

pub fn length_fit(words: u32, seed_words: u32) -> Option<f64> {
    if words == 0 || seed_words == 0 {
        return None;
    }
    let ratio = ((words as f64 + 1.0) / (seed_words as f64 + 1.0)).ln().abs();
    let cap = 50.0f64.ln();
    Some((1.0 - (ratio / cap).min(1.0)).clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn idf(t: TagId) -> f64 {
        match t {
            1 => 5.0,
            2 => 0.1,
            _ => 1.0,
        }
    }

    #[test]
    fn overlap_weights_the_rare_tag() {
        let seed = vec![1, 2];
        // shares the rare tag only
        let a = tag_overlap(&seed, &[1], idf).unwrap();
        // shares the common tag only
        let b = tag_overlap(&seed, &[2], idf).unwrap();
        assert!(a > b, "rare shared tag must count more: {a} vs {b}");
        assert!((0.0..=1.0).contains(&a));
    }

    #[test]
    fn neighbourhood_saturates() {
        let mut votes = HashMap::new();
        votes.insert(7u32, 10_000u32);
        let s = neighbourhood(&[7], &votes).unwrap();
        assert!(s > 0.0 && s < 1.0);
        let small = neighbourhood(&[8], &votes);
        assert!(small.is_none(), "a tag with no votes is not a zero");
    }

    #[test]
    fn length_fit_peaks_at_the_seed_length() {
        assert!((length_fit(10_000, 10_000).unwrap() - 1.0).abs() < 1e-9);
        assert!(length_fit(100, 100_000).unwrap() < 0.5);
        assert!(length_fit(0, 1000).is_none());
    }

    #[test]
    fn popularity_is_monotone_and_bounded() {
        let a = popularity(10, 1000).unwrap();
        let b = popularity(900, 1000).unwrap();
        assert!(b > a && b <= 1.0 && a > 0.0);
    }
}
