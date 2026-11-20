use kindred_rs::ingest::parse::WorkMeta;
use kindred_rs::taste_archive::{
    archive_work_bundle, backoff_delay, classify_page_error, parse_bookmarks,
    select_candidates, PrivatePreferences, Signal, CONNECT_TIMEOUT, REQUEST_TIMEOUT,
};

#[test]
fn parses_bookmark_folders_into_private_taste_signals() {
    let html = include_str!("fixtures/bookmarks_sample.html");
    let p = parse_bookmarks(html).expect("fixture should parse");

    assert_eq!(p.liked_authors.len(), 2);
    assert_eq!(p.liked_searches.len(), 1);
    assert!(p.liked_tags.iter().any(|s| s.value == "Found Family"));
    assert!(p.disliked_tags.iter().any(|s| s.value == "Permanent Death"));
    assert!(p.exclusions.iter().any(|s| s.value == "2020-era crackfic"));
    assert!(p
        .liked_authors
        .iter()
        .all(|s| s.confidence == 1.0 && !s.source.is_empty()));
}


#[test]
fn writes_an_archive_bundle_with_manifest_and_index() {
    let dir = tempfile::tempdir().expect("tempdir");
    let meta = WorkMeta {
        id: 42,
        title: "Test Work".into(),
        url: "https://archiveofourown.org/works/42".into(),
        ..WorkMeta::default()
    };

    let manifest = archive_work_bundle(
        dir.path(),
        42,
        b"<html>raw</html>",
        &meta,
        Some(b"chapter text"),
        200,
        None,
    )
    .expect("bundle should write");

    assert_eq!(manifest.work_id, 42);
    assert_eq!(manifest.raw_bytes, 16);
    assert!(manifest.body_sha256.is_some());
    assert!(dir.path().join("works/42/raw.html").exists());
    assert!(dir.path().join("works/42/body.txt").exists());
    assert!(dir.path().join("works/42/manifest.json").exists());
    assert!(dir.path().join("index.jsonl").exists());
}

#[test]
fn selects_liked_works_and_excludes_dislikes() {
    let db = rusqlite::Connection::open_in_memory().expect("memory db");
    db.execute_batch(
        "CREATE TABLE works (id INTEGER PRIMARY KEY, url TEXT, title TEXT, authors TEXT, summary TEXT, rating TEXT, word_count INTEGER, hits INTEGER, kudos INTEGER, chapters TEXT, language TEXT, complete INTEGER, update_date TEXT);
         CREATE TABLE tags (id INTEGER PRIMARY KEY, name TEXT);
         CREATE TABLE work_tags (work_id INTEGER, tag_id INTEGER);
         INSERT INTO works VALUES (1,'u1','One','Alpha Author','',NULL,1000,10,5,NULL,NULL,1,NULL);
         INSERT INTO works VALUES (2,'u2','Two','Beta Author','',NULL,1000,10,5,NULL,NULL,1,NULL);
         INSERT INTO works VALUES (3,'u3','Three','Gamma Author','',NULL,1000,10,5,NULL,NULL,1,NULL);
         INSERT INTO works VALUES (4,'u4','Four','Alpha Author','',NULL,1000,10,5,NULL,NULL,1,NULL);
         INSERT INTO tags VALUES (1,'Found Family'); INSERT INTO tags VALUES (2,'Permanent Death'); INSERT INTO tags VALUES (3,'Slow Burn');
         INSERT INTO work_tags VALUES (1,1); INSERT INTO work_tags VALUES (2,1); INSERT INTO work_tags VALUES (2,3);
         INSERT INTO work_tags VALUES (3,2); INSERT INTO work_tags VALUES (4,1); INSERT INTO work_tags VALUES (4,2);",
    )
    .expect("schema");

    let prefs = PrivatePreferences {
        version: 1,
        updated_at: "2026-11-20T00:00:00Z".into(),
        liked_authors: vec![Signal::new("Alpha Author", "test", 1.0)],
        liked_searches: vec![],
        liked_tags: vec![
            Signal::new("Found Family", "test", 1.0),
            Signal::new("Slow Burn", "test", 1.0),
        ],
        liked_fandoms: vec![],
        liked_characters: vec![],
        liked_relationships: vec![],
        disliked_tags: vec![Signal::new("Permanent Death", "test", 1.0)],
        exclusions: vec![],
    };
    let candidates = select_candidates(&db, &prefs, 10).expect("selection");
    assert_eq!(candidates.iter().map(|c| c.work_id).collect::<Vec<_>>(), vec![1, 2]);
    assert!(candidates[0].reason.contains("Alpha Author"));
}


#[test]
fn adult_gate_is_recorded_without_a_body() {
    assert_eq!(
        classify_page_error("<h2>Adult Content Warning</h2>"),
        Some("adult_gate")
    );
    assert_eq!(classify_page_error("<h2>Normal Work</h2>"), None);
}


#[test]
fn rate_limit_backoff_respects_retry_after_and_caps() {
    assert_eq!(backoff_delay(429, 1, None).as_secs(), 30);
    assert_eq!(backoff_delay(429, 2, None).as_secs(), 60);
    assert_eq!(backoff_delay(403, 1, Some("120")).as_secs(), 120);
    assert_eq!(backoff_delay(429, 1, Some("9999")).as_secs(), 1200);
    assert_eq!(backoff_delay(403, 6, None).as_secs(), 1200);
}


#[test]
fn request_timeouts_are_bounded() {
    assert_eq!(REQUEST_TIMEOUT.as_secs(), 45);
    assert_eq!(CONNECT_TIMEOUT.as_secs(), 10);
}


#[test]
fn rate_limit_response_is_dropped_before_backoff() {
    let source = include_str!("../src/taste_archive.rs");
    let start = source.find("if status == 429 || status == 403 {").expect("rate-limit branch");
    let branch = &source[start..start + 900];
    let dropped = branch.find("drop(response)").expect("response dropped");
    let slept = branch.find("thread::sleep(delay)").expect("backoff sleep");
    assert!(dropped < slept, "drop the 429 response before sleeping");
}
