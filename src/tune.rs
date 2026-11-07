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
    fn a_scale_change_is_refused() {
        let mut t = Tune::full();
        for v in t.weights.values_mut() {
            *v *= 2.0;
        }
        assert!(t.validate().is_err());
    }
}
