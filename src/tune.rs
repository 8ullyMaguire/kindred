use std::collections::BTreeMap;

/// The weights a recommendation run uses.
///
/// These live in ONE place, are normalised, and are echoed in every response so
/// a reader can see what produced an ordering. A weight that is silently zero
/// (the failure the Go tree paid for twice) shows up as an absent evidence row.
#[derive(Debug, Clone)]
pub struct Tune {
    pub name: String,
    pub weights: BTreeMap<String, f64>,
    pub mmr_lambda: f64,
}

/// Collect `w.<signal>=<value>` pairs from a query string or a JSON object.
/// Values are parsed here, not by the caller, so a malformed override is a 400 and
/// not a silently ignored knob.
pub fn parse_overrides<'a, I>(pairs: I) -> BTreeMap<String, f64>
where
    I: Iterator<Item = (&'a str, &'a str)>,
{
    pairs
        .filter_map(|(k, v)| {
            let signal = k.strip_prefix("w.")?;
            v.trim().parse::<f64>().ok().map(|x| (signal.to_string(), x))
        })
        .collect()
}

pub const SIGNALS: &[&str] = &[
    "tag_overlap",
    "neighbourhood",
    "collab",
    "popularity",
    "quality",
    "recency",
    "length_fit",
];

fn map(pairs: &[(&str, f64)]) -> BTreeMap<String, f64> {
    pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect()
}


/// Named algorithms. Each is nothing but a weight vector over the same signals —
/// no new code path, no new signal, no tuning knob that only one of them has. The
/// name is the objective, so a reader can pick one without reading the numbers:
///
/// * `together` — the default blend: shares your tags and your readers.
/// * `overlap` — "more of exactly this": tag overlap dominates.
/// * `apart` — "same readers, different shelf": collaboration over tags.
/// * `shelf` — popular and well-liked across the whole mirror.
/// * `fresh` — recently updated first.
/// * `deep-cut` — quality over popularity, so kudos cannot carry a weak work.
/// * `canon` — the biggest, most-kudosed works.
/// * `serendipity` — neighbourhood and recency, tag overlap deliberately small.
///
/// Every vector sums to 1.0 (`validate` refuses anything else), and the browser
/// re-ranks with the same numbers from `rerank.spec.json`, so an algorithm is a
/// declarative object both sides interpret identically.
pub const ALGORITHMS: &[(&str, &[(&str, f64)], f64)] = &[
    (
        "together",
        &[
            ("tag_overlap", 0.26),
            ("neighbourhood", 0.20),
            ("collab", 0.16),
            ("popularity", 0.12),
            ("quality", 0.09),
            ("recency", 0.09),
            ("length_fit", 0.08),
        ],
        0.75,
    ),
    (
        "overlap",
        &[
            ("tag_overlap", 0.50),
            ("neighbourhood", 0.25),
            ("quality", 0.10),
            ("collab", 0.08),
            ("popularity", 0.04),
            ("recency", 0.02),
            ("length_fit", 0.01),
        ],
        0.80,
    ),
    (
        "apart",
        &[
            ("collab", 0.35),
            ("neighbourhood", 0.30),
            ("quality", 0.15),
            ("length_fit", 0.10),
            ("recency", 0.05),
            ("popularity", 0.05),
            ("tag_overlap", 0.00),
        ],
        0.70,
    ),
    (
        "shelf",
        &[
            ("popularity", 0.35),
            ("quality", 0.22),
            ("tag_overlap", 0.15),
            ("neighbourhood", 0.10),
            ("collab", 0.10),
            ("recency", 0.05),
            ("length_fit", 0.03),
        ],
        0.75,
    ),
    (
        "fresh",
        &[
            ("recency", 0.45),
            ("tag_overlap", 0.20),
            ("quality", 0.15),
            ("length_fit", 0.10),
            ("collab", 0.05),
            ("popularity", 0.03),
            ("neighbourhood", 0.02),
        ],
        0.65,
    ),
    (
        "deep-cut",
        &[
            ("quality", 0.30),
            ("tag_overlap", 0.25),
            ("collab", 0.18),
            ("neighbourhood", 0.10),
            ("length_fit", 0.10),
            ("recency", 0.05),
            ("popularity", 0.02),
        ],
        0.85,
    ),
    (
        "canon",
        &[
            ("popularity", 0.35),
            ("quality", 0.30),
            ("collab", 0.15),
            ("tag_overlap", 0.10),
            ("recency", 0.05),
            ("length_fit", 0.03),
            ("neighbourhood", 0.02),
        ],
        0.90,
    ),
    (
        "serendipity",
        &[
            ("neighbourhood", 0.40),
            ("collab", 0.20),
            ("recency", 0.15),
            ("quality", 0.10),
            ("tag_overlap", 0.08),
            ("popularity", 0.04),
            ("length_fit", 0.03),
        ],
        0.55,
    ),
];

impl Tune {
    pub fn by_name(name: &str) -> Self {
        match name {
            "lite" => Self {
                name: "lite".into(),
                // No collab, no embeddings, no length: the Pi profile.
                weights: map(&[
                    ("tag_overlap", 0.50),
                    ("neighbourhood", 0.30),
                    ("popularity", 0.20),
                ]),
                mmr_lambda: 0.80,
            },
            "quality" => Self {
                name: "quality".into(),
                weights: map(&[
                    ("tag_overlap", 0.28),
                    ("neighbourhood", 0.16),
                    ("collab", 0.10),
                    ("popularity", 0.04),
                    ("quality", 0.24),
                    ("recency", 0.10),
                    ("length_fit", 0.08),
                ]),
                mmr_lambda: 0.80,
            },
            _ => Self::full(),
        }
    }

    /// Resolve `?algo=` to a tune. `None` means "no such algorithm", which the
    /// caller turns into a 400 listing the names it does know — silently falling
    /// back to the default would make a typo look like a design decision.
    pub fn by_algo(name: &str) -> Option<Self> {
        let key = name.trim().to_ascii_lowercase().replace('_', "-");
        ALGORITHMS.iter().find(|(n, _, _)| *n == key).map(|(n, pairs, lambda)| Self {
            name: (*n).to_string(),
            weights: map(pairs),
            mmr_lambda: *lambda,
        })
    }

    pub fn algorithm_names() -> Vec<&'static str> {
        ALGORITHMS.iter().map(|(n, _, _)| *n).collect()
    }

    /// Apply `w.signal=value` overrides and re-normalise.
    ///
    /// Normalising after the override is deliberate: the weights ARE the scale, so
    /// `w.popularity=0.5` on top of a vector already summing to 1.0 would otherwise
    /// change the total score, not just the mix — and two runs could no longer be
    /// compared. Refuses an unknown signal and a negative or non-finite value.
    pub fn with_overrides(&self, overrides: &BTreeMap<String, f64>) -> Result<Self, String> {
        if overrides.is_empty() {
            return Ok(self.clone());
        }
        let mut out = self.clone();
        out.name = format!("{}*", self.name);
        for (signal, value) in overrides {
            if !SIGNALS.contains(&signal.as_str()) {
                return Err(format!(
                    "unknown signal {signal}; known: {}",
                    SIGNALS.join(", ")
                ));
            }
            if !value.is_finite() || *value < 0.0 {
                return Err(format!("weight for {signal} must be a finite number ≥ 0"));
            }
            out.weights.insert(signal.clone(), *value);
        }
        let sum: f64 = out.weights.values().sum();
        if sum <= 0.0 {
            return Err("weights sum to zero after overrides".to_string());
        }
        for v in out.weights.values_mut() {
            *v /= sum;
        }
        Ok(out)
    }

    pub fn full() -> Self {
        Self {
            name: "full".into(),
            weights: map(&[
                ("tag_overlap", 0.26),
                ("neighbourhood", 0.20),
                ("collab", 0.16),
                ("popularity", 0.12),
                ("quality", 0.09),
                ("recency", 0.09),
                ("length_fit", 0.08),
            ]),
            mmr_lambda: 0.75,
        }
    }

    pub fn sum(&self) -> f64 {
        self.weights.values().sum()
    }

    pub fn weight(&self, signal: &str) -> f64 {
        self.weights.get(signal).copied().unwrap_or(0.0)
    }

    /// Refuse a vector that is not normalised: a tune IS the scale, so 0.26 and
    /// 2.6 would rank identically while looking like different experiments.
    pub fn validate(&self) -> Result<(), String> {
        let sum = self.sum();
        if (sum - 1.0).abs() > 1e-6 {
            return Err(format!("tune {} weights sum to {sum}, expected 1.0", self.name));
        }
        if self.mmr_lambda < 0.0 || self.mmr_lambda > 1.0 {
            return Err(format!("mmr_lambda {} outside [0,1]", self.mmr_lambda));
        }
        for (signal, w) in &self.weights {
            if !SIGNALS.contains(&signal.as_str()) {
                return Err(format!("unknown signal {signal}"));
            }
            if *w < 0.0 {
                return Err(format!("negative weight for {signal}"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tune_is_normalised() {
        for name in ["full", "lite", "quality"] {
            let t = Tune::by_name(name);
            t.validate().unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }

    #[test]
    fn every_algorithm_is_normalised_and_capped() {
        let names = Tune::algorithm_names();
        assert_eq!(names.len(), 8, "expected eight named algorithms");
        for name in names {
            let t = Tune::by_algo(name).unwrap_or_else(|| panic!("{name} missing"));
            t.validate().unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(t.name, name);
        }
    }

    #[test]
    fn algorithms_are_actually_different() {
        // Two names that produced the same vector would be a lie in the UI.
        let a = Tune::by_algo("overlap").unwrap();
        let b = Tune::by_algo("apart").unwrap();
        assert!((a.weight("tag_overlap") - b.weight("tag_overlap")).abs() > 0.3);
        assert!((a.weight("collab") - b.weight("collab")).abs() > 0.2);
    }

    #[test]
    fn unknown_algorithm_is_none_not_a_fallback() {
        assert!(Tune::by_algo("no-such-thing").is_none());
        assert!(Tune::by_algo("Deep_Cut").is_some(), "names tolerate case and _");
    }

    #[test]
    fn overrides_renormalise_and_refuse_nonsense() {
        let t = Tune::by_algo("together").unwrap();
        let mut o = BTreeMap::new();
        o.insert("popularity".to_string(), 0.5);
        let got = t.with_overrides(&o).unwrap();
        assert!((got.sum() - 1.0).abs() < 1e-9, "sum {}", got.sum());
        assert!(got.weight("popularity") > t.weight("popularity"));

        let mut bad = BTreeMap::new();
        bad.insert("nonsense".to_string(), 0.1);
        assert!(t.with_overrides(&bad).is_err());

        let mut neg = BTreeMap::new();
        neg.insert("quality".to_string(), -1.0);
        assert!(t.with_overrides(&neg).is_err());
    }

    #[test]
    fn a_scale_change_is_refused() {
        let mut t = Tune::full();
        for v in t.weights.values_mut() {
            *v *= 2.0;
        }
        assert!(t.validate().is_err());
    }
}

/// Per-algorithm latency ceilings, in milliseconds (ROADMAP B12).
///
/// These are MEASURED, not chosen: six warm page requests per profile on this host on
/// 2026-11-08 gave p50s of `overlap 51`, `deep-cut 91`, `apart 92`, `together 102`,
/// `canon 106`, `shelf 126`, `fresh 126`, `serendipity 133`. The ceiling is roughly 3x the
/// measured p50, which is the headroom this host needs when another build is running; it is
/// a KILL SWITCH threshold, not a performance target, so being generous costs nothing until
/// something is genuinely wrong (a cold pool is 30-40 s and will trip any of these).
pub const ALGO_BUDGET_MS: &[(&str, u64)] = &[
    ("overlap", 200),
    ("deep-cut", 350),
    ("apart", 350),
    ("together", 400),
    ("canon", 450),
    ("shelf", 550),
    ("fresh", 550),
    ("serendipity", 600),
];

/// The ceiling for a profile, or `None` if this build does not know the name.
pub fn budget_ms(algo: &str) -> Option<u64> {
    ALGO_BUDGET_MS
        .iter()
        .find(|(name, _)| *name == algo)
        .map(|(_, ms)| *ms)
}

/// Every profile this build knows, in declaration order.
pub fn algo_names() -> Vec<&'static str> {
    ALGORITHMS.iter().map(|(name, _, _)| *name).collect()
}
