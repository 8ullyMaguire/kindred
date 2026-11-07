//! End-to-end search: a real mirror-shaped database, a real snapshot, real queries.
//!
//! The unit tests in `src/searchq.rs` assert the SQL a query produces; these assert what
//! the SQL returns. A builder that emits the right clause against a database that answers
//! wrongly is the failure mode both suites exist to prevent, and only one of them can see
//! it.

use std::path::Path;

use kindred_rs::corpus::Corpus;
use kindred_rs::search_db::{self, Results};
use kindred_rs::searchq;

fn mirror(dir: &Path) -> std::path::PathBuf {
    let path = dir.join("mirror.db");
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch(
        "CREATE TABLE works (
            id INTEGER PRIMARY KEY, url TEXT, title TEXT, authors TEXT, summary TEXT,
            rating TEXT, word_count INTEGER, hits INTEGER, kudos INTEGER,
            bookmarks INTEGER, chapters TEXT, language TEXT, complete INTEGER,
            update_date TEXT, first_seen TEXT, last_updated TEXT);
         CREATE TABLE tags (id INTEGER PRIMARY KEY, name TEXT UNIQUE NOT NULL COLLATE NOCASE);
         CREATE TABLE work_tags (work_id INTEGER, tag_id INTEGER, tag_type TEXT,
            PRIMARY KEY (work_id, tag_id, tag_type));",
    )
    .unwrap();

    // Two fandoms, a shared freeform, and enough variety for every filter to have
    // something to exclude as well as something to keep.
    let works: &[(i64, &str, &str, &str, &str, i64, i64, i64, i64, &str, &str, i64, &str)] = &[
        (1, "Coffee Shop Rules", "alice", "A slow burn in a coffee shop.", "Mature", 120_000, 90_000, 4_000, 300, "12/?", "English", 0, "14 Nov 2025"),
        (2, "The Long Winter", "bob, carol", "Slow burn, no coffee.", "Teen And Up Audiences", 8_000, 3_000, 120, 12, "1/1", "English", 1, "02 Jan 2024"),
        (3, "Space Coffee", "alice", "Espresso in orbit.", "General Audiences", 900, 40_000, 60, 4, "1/1", "English", 1, "20 Jun 2023"),
        (4, "Time Travel Fix-It", "dana", "The war, again, but better.", "Explicit", 200_000, 500_000, 9_000, 900, "40/40", "English", 1, "05 Mar 2022"),
        (5, "Coffee and Fluff", "erin", "Nothing happens.", "Not Rated", 400, 100, 2, 0, "1/?", "French", 0, "11 Sep 2021"),
    ];
    for w in works {
        conn.execute(
            "INSERT INTO works (id, url, title, authors, summary, rating, word_count, hits,
                                kudos, bookmarks, chapters, language, complete, update_date,
                                first_seen, last_updated)
             VALUES (?1, '', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, '', ?13)",
            rusqlite::params![w.0, w.1, w.2, w.3, w.4, w.5, w.6, w.7, w.8, w.9, w.10, w.11, w.12],
        )
        .unwrap();
    }
    let tags: &[(&str, &str)] = &[
        ("Slow Burn", "freeforms"),
        ("Fluff", "freeforms"),
        ("Time Travel", "freeforms"),
        ("Harry Potter", "fandoms"),
        ("Original Work", "fandoms"),
        ("Alice/Erin", "relationships"),
        ("Alice", "characters"),
        ("Major Character Death", "warnings"),
        ("M/M", "categories"),
    ];
    for (i, (name, _)) in tags.iter().enumerate() {
        conn.execute(
            "INSERT INTO tags (id, name) VALUES (?1, ?2)",
            rusqlite::params![i as i64 + 1, name],
        )
        .unwrap();
    }
    let link = |work: i64, tag: i64| {
        conn.execute(
            "INSERT INTO work_tags (work_id, tag_id, tag_type) VALUES (?1, ?2, ?3)",
            rusqlite::params![work, tag, tags[tag as usize - 1].1],
        )
        .unwrap();
    };
    link(1, 1); link(1, 4); link(1, 6); link(1, 7); link(1, 9);
    link(2, 1); link(2, 5); link(2, 8);
    link(3, 4);
    link(4, 3); link(4, 5);
    link(5, 1); link(5, 2);
    drop(conn);
    path
}

fn snapshot() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let mirror = mirror(dir.path());
    let corpus = Corpus::open(&mirror, 2).unwrap();
    let out = dir.path().join("search.db");
    search_db::build(&corpus, &out).unwrap();
    (dir, out)
}

fn run(db: &Path, q: &str) -> Results {
    let query = searchq::parse(q).expect("the query parses");
    search_db::search(db, &query).expect("the search runs")
}

#[test]
fn free_text_ranks_by_relevance_and_finds_the_summary_too() {
    let (_d, db) = snapshot();
    // "slow burn" appears in work 1's summary and work 2's summary, and in work 5's
    // title ("Fluff" is a tag, not text). Both must be found: searching titles only
    // would miss the phrase that a reader most likely typed.
    let hits = run(&db, "slow burn");
    assert!(hits.ids.contains(&1), "work 1 (summary) must match: {:?}", hits.ids);
    assert!(hits.ids.contains(&2), "work 2 (summary) must match: {:?}", hits.ids);
    assert!(!hits.ids.contains(&3), "unrelated work matched");
}

#[test]
fn a_tag_filter_and_free_text_narrow_together() {
    let (_d, db) = snapshot();
    let text_only = run(&db, "coffee");
    let both = run(&db, r#"coffee freeform:"slow burn""#);
    assert!(text_only.total >= both.total);
    // Works 1, 2 and 5 all mention coffee and all carry slow burn — work 2 in its
    // summary ("Slow burn, no coffee."), work 5 in its title.
    assert_eq!(both.total, 3, "coffee + slow burn: {:?}", both.ids);
    assert!(!both.ids.contains(&3), "work 3 has coffee but not the tag");
}

#[test]
fn a_tag_type_filter_excludes_a_tag_of_another_type() {
    let (_d, db) = snapshot();
    // "Alice" is a character tag; "Alice/Erin" is a relationship. A `character:` filter
    // must not match the relationship, and vice versa.
    let characters = run(&db, "character:alice");
    assert_eq!(characters.ids, vec![1]);
    let relationships = run(&db, r#"relationship:"Alice/Erin""#);
    assert_eq!(relationships.ids, vec![1]);
    let fandom = run(&db, r#"fandom:"Harry Potter""#);
    assert_eq!(fandom.ids, vec![1, 3]);
}

#[test]
fn negation_removes_only_the_named_tag() {
    let (_d, db) = snapshot();
    let all_of_tag = run(&db, r#"freeform:"slow burn""#);
    let without = run(&db, r#"freeform:"slow burn" -freeform:fluff"#);
    assert_eq!(all_of_tag.total, 3, "works 1, 2 and 5 carry slow burn");
    assert_eq!(without.total, 2, "work 5 is the fluff one");
    assert!(!without.ids.contains(&5));
}

#[test]
fn numeric_ranges_include_both_ends_and_exclude_the_rest() {
    let (_d, db) = snapshot();
    let mid = run(&db, "words:8000..120000");
    let mut ids = mid.ids.clone();
    ids.sort_unstable();
    assert_eq!(ids, vec![1, 2], "8k and 120k are both inside an inclusive range");
    let long = run(&db, "words:>150000");
    assert_eq!(long.ids, vec![4]);
}

#[test]
fn completion_language_and_rating_filter_independently() {
    let (_d, db) = snapshot();
    assert_eq!(run(&db, "complete:true").total, 3);
    assert_eq!(run(&db, "complete:false").total, 2);
    assert_eq!(run(&db, "language:french").ids, vec![5]);
    assert_eq!(run(&db, "rating:explicit").ids, vec![4]);
    assert_eq!(run(&db, r#"-rating:"Not Rated""#).total, 4);
}

#[test]
fn dates_are_windows_not_strings() {
    let (_d, db) = snapshot();
    // A lexical comparison would put "02 Jan 2024" before "14 Nov 2025" wrongly for
    // some formats; the snapshot stores days so the window is a number.
    let recent = run(&db, "updated:2024");
    assert_eq!(recent.ids, vec![2]);
    let since = run(&db, "updated:>2023-01");
    let mut ids = since.ids.clone();
    ids.sort_unstable();
    assert_eq!(ids, vec![1, 2, 3], "2024-11, 2024-01 and 2023-06 are all after 2023-01");
    // And the bound is a moment, not a bucket: everything is after 2021-06.
    assert_eq!(run(&db, "updated:>2021-06").total, 5);
}

#[test]
fn sorts_are_honoured() {
    let (_d, db) = snapshot();
    // Works 3 and 4 carry "Original Work"; 4 has 9 000 kudos and 200 000 words, so the
    // two orders disagree — which is the only way to tell the sort was applied at all.
    // Works 2 and 4 carry "Original Work": 4 has 9 000 kudos and 200 000 words, 2 has
    // 120 kudos and 8 000 words, and 2 was updated later (2024 vs 2022) — so the three
    // orders are not all the same order, which is what makes this a test.
    assert_eq!(
        run_sorted(&db, r#"fandom:"Original Work""#, searchq::Sort::Kudos),
        vec![4, 2]
    );
    assert_eq!(
        run_sorted(&db, r#"fandom:"Original Work""#, searchq::Sort::Words),
        vec![4, 2]
    );
    assert_eq!(
        run_sorted(&db, r#"fandom:"Original Work""#, searchq::Sort::Updated),
        vec![2, 4],
        "2024 is newer than 2022"
    );
}

/// Helper: parse and search with an explicit sort.
fn run_sorted(db: &Path, q: &str, sort: searchq::Sort) -> Vec<i64> {
    let mut query = searchq::parse(q).expect("parses");
    query.sort = sort;
    search_db::search(db, &query).expect("runs").ids
}

#[test]
fn facets_count_the_matches_and_respect_the_filter() {
    let (_d, db) = snapshot();
    let query = searchq::parse(r#"freeform:"slow burn""#).unwrap();
    let facets = search_db::facets(&db, &query, 5).unwrap();
    // The snapshot keeps the mirror's canonical case ("Slow Burn"); the query language is
    // case-insensitive and the tag table is NOCASE, so the comparison here is too.
    let slow = facets
        .iter()
        .find(|(k, n, _)| k == "freeforms" && n.eq_ignore_ascii_case("slow burn"))
        .unwrap_or_else(|| panic!("facets were {facets:?}"));
    assert_eq!(slow.2, 3, "works 1, 2 and 5 carry it");
    let hp = facets
        .iter()
        .find(|(k, n, _)| k == "fandoms" && n == "Harry Potter")
        .expect("the fandom facet rides along");
    assert_eq!(hp.2, 1, "only work 1 is both slow burn and Harry Potter");
}
