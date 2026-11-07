use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The re-rank is a SPEC, not an algorithm with two implementations.
///
/// Rust and the browser both interpret this document: weighted sum over the
/// named fields, each capped, ties broken by the declared keys. A change to the
/// weighting is a data change, and `tests/rerank_parity.rs` plus
/// `web/scripts/parity.mjs` check both interpreters against the same fixtures.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Spec {
    pub version: u32,
    pub fields: Vec<String>,
    #[serde(default)]
    pub caps: BTreeMap<String, f64>,
    pub defaults: BTreeMap<String, f64>,
    #[serde(default)]
    pub tie_break: Vec<String>,
    /// Named algorithms: each is just a weight vector over `fields` (spec v2).
    /// `tune::ALGORITHMS` is the server's copy; a test asserts the two agree, so a
    /// number edited in one place and not the other fails a build rather than
    /// quietly changing what a shared link means.
    #[serde(default)]
    pub algorithms: BTreeMap<String, BTreeMap<String, f64>>,
}

pub const SPEC_JSON: &str = include_str!("../rerank.spec.json");

impl Spec {
    pub fn load() -> Self {
        serde_json::from_str(SPEC_JSON).expect("rerank.spec.json is valid JSON with the spec shape")
    }

    /// Weights for a request: the request's overrides win, then the spec's
    /// defaults. Unknown fields are ignored rather than silently weighted.
    pub fn weights(&self, overrides: Option<&BTreeMap<String, f64>>) -> BTreeMap<String, f64> {
        let mut w = self.defaults.clone();
        if let Some(o) = overrides {
            for (k, v) in o {
                if self.fields.contains(k) {
                    w.insert(k.clone(), *v);
                }
            }
        }
        w
    }

    pub fn score(&self, item: &Value, weights: &BTreeMap<String, f64>) -> f64 {
        let Some(components) = item.get("components").and_then(Value::as_object) else {
            return 0.0;
        };
        let mut total = 0.0;
        for field in &self.fields {
            let Some(weight) = weights.get(field).copied() else {
                continue;
            };
            if weight == 0.0 {
                continue;
            }
            let raw = components.get(field).and_then(Value::as_f64).unwrap_or(0.0);
            let cap = self.caps.get(field).copied().unwrap_or(1.0);
            total += weight * raw.min(cap);
        }
        total
    }
}

/// Apply the spec to a pool. Returns NEW values with `rerank_score` and
/// `rerank_rank` added; the input is not mutated, so a client can re-tune the
/// same pool repeatedly without drift.
pub fn apply(pool: &[Value], spec: &Spec, weights: &BTreeMap<String, f64>) -> Vec<Value> {
    let mut scored: Vec<(f64, u32, i64, usize, Value)> = pool
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let score = spec.score(item, weights);
            let kudos = item.get("kudos").and_then(Value::as_u64).unwrap_or(0) as u32;
            let id = item.get("id").and_then(Value::as_i64).unwrap_or(0);
            (score, kudos, id, i, item.clone())
        })
        .collect();

    scored.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(b.1.cmp(&a.1))
            .then(a.2.cmp(&b.2))
            .then(a.3.cmp(&b.3))
    });

    scored
        .into_iter()
        .enumerate()
        .map(|(rank, (score, _, _, _, mut item))| {
            if let Some(obj) = item.as_object_mut() {
                obj.insert("rerank_score".into(), serde_json::json!(score));
                obj.insert("rerank_rank".into(), serde_json::json!(rank + 1));
            }
            item
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pool() -> Vec<Value> {
        vec![
            json!({"id": 3, "kudos": 10, "components": {"tag_overlap": 0.2, "popularity": 0.9}}),
            json!({"id": 1, "kudos": 10, "components": {"tag_overlap": 0.9, "popularity": 0.1}}),
            json!({"id": 2, "kudos": 99, "components": {"tag_overlap": 0.5, "popularity": 0.5}}),
        ]
    }

    #[test]
    fn deterministic_and_order_independent() {
        let spec = Spec::load();
        let w = spec.weights(None);
        let a = apply(&pool(), &spec, &w);
        let b = apply(&pool(), &spec, &w);
        assert_eq!(a, b);
        // membership preserved
        let mut ids: Vec<i64> = a.iter().filter_map(|v| v["id"].as_i64()).collect();
        ids.sort();
        assert_eq!(ids, vec![1, 2, 3]);
        let ranks: Vec<u64> = a.iter().map(|v| v["rerank_rank"].as_u64().unwrap()).collect();
        assert_eq!(ranks, vec![1, 2, 3]);
    }

    #[test]
    fn a_weight_of_zero_removes_the_field() {
        let spec = Spec::load();
        let mut w = spec.weights(None);
        w.insert("popularity".into(), 0.0);
        let out = apply(&pool(), &spec, &w);
        // id 1 wins on tag_overlap alone once popularity is off
        assert_eq!(out[0]["id"], 1);
    }

    #[test]
    fn caps_bound_a_single_field() {
        let spec = Spec::load();
        let mut w = BTreeMap::new();
        w.insert("popularity".into(), 1.0);
        let out = apply(&pool(), &spec, &w);
        let top = out[0]["rerank_score"].as_f64().unwrap();
        assert!(top <= 0.35 + 1e-9, "popularity capped at 0.35, got {top}");
    }

    #[test]
    fn ties_break_on_kudos_then_id() {
        let spec = Spec::load();
        let mut w = BTreeMap::new();
        w.insert("tag_overlap".into(), 1.0);
        let tie = vec![
            json!({"id": 9, "kudos": 5, "components": {"tag_overlap": 0.4}}),
            json!({"id": 4, "kudos": 50, "components": {"tag_overlap": 0.4}}),
            json!({"id": 1, "kudos": 5, "components": {"tag_overlap": 0.4}}),
        ];
        let out = apply(&tie, &spec, &w);
        let ids: Vec<i64> = out.iter().map(|v| v["id"].as_i64().unwrap()).collect();
        assert_eq!(ids, vec![4, 1, 9]);
    }
}
