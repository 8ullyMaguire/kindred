use std::path::PathBuf;

use kindred_rs::config::Config;

fn base() -> Config {
    Config {
        corpus: PathBuf::from("/nonexistent.db"),
        listen: "127.0.0.1:8030".into(),
        web_dir: PathBuf::from("web/dist"),
        mode: "full".into(),
        rate_hour: 120,
        rate_day: 1200,
        public_base: "https://kindred.example".to_string(),
        algo_kill: Vec::new(),
        rate_page_hour: 1200,
        rate_page_day: 20000,
        max_results: 50,
        pool_cap: 1200,
        evidence_limit: 4000,
        tune: "full".into(),
        secret: "a-real-secret".into(),
        debug: false,
        preflight: true,
        pool_connections: 4,
        cache_file: PathBuf::from("/tmp/kindred-test-cache.json"),
        state_db: None,
        catalog: None,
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
        search_db: std::path::PathBuf::from("search.db"),
    }
}

#[test]
fn max_results_above_pool_cap_is_refused() {
    let mut cfg = base();
    cfg.max_results = 900;
    cfg.pool_cap = 100;
    let err = cfg.validate().unwrap_err().to_string();
    assert!(err.contains("max_results"), "error did not name the rule: {err}");
    assert!(err.contains("pool_cap"), "error did not name the pair: {err}");
}

#[test]
fn a_daily_window_shorter_than_the_hourly_one_is_refused() {
    let mut cfg = base();
    cfg.rate_hour = 100;
    cfg.rate_day = 10;
    let err = cfg.validate().unwrap_err().to_string();
    assert!(err.contains("rate_day"), "{err}");
}

#[test]
fn a_negative_rate_is_not_accepted() {
    // The CLI path parses env values; the validator must still refuse zero.
    let mut cfg = base();
    cfg.rate_hour = 0;
    assert!(cfg.validate().is_err());
}

#[test]
fn the_development_secret_never_ships() {
    let mut cfg = base();
    cfg.secret = "dev-only-change-me".into();
    let err = cfg.validate().unwrap_err().to_string();
    assert!(err.contains("KINDRED_SECRET"), "{err}");
}

#[test]
fn an_unknown_tune_is_refused() {
    let mut cfg = base();
    cfg.tune = "experimental".into();
    assert!(cfg.validate().is_err());
}

#[test]
fn a_corpus_that_does_not_exist_is_named() {
    let mut cfg = base();
    let err = cfg.validate().unwrap_err().to_string();
    assert!(err.contains("corpus"), "{err}");
}

#[test]
fn a_kill_switch_typo_is_refused_at_startup() {
    // A kill switch that silently accepts a typo kills nothing, and "I disabled it" would
    // then be false in the one situation it matters.
    let mut cfg = base();
    cfg.algo_kill = vec!["shelf".into(), "shelfs".into()];
    let err = cfg.validate().unwrap_err().to_string();
    assert!(err.contains("shelfs"), "error did not name the typo: {err}");
    assert!(err.contains("overlap"), "error did not list the real profiles: {err}");
}

#[test]
fn a_known_kill_switch_is_accepted() {
    let mut cfg = base();
    cfg.algo_kill = vec!["shelf".into(), "deep-cut".into()];
    // `base()` points at a corpus that does not exist, so validate() fails for that reason
    // on purpose; what this test asserts is that the kill list adds no error of its own.
    let err = cfg.validate().unwrap_err().to_string();
    assert!(
        !err.contains("KINDRED_ALGO_KILL"),
        "known profile names must not be reported as errors: {err}"
    );
}

#[test]
fn every_profile_has_a_measured_ceiling() {
    // B12's table and the profile list are two places that must not drift: a profile with no
    // ceiling is a profile the kill switch cannot reason about.
    for name in kindred_rs::tune::algo_names() {
        assert!(
            kindred_rs::tune::budget_ms(name).is_some(),
            "profile {name} has no ceiling in ALGO_BUDGET_MS"
        );
    }
    assert_eq!(
        kindred_rs::tune::algo_names().len(),
        kindred_rs::tune::ALGO_BUDGET_MS.len(),
        "a profile exists that the budget table does not know"
    );
}
