use kindred_rs::taste_archive::parse_bookmarks;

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
