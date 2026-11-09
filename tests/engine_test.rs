mod common;

use std::path::PathBuf;
use std::sync::Arc;

use kindred_rs::config::Config;
use kindred_rs::engine::{Engine, RecReq};
use kindred_rs::{Corpus, Index};

fn setup(name: &str) -> (Engine, Config) {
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
    (Engine::new(corpus, index), cfg)
}

#[test]
fn the_seed_is_never_recommended_to_itself() {
    let (engine, _) = setup("seed-excluded");
    let out = engine
        .recommend(1, &RecReq::new(10, 100, "full".into()))
        .unwrap();
    assert!(!out.items.is_empty(), "fixture must produce candidates");
    assert!(
        out.items.iter().all(|i| i.card.id != 1),
        "the seed appeared in its own recommendations"
    );
}

#[test]
fn every_item_carries_evidence_and_skips_are_named() {
    let (engine, _) = setup("evidence");
    let out = engine
        .recommend(1, &RecReq::new(5, 100, "full".into()))
        .unwrap();
    for item in &out.items {
        assert!(item.evidence.len() >= 2, "thin evidence: {:?}", item.evidence);
        for e in &item.evidence {
            assert!(e.raw.is_finite() && e.weight > 0.0);
            assert!((e.contribution - e.raw * e.weight).abs() < 1e-9);
        }
    }
    // The port does not implement these; naming them is the honest alternative
    // to scoring them zero.
    assert!(out.meta.degraded.iter().any(|d| d == "embedding"));
    assert!(out.meta.degraded.iter().any(|d| d == "als"));
}

#[test]
fn two_runs_over_the_same_pool_are_identical() {
    let (engine, _) = setup("deterministic");
    let req = RecReq::new(10, 100, "full".into());
    let a = engine.recommend(1, &req).unwrap();
    let b = engine.recommend(1, &req).unwrap();
    let ids = |r: &kindred_rs::model::RecResponse| -> Vec<i64> {
        r.items.iter().map(|i| i.card.id).collect()
    };
    assert_eq!(ids(&a), ids(&b));
    let scores = |r: &kindred_rs::model::RecResponse| -> Vec<String> {
        r.items.iter().map(|i| format!("{:.6}", i.score)).collect()
    };
    assert_eq!(scores(&a), scores(&b));
}

#[test]
fn a_lite_tune_scores_without_the_signals_it_does_not_have() {
    let (engine, _) = setup("lite");
    let out = engine
        .recommend(1, &RecReq::new(5, 100, "lite".into()))
        .unwrap();
    for item in &out.items {
        assert!(
            item.evidence.iter().all(|e| ["tag_overlap", "neighbourhood", "popularity"].contains(&e.signal)),
            "lite used a signal it does not weight: {:?}",
            item.evidence
        );
    }
}

#[test]
fn a_missing_seed_is_a_typed_error() {
    let (engine, _) = setup("missing-seed");
    let err = engine
        .recommend(999_999, &RecReq::new(5, 100, "full".into()))
        .unwrap_err();
    assert_eq!(err.code(), "WORK_NOT_FOUND");
}
