// A router that cannot be constructed panics inside axum, which is how a bad
// path pattern takes the whole service down at startup. Building it in a test
// turns that into a red test instead of a crash loop — which is exactly what
// "/feed/tags/{id}.xml" did (axum 0.8 allows one parameter per segment).
#[test]
fn the_extra_router_builds() {
    // Construction is the assertion: an invalid pattern panics here rather
    // than in the supervisor's restart loop.
    let _router = kindred_rs::pages_extra::router();
}
