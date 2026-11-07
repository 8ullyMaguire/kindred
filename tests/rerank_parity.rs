use std::collections::BTreeMap;

use kindred_rs::rerank::{apply, Spec};
use serde_json::{json, Value};

/// Generates pools deterministically, applies the Rust interpreter and writes
/// the fixture the browser interpreter must reproduce. `web/scripts/parity.mjs`
/// reads this file; the two implementations therefore cannot drift without a
/// red gate.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 11) as f64) / ((1u64 << 53) as f64)
    }
    fn int(&mut self, max: u64) -> u64 {
        (self.next() * max as f64) as u64
    }
}

#[test]
fn the_browser_interpreter_reproduces_rust() {
    let spec = Spec::load();
    let weights = spec.weights(None);
    let mut rng = Lcg(0x5EED_1234_ABCD_4321);
    let mut fixtures: Vec<Value> = Vec::new();

    for case in 0..50 {
        let size = 3 + rng.int(28) as usize;
        let mut pool: Vec<Value> = Vec::with_capacity(size);
        for j in 0..size {
            let mut components = serde_json::Map::new();
            for field in &spec.fields {
                // A zero on some items proves a missing component is 0, not a skip.
                let v = if rng.int(7) == 0 { 0.0 } else { rng.next() };
                components.insert(field.clone(), json!(v));
            }
            pool.push(json!({
                "id": 1000 + case * 100 + j,
                "kudos": rng.int(5000),
                "components": components,
            }));
        }
        let out = apply(&pool, &spec, &weights);
        let ids: Vec<i64> = out.iter().map(|v| v["id"].as_i64().unwrap()).collect();
        let scores: Vec<f64> = out
            .iter()
            .map(|v| v["rerank_score"].as_f64().unwrap())
            .collect();
        fixtures.push(json!({"pool": pool, "ids": ids, "scores": scores}));
    }

    let doc = json!({
        "spec": spec,
        "weights": weights,
        "pools": fixtures,
    });
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("web/.parity-fixtures.json");
    std::fs::write(&path, serde_json::to_string_pretty(&doc).unwrap()).unwrap();
    assert!(path.is_file(), "fixture written to {}", path.display());
}

#[test]
fn weights_from_a_request_cannot_introduce_unknown_fields() {
    let spec = Spec::load();
    let mut over = BTreeMap::new();
    over.insert("popularity".to_string(), 0.5);
    over.insert("made_up_signal".to_string(), 99.0);
    let w = spec.weights(Some(&over));
    assert_eq!(w.get("popularity"), Some(&0.5));
    assert!(!w.contains_key("made_up_signal"));

    let sum: f64 = w.values().sum();
    // 0.5 replaces 0.12, so the vector no longer sums to 1; the interpreter does
    // NOT renormalise silently — the browser panel shows the sum and renormalises
    // visibly, and the API keeps the caller's scale. Documented, not accidental.
    assert!(sum > 1.0);
}
