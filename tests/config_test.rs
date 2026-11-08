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
