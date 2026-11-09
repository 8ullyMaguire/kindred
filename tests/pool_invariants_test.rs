//! Pool invariants under random weight profiles.
//!
//! The recommender's contract is small enough to state as properties, and the
//! properties are what a weight vector is allowed to change: an algorithm may
//! reorder the list, it may not invent works, drop the seed in, duplicate one, or
//! exceed the requested count. Before W3 the only regressions these could catch were
//! caught by reading the ranking, which works exactly once.

mod common;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use kindred_rs::config::Config;
use kindred_rs::engine::{Engine, RecReq};
use kindred_rs::{Corpus, Index};

fn setup(name: &str) -> Engine {
    let path = common::build(name);
    let cfg = Config {
        corpus: path,
        listen: "127.0.0.1:0".into(),
        web_dir: PathBuf::from("web/dist"),
        mode: "full".into(),
        rate_hour: 100,
        rate_day: 1000,
        public_base: "https://kindred.example".to_string(),
        algo_kill: Vec::new(),
        rate_page_hour: 1200,
        rate_page_day: 20000,
        max_results: 20,
        pool_cap: 100,
        evidence_limit: 400,
        tune: "full".into(),
        secret: "test-secret".into(),
        debug: true,
        preflight: true,
        pool_connections: 2,
        cache_file: PathBuf::from(format!("target/fixtures/{name}-cache.json")),
        work_deadline_secs: 25,
        lists: std::path::PathBuf::from("lists.json"),
        fandom_edges: std::path::PathBuf::from("/nonexistent/fandom-edges.json"),
        profile: std::path::PathBuf::from("/nonexistent/owner-profile.json"),
        gravity: 0.12,
        soft_floors: String::new(),
        parsed_floors: Vec::new(),
        embeddings: std::path::PathBuf::from("/nonexistent/embeddings.bin"),
        embed_weight: 0.0,
        tag_graph: std::path::PathBuf::from("/nonexistent/tag-graph.bin"),
        search_db: std::path::PathBuf::from("/tmp/kindred-test-search.db"),
        state_db: None,
        catalog: None,
    };
    let corpus = Arc::new(Corpus::open(&cfg.corpus, 2).unwrap());
    let index = Arc::new(Index::load(&corpus, &cfg).unwrap());
    Engine::new(corpus, index)
}

/// A tiny deterministic LCG: a property test that uses a random source it cannot
/// reproduce is a flaky test with a story.
struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn weight(&mut self) -> f64 {
        (self.next_u64() % 1000) as f64 / 1000.0
    }
}

fn seeds(engine: &Engine) -> Vec<i64> {
    engine.index.top_works(40).iter().map(|w| w.id).collect()
}

#[test]
fn random_weight_profiles_never_break_the_pool_contract() {
    let engine = setup("pool-invariants");
    let ids = seeds(&engine);
    assert!(ids.len() >= 5, "fixture has too few works");
    let mut rng = Rng(0xC0FFEE);

    for seed in ids.iter().take(5) {
        for _ in 0..8 {
            let mut req = RecReq::new(10, 60, "full".into());
            let mut overrides = std::collections::BTreeMap::new();
            for signal in kindred_rs::tune::SIGNALS {
                overrides.insert((*signal).to_string(), rng.weight());
            }
            req = req.with_overrides(overrides);

            let a = engine.recommend(*seed, &req).expect("recommend");
            let b = engine.recommend(*seed, &req).expect("recommend, again");

            // Determinism: the same request twice is byte-identical, including the
            // order. A tie broken by map iteration would fail here.
            let ids_a: Vec<i64> = a.items.iter().map(|i| i.card.id).collect();
            let ids_b: Vec<i64> = b.items.iter().map(|i| i.card.id).collect();
            assert_eq!(ids_a, ids_b, "seed {seed}: two identical requests disagreed");

            // Size and uniqueness.
            assert!(ids_a.len() <= 10, "seed {seed}: {} items for n=10", ids_a.len());
            let unique: HashSet<i64> = ids_a.iter().copied().collect();
            assert_eq!(unique.len(), ids_a.len(), "seed {seed}: duplicate work returned");

            // The seed is never recommended to itself.
            assert!(!ids_a.contains(seed), "seed {seed} recommended itself");

            // Every returned work exists in the index: a card with no work behind
            // it is a 500 waiting for a reader.
            for id in &ids_a {
                assert!(engine.index.work(*id).is_some(), "seed {seed}: phantom work {id}");
            }

            // The first item is the best-scoring one: MMR starts from an empty
            // picked-set, so the first pick carries no diversity penalty. After
            // that the list is deliberately NOT score-ordered — MMR buys coverage
            // with relevance — so asserting monotonicity here would forbid the
            // feature. This test caught exactly that on its first run
            // ("scores out of order [0.5149, 0.5972]") and the invariant, not the
            // ranking, was wrong.
            let scores: Vec<f64> = a.items.iter().map(|i| i.score).collect();
            if let Some(first) = scores.first() {
                let max = scores.iter().cloned().fold(f64::MIN, f64::max);
                assert!(
                    (*first - max).abs() < 1e-9,
                    "seed {seed}: the first item is not the best score ({first} vs {max})"
                );
            }
        }
    }
}
