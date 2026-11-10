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

#[test]
fn a_semantic_lean_lifts_the_work_whose_text_matches() {
    let (engine, _cfg) = setup("embed-lift");
    // Every tag points at e0, so the seed's theme is e0 exactly. Work 6 also points at e0 —
    // it shares the seed's freeforms but is a weak match on every other signal — while works 2-5
    // point somewhere orthogonal. The lean should move 6 up; nothing else about the corpus
    // changes between the two arms.
    let dims = 8;
    let mut e0 = vec![0f32; dims];
    e0[0] = 1.0;
    let mut e1 = vec![0f32; dims];
    e1[1] = 1.0;
    let tags: Vec<(u32, Vec<f32>)> = (1u32..=9).map(|t| (t, e0.clone())).collect();
    let works: Vec<(i64, Vec<f32>)> = vec![
        (1, e0.clone()),
        (2, e1.clone()),
        (3, e1.clone()),
        (4, e1.clone()),
        (5, e1.clone()),
        (6, e0.clone()),
    ];
    let path = std::path::PathBuf::from("target/fixtures/embed-lift.bin");
    kindred_rs::embed::write(&path, dims, "fixture", &works, &tags).unwrap();
    let emb = kindred_rs::embed::Embedding::open(&path).unwrap().unwrap();
    let engine = engine.with_embeddings(Some(std::sync::Arc::new(emb)));

    let rank_of = |items: &[kindred_rs::model::ScoredItem], id: i64| -> Option<usize> {
        items.iter().position(|i| i.card.id == id)
    };
    let plain = engine
        .recommend(1, &RecReq::new(6, 100, "full".into()).with_embed(Some(0.0)))
        .unwrap();
    let leaned = engine
        .recommend(1, &RecReq::new(6, 100, "full".into()).with_embed(Some(0.3)))
        .unwrap();

    let e = leaned.meta.embed.as_ref().expect("meta.embed");
    assert_eq!(e["applied"], serde_json::json!(true));
    assert!(e["hits"].as_u64().unwrap_or(0) >= 5, "too few vectors hit: {e}");

    let (before, after) = (rank_of(&plain.items, 6), rank_of(&leaned.items, 6));
    assert!(
        before.is_some() && after.is_some(),
        "work 6 missing from an arm: before={before:?} after={after:?}"
    );
    assert!(
        after.unwrap() < before.unwrap(),
        "the semantic match did not move up: before={before:?} after={after:?}"
    );
    // The neutral arm is untouched by the sidecar existing.
    let again = engine
        .recommend(1, &RecReq::new(6, 100, "full".into()).with_embed(Some(0.0)))
        .unwrap();
    let ids = |r: &kindred_rs::model::RecResponse| -> Vec<i64> {
        r.items.iter().map(|i| i.card.id).collect()
    };
    assert_eq!(ids(&plain), ids(&again));
}

#[test]
fn an_embed_lean_without_a_sidecar_says_why_and_changes_nothing() {
    let (engine, _) = setup("embed-absent");
    let plain = engine.recommend(1, &RecReq::new(10, 100, "full".into())).unwrap();
    let leaned = engine
        .recommend(
            1,
            &RecReq::new(10, 100, "full".into()).with_embed(Some(0.25)),
        )
        .unwrap();
    // The lean was asked for, could not be applied, and said so rather than scoring zero.
    let e = leaned.meta.embed.as_ref().expect("meta.embed is reported");
    assert_eq!(e["applied"], serde_json::json!(false));
    assert_eq!(e["weight"], serde_json::json!(0.0));
    assert!(
        e["reason"].as_str().unwrap_or("").contains("no embeddings sidecar"),
        "reason did not name the missing sidecar: {e}"
    );
    // And the ranking is byte-identical to the neutral one, because nothing leaned.
    let ids = |r: &kindred_rs::model::RecResponse| -> Vec<i64> {
        r.items.iter().map(|i| i.card.id).collect()
    };
    assert_eq!(ids(&plain), ids(&leaned));
}

#[test]
fn the_prior_moves_the_order() {
    let (engine, _cfg) = setup("gravity-order");
    // A profile that clears the gate: 40 works, nine evidenced tags. Every corpus tag gets a
    // weight, so the prior can vote on any candidate — the fixture decides *which* works win.
    // ≥ MIN_EVIDENCED_TAGS (120) so the profile clears the gate; the fixture corpus only has nine
    // tag ids, and the extras simply never appear on a candidate.
    let tags: Vec<serde_json::Value> = (1i64..=120)
        .map(|t| serde_json::json!({"id": t, "name": format!("t{t}"), "weight": 1.0, "evidence": 5}))
        .collect();
    let doc = serde_json::json!({
        "profile": "fixture", "built_at": "2026-11-09", "mirror": "fixture",
        "works": 40, "offered": 40, "tags": tags,
    });
    let path = std::path::PathBuf::from("target/fixtures/owner-gravity.json");
    std::fs::create_dir_all("target/fixtures").unwrap();
    std::fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
    let prof = kindred_rs::profile::OwnerProfile::load(&path).unwrap();
    assert!(prof.clears_gate(), "fixture profile does not clear the gate");
    let engine = engine.with_profile(Some(std::sync::Arc::new(prof)));

    let ids = |r: &kindred_rs::model::RecResponse| -> Vec<i64> {
        r.items.iter().map(|i| i.card.id).collect()
    };
    let neutral = engine
        .recommend(1, &RecReq::new(6, 100, "full".into()).with_gravity(Some(0.0)))
        .unwrap();
    let leaned = engine
        .recommend(1, &RecReq::new(6, 100, "full".into()).with_gravity(Some(kindred_rs::profile::MAX_GRAVITY)))
        .unwrap();

    assert_ne!(
        ids(&neutral),
        ids(&leaned),
        "the prior is applied at the cap ({}) and changed nothing: {}",
        kindred_rs::profile::MAX_GRAVITY,
        ids(&neutral).len()
    );
    // The rule that outlives the field: the answer never names the prior it used.
    let raw = serde_json::to_string(&leaned).unwrap().to_lowercase();
    for w in ["gravity", "owner", "taste"] {
        assert!(!raw.contains(w), "the response names {w:?}: {raw}");
    }
}

#[test]
fn a_source_mask_restricts_the_pool_and_says_so_by_omission() {
    // Row R4 in docs/ROADMAP.md: the work page pays for a 1,200-candidate union to fill a
    // ten-item strip. Restricting the pool is a QUALITY decision, so the mechanism has to be
    // exact: a source that was not asked for must not contribute a candidate, and the SECOND
    // request must not be answered from the first one's cached pool.
    use kindred_rs::pool_cache::{SRC_ALL, SRC_TAG};
    let (engine, cfg) = setup("mask");
    let cap = cfg.pool_cap as usize;

    let tags_only = engine
        .recommend(1, &RecReq::new(10, cap, cfg.tune.clone()).with_sources(SRC_TAG))
        .expect("a tags-only pool must still answer");
    assert!(!tags_only.items.is_empty(), "tags alone produced nothing to rank");
    assert_eq!(tags_only.meta.pool.neighbour_candidates, 0, "a tags-only pool fetched neighbours");
    assert_eq!(tags_only.meta.pool.collab_candidates, 0, "a tags-only pool fetched collab");
    assert!(tags_only.meta.pool.tag_candidates > 0, "a tags-only pool fetched no tags");

    // Same seed, same cap, different mask, immediately after. If the mask were not part of the
    // pool cache key this would be served the entry above and still report zeros.
    let all = engine
        .recommend(1, &RecReq::new(10, cap, cfg.tune.clone()).with_sources(SRC_ALL))
        .expect("the full pool must still answer");
    assert!(
        all.meta.pool.neighbour_candidates > 0 || all.meta.pool.collab_candidates > 0,
        "the full pool reported the tags-only pool's composition ({} tag / {} neighbour / {} collab): \
         the cache key ignores the mask",
        all.meta.pool.tag_candidates,
        all.meta.pool.neighbour_candidates,
        all.meta.pool.collab_candidates
    );

    // Provenance, from the instrument's own view.
    let members_tags: std::collections::HashMap<i64, u8> =
        engine.pool_members(1, cap, SRC_TAG).expect("pool").into_iter().collect();
    assert!(
        members_tags.values().all(|m| m & SRC_TAG != 0),
        "a tags-only pool reported a candidate with no tag provenance"
    );
    assert!(
        members_tags.len() >= tags_only.items.len(),
        "the pool cannot fill the page it just filled"
    );

    // A request that excludes every source has no pool to build, and says so instead of
    // answering with an empty list that reads like "nothing is similar".
    assert!(engine.recommend(1, &RecReq::new(10, cap, cfg.tune.clone()).with_sources(0)).is_err());
}

#[test]
fn a_tag_disjoint_cohort_contains_only_pairs_that_share_no_tag() {
    // E5's premise (docs/ROADMAP.md): a tag ranker cannot reach a disjoint pair by construction,
    // so recall on those pairs is the one metric that can see a semantic win. If the cohort ever
    // includes a pair that DOES share a tag, the metric silently becomes "all pairs" again.
    use kindred_rs::eval::{disjoint_cohort, Metric};
    let (engine, _cfg) = setup("disjoint");
    assert_eq!(Metric::TagDisjoint.as_str(), "tag-disjoint");

    let cohort = disjoint_cohort(&engine, 100).expect("cohort");
    // Independent check, one work at a time, so it does not share the batched read's mistake.
    let mut checked = 0usize;
    for (user, seed, held) in &cohort {
        let seed_tags: std::collections::HashSet<i64> = engine
            .corpus
            .tags_for_work(*seed)
            .expect("tags")
            .into_iter()
            .map(|r| r.id as i64)
            .collect();
        for h in held {
            let ht: std::collections::HashSet<i64> = engine
                .corpus
                .tags_for_work(*h)
                .expect("tags")
                .into_iter()
                .map(|r| r.id as i64)
                .collect();
            assert!(
                seed_tags.is_disjoint(&ht),
                "reader {user}: seed {seed} and held {h} share tags, so this pair cannot be scored by the metric"
            );
            checked += 1;
        }
    }
    // A cohort that is empty proves nothing about the filter. Say which it is.
    if cohort.is_empty() {
        eprintln!("fixture has no tag-disjoint reader pairs; the invariant above was not exercised");
    } else {
        assert!(checked > 0, "cohort members carry no pairs");
    }
}

#[test]
fn the_eval_arm_carries_the_pull_and_the_report_names_it() {
    // FB1c measures the ceiling with `eval --gravity 0.30`. Two arms run through `arm_for`, and if
    // the flag stops being forwarded the two arms become one run compared with itself — which
    // prints a clean "difference +0.0000" and reads as a measured tie. Assert the forwarding, and
    // assert arm A stays neutral so "prior off" is not silently "prior on".
    use kindred_rs::eval::arm_for;
    use kindred_rs::pool_cache::SRC_ALL;
    let neutral = arm_for("full", 10, 100, SRC_ALL, None, None);
    assert_eq!(neutral.gravity, None, "arm A must be neutral");
    let leaned = arm_for("full", 10, 100, SRC_ALL, None, Some(kindred_rs::profile::MAX_GRAVITY));
    assert_eq!(
        leaned.gravity,
        Some(kindred_rs::profile::MAX_GRAVITY),
        "the pull did not reach the request"
    );
    let embedded = arm_for("full", 10, 100, SRC_ALL, Some(0.12), None);
    assert_eq!(embedded.embed, Some(0.12), "the embedding arm stopped being forwarded");
}
