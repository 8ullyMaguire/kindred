use std::path::PathBuf;

use rusqlite::Connection;

/// A small corpus with the SAME schema as the live mirror.
///
/// Fixtures that write one shape while production stores another are this
/// project's most expensive class of bug, so the columns here are copied from
/// the mirror rather than invented.
pub fn build(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/fixtures");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{name}-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(
        "
        PRAGMA journal_mode = MEMORY;
        CREATE TABLE works (
            id INTEGER PRIMARY KEY, url TEXT NOT NULL, title TEXT NOT NULL,
            authors TEXT NOT NULL, summary TEXT, rating TEXT,
            word_count INTEGER DEFAULT 0, hits INTEGER DEFAULT 0,
            kudos INTEGER DEFAULT 0, bookmarks INTEGER DEFAULT 0,
            chapters TEXT, language TEXT, complete INTEGER DEFAULT 0,
            update_date TEXT, first_seen TEXT NOT NULL DEFAULT 'x',
            last_updated TEXT NOT NULL DEFAULT 'x'
        );
        CREATE TABLE tags (id INTEGER PRIMARY KEY AUTOINCREMENT,
                           name TEXT UNIQUE NOT NULL COLLATE NOCASE);
        CREATE TABLE work_tags (
            work_id INTEGER NOT NULL, tag_id INTEGER NOT NULL,
            tag_type TEXT NOT NULL, PRIMARY KEY (work_id, tag_id, tag_type));
        CREATE TABLE users (id INTEGER PRIMARY KEY AUTOINCREMENT,
                            url TEXT UNIQUE NOT NULL, username TEXT);
        CREATE TABLE user_work_interactions (
            user_id INTEGER NOT NULL, work_id INTEGER NOT NULL,
            interaction_type TEXT NOT NULL, seed_work_id INTEGER,
            timestamp TEXT NOT NULL,
            PRIMARY KEY (user_id, work_id, interaction_type, seed_work_id));
        CREATE TABLE cooccurrence_edges (
            tag_a_id INTEGER NOT NULL, tag_b_id INTEGER NOT NULL,
            cooccur_count INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (tag_a_id, tag_b_id));
        ",
    )
    .unwrap();

    // Tags: a fandom-shaped name, warnings, a rating, and freeforms.
    let tags = [
        (1, "worm - wildbow"),                       // fandom
        (2, "graphic depictions of violence"),       // warning
        (3, "explicit"),                             // rating
        (4, "slow burn"),                            // freeform
        (5, "enemies to lovers"),                    // freeform
        (6, "hurt/comfort"),                         // freeform
        (7, "found family"),                         // freeform
        (8, "taylor hebert | skitter"),              // character
        (9, "taylor hebert/lisa wilbourn"),          // relationship
    ];
    for (id, name) in tags {
        conn.execute("INSERT INTO tags (id, name) VALUES (?1, ?2)", rusqlite::params![id, name])
            .unwrap();
    }

    // Six works. 1 is the seed; 2,3 share its rare tags; 4 shares only the fandom;
    // 5 is unrelated; 6 is the length twin of the seed.
    let works = [
        (1, "Seed: The Long Road", "alpha", 120_000, 500, 40, 0),
        (2, "Second: The Longer Road", "beta", 118_000, 900, 60, 0),
        (3, "Third: A Different Road", "gamma", 6_000, 300, 25, 1),
        (4, "Fourth: Fandom Only", "delta", 40_000, 700, 10, 0),
        (5, "Fifth: Unrelated", "epsilon", 2_000, 50, 2, 1),
        (6, "Sixth: Same Shape", "zeta", 121_000, 100, 3, 0),
    ];
    for (id, title, author, words, kudos, bookmarks, complete) in works {
        conn.execute(
            "INSERT INTO works (id, url, title, authors, summary, rating, word_count,
                                hits, kudos, bookmarks, chapters, language, complete, update_date)
             VALUES (?1, ?2, ?3, ?4, ?5, 'Explicit', ?6, ?7, ?8, ?9, ?10, 'English', ?11, '01 Oct 2026')",
            rusqlite::params![
                id,
                format!("https://archiveofourown.org/works/{id}"),
                title,
                author,
                format!("Summary of {title}"),
                words,
                kudos * 10,
                kudos,
                bookmarks,
                if complete == 1 { "3/3" } else { "3/?" },
                complete
            ],
        )
        .unwrap();
    }

    let wt: &[(i64, i64)] = &[
        (1, 1), (1, 2), (1, 3), (1, 4), (1, 6), (1, 8), (1, 9),
        (2, 1), (2, 2), (2, 3), (2, 4), (2, 6), (2, 8), (2, 9),
        (3, 1), (3, 2), (3, 5), (3, 7),
        (4, 1), (4, 4),
        (5, 5), (5, 7),
        (6, 1), (6, 4), (6, 6), (6, 9),
    ];
    for (work, tag) in wt {
        conn.execute(
            "INSERT INTO work_tags (work_id, tag_id, tag_type) VALUES (?1, ?2, 'freeforms')",
            [*work, *tag],
        )
        .unwrap();
    }

    // Readers: u1/u2 bookmark the seed and work 2 (collab evidence); u3 bookmarks
    // the seed and the unrelated work 5 (a single-vote edge).
    for uid in 1..=3 {
        conn.execute(
            "INSERT INTO users (id, url, username) VALUES (?1, ?2, ?3)",
            rusqlite::params![uid, format!("https://archiveofourown.org/users/u{uid}"), format!("u{uid}")],
        )
        .unwrap();
    }
    let interactions: &[(i64, i64)] = &[
        (1, 1), (1, 2), (2, 1), (2, 2), (3, 1), (3, 5), (1, 6), (2, 6),
    ];
    for (uid, wid) in interactions {
        conn.execute(
            "INSERT INTO user_work_interactions (user_id, work_id, interaction_type, seed_work_id, timestamp)
             VALUES (?1, ?2, 'bookmarked', 1, '2026-10-01T00:00:00Z')",
            [*uid, *wid],
        )
        .unwrap();
    }

    // Co-occurrence: seed tags 1,2,4,6 vote for tag 5 and 7.
    for (a, b, c) in [(1, 5, 40), (2, 5, 30), (4, 5, 12), (1, 7, 8), (4, 6, 6)] {
        conn.execute(
            "INSERT INTO cooccurrence_edges (tag_a_id, tag_b_id, cooccur_count) VALUES (?1, ?2, ?3)",
            [a, b, c],
        )
        .unwrap();
    }

    conn.execute_batch("PRAGMA wal_checkpoint;").ok();
    drop(conn);
    path
}
