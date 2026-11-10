use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Instant;

use kindred_rs::{api, engine, Config, Corpus, Index};

fn repo_cmd(a: &str) -> bool {
    a == "eval" || a == "promote"
}

fn flag_value(args: &[String], name: &str) -> Option<String> {
    // Accepts both `--k 20` and `--k=20`.
    for (i, a) in args.iter().enumerate() {
        if let Some(v) = a.strip_prefix(&format!("{name}=")) {
            return Some(v.to_string());
        }
        if a == name {
            if let Some(v) = args.get(i + 1) {
                return Some(v.clone());
            }
        }
    }
    None
}

/// `kindred eval` / `kindred promote`.
///
/// Both are offline: they read the mirror, build the index from the cache, and
/// print a verdict. They never write to the state DB — the running server holds it
/// open immutable, and a second writer would break that promise.
fn run_eval(args: &[String]) -> anyhow::Result<i32> {
    // Config parses the server's flags and refuses anything it does not know, so the
    // eval-only flags are removed first rather than taught to the server's parser:
    // a flag that only exists offline should not appear in `serve --help`.
    const EVAL_FLAGS: &[&str] = &[
        "--algo",
        "--against",
        "--k",
        "--readers",
        "--min-readers",
        "--dump-users",
        "--gravity",
        "--embed",
        "--compare",
        "--pool",
        "--parity",
        "--out",
        "--n",
        "--sources",
        "--metric",
    ];
    // Flags that take NO value. They must be stripped here too, or `Config` refuses them
    // before the measurement ever runs.
    const EVAL_BOOL_FLAGS: &[&str] = &["--pool-recall"];
    let mut server_args: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if i == 0 || repo_cmd(a) {
            i += 1;
            continue;
        }
        if EVAL_BOOL_FLAGS.contains(&a.as_str()) {
            i += 1;
            continue;
        }
        if EVAL_FLAGS.contains(&a.as_str()) {
            i += 2;
            continue;
        }
        if EVAL_FLAGS.iter().any(|f| a.starts_with(&format!("{f}="))) {
            i += 1;
            continue;
        }
        server_args.push(a.clone());
        i += 1;
    }
    // `--preflight` makes Config skip the deployment checks (web assets, secret).
    // An offline eval needs a corpus and a cache, not a built front end, and being
    // forced to have one is how a measurement tool ends up run from the wrong
    // directory with a confusing error.
    let mut with_preflight = server_args.clone();
    with_preflight.push("--preflight".to_string());
    let cfg = Config::from_args(&with_preflight)?;
    let corpus = Arc::new(Corpus::open(&cfg.corpus, cfg.pool_connections)?);
    let idx = Arc::new(Index::load(&corpus, &cfg)?);
    // F6: an A/B over the owner prior is a comparison of two dumps taken with different
    // weights, so the engine that produces a dump has to be able to carry the prior at all.
    let profile = kindred_rs::profile::OwnerProfile::load(&cfg.profile)
        .ok()
        .map(std::sync::Arc::new);
    let graph = kindred_rs::taggraph::open(&cfg.search_db, &cfg.tag_graph).map(std::sync::Arc::new);
    let embeddings = kindred_rs::embed::Embedding::open(&cfg.embeddings)
        .ok()
        .flatten()
        .map(std::sync::Arc::new);
    let engine = kindred_rs::engine::Engine::new(corpus.clone(), idx.clone())
        .with_profile(profile)
        .with_graph(graph)
        .with_embeddings(embeddings);

    // `--compare A B` is the measurement, not a re-run: two dumps, paired by reader, and the
    // same bootstrap the promotion gate uses.
    if let Some(b) = flag_value(args, "--compare") {
        let a = flag_value(args, "--dump-users").unwrap_or_default();
        if a.is_empty() {
            anyhow::bail!("--compare needs --dump-users for arm A and --compare for arm B");
        }
        let read = |path: &str| -> anyhow::Result<std::collections::HashMap<i64, f64>> {
            let text = std::fs::read_to_string(path)
                .map_err(|e| anyhow::anyhow!("cannot read {path}: {e}"))?;
            let mut out = std::collections::HashMap::new();
            for line in text.lines().filter(|l| !l.trim().is_empty()) {
                let v: serde_json::Value = serde_json::from_str(line)
                    .map_err(|e| anyhow::anyhow!("{path}: {e}"))?;
                let user = v["user"].as_i64().unwrap_or(-1);
                out.insert(user, v["a"].as_f64().unwrap_or(0.0));
            }
            Ok(out)
        };
        let k: usize = flag_value(args, "--k").and_then(|v| v.parse().ok()).unwrap_or(10);
        let arm_a = read(&a)?;
        let arm_b = read(&b)?;
        // Per-reader deltas are collected through a map, whose iteration order is not stable
        // between processes. The bootstrap resamples by index, so an unstable order made the
        // reported interval move between two runs over the SAME two files (observed
        // [-0.0140,+0.0045] then [-0.0135,+0.0050]). Sorting pins it.
        let mut deltas: Vec<f64> = Vec::new();
        let mut na = 0.0;
        let mut nb = 0.0;
        for (user, va) in &arm_a {
            if let Some(vb) = arm_b.get(user) {
                deltas.push(vb - va);
                na += va;
                nb += vb;
            }
        }
        deltas.sort_by(|x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal));
        let n = deltas.len();
        if n == 0 {
            anyhow::bail!("the two dumps share no readers");
        }
        let mean = deltas.iter().sum::<f64>() / n as f64;
        let (lo, hi) = kindred_rs::eval::bootstrap_ci(&deltas);
        println!("paired readers: {n}");
        println!("arm A recall@{k}: {:.4}   arm B recall@{k}: {:.4}", na / n as f64, nb / n as f64);
        println!("delta (B - A): {mean:+.4}   95% CI [{lo:+.4}, {hi:+.4}]");
        if lo > 0.0 {
            println!("VERDICT: B better on this sample (the interval excludes zero)");
        } else if hi < 0.0 {
            println!("VERDICT: B worse on this sample (the interval excludes zero)");
        } else {
            println!("NO VERDICT: the interval straddles zero — this sample cannot tell A from B");
        }
        return Ok(0);
    }

    // K3's acceptance instrument: the top-10 for a fixed seed list, offline, so two builds can
    // be compared without the HTTP layer, the rate limiter, or a running server. It exists
    // because a crate extraction is only a refactor if the ranking does not move, and "the tests
    // pass" cannot see that — a re-ordered tie is invisible to every unit test in this repo.
    if let Some(path) = flag_value(args, "--parity") {
        let out_path = flag_value(args, "--out").unwrap_or_else(|| "parity.txt".to_string());
        let text = std::fs::read_to_string(&path)
            .map_err(|e| anyhow::anyhow!("cannot read {path}: {e}"))?;
        let gravity: f64 = flag_value(args, "--gravity")
            .and_then(|v| v.parse().ok())
            .unwrap_or(cfg.gravity);
        let embed: f64 = flag_value(args, "--embed")
            .and_then(|v| v.parse().ok())
            .unwrap_or(cfg.embed_weight);
        let n: usize = flag_value(args, "--n")
            .and_then(|v| v.parse().ok())
            .unwrap_or(10);
        let mut lines = String::new();
        let mut done = 0usize;
        let mut missing = 0usize;
        for raw in text.lines() {
            let Ok(id) = raw.trim().parse::<i64>() else { continue };
            let req = kindred_rs::engine::RecReq::new(n, cfg.pool_cap as usize, cfg.tune.clone())
                .with_gravity(Some(gravity))
                .with_embed(Some(embed));
            match engine.recommend(id, &req) {
                Ok(rec) => {
                    let ids: Vec<String> = rec.items.iter().map(|i| i.card.id.to_string()).collect();
                    lines.push_str(&format!("{id}\t{}\n", ids.join(",")));
                    done += 1;
                }
                Err(_) => {
                    lines.push_str(&format!("{id}\tMISSING\n"));
                    missing += 1;
                }
            }
        }
        std::fs::write(&out_path, lines)?;
        println!("parity: wrote {out_path} for {done} seeds ({missing} missing)");
        return Ok(0);
    }

    // K1: the pool's ceiling, measured. This runs before the arm comparison because it is
    // not a comparison: it asks whether the right work was ever a candidate, which no
    // weight can change. The cap is the one the SITE serves (`cfg.pool_cap`, 1200 by
    // default), not `engine.cfg_pool_cap()` — that constant is 800 and is what `eval`'s
    // arms use, so the two measurements have been quietly answering about different pools.
    if args.iter().any(|a| a == "--pool-recall") {
        let readers: usize = flag_value(args, "--readers")
            .and_then(|v| v.parse().ok())
            .unwrap_or(200);
        let cap: usize = flag_value(args, "--pool")
            .and_then(|v| v.parse().ok())
            .unwrap_or(cfg.pool_cap as usize);
        let report = kindred_rs::eval::pool_recall(&engine, readers, cap)?;
        let pct = |n: usize| {
            if report.pairs == 0 {
                0.0
            } else {
                n as f64 / report.pairs as f64
            }
        };
        println!(
            "pool recall: {} readers, {} held-out pairs, pool cap {}",
            report.readers, report.pairs, cap
        );
        println!(
            "  in the pool: {:.4}  95% CI [{:+.4}, {:+.4}]  ({}/{})",
            report.recall, report.ci_lo, report.ci_hi, report.in_pool, report.pairs
        );
        println!(
            "  any source:  tag {:.4}  collab {:.4}  neighbour {:.4}",
            pct(report.any[0]),
            pct(report.any[1]),
            pct(report.any[2])
        );
        println!(
            "  ONLY source: tag {:.4}  collab {:.4}  neighbour {:.4}   <- lost if dropped",
            pct(report.only[0]),
            pct(report.only[1]),
            pct(report.only[2])
        );
        println!(
            "  ceiling on recall@10: {:.4}; unreachable: {:.4}",
            report.recall,
            1.0 - report.recall
        );
        println!(
            "  mean pool size {:.0}; the {} sampled seeds reach {} distinct works ({:.1}% of {})",
            report.pool_size,
            report.readers,
            report.reached,
            100.0 * report.reached as f64 / report.corpus.max(1) as f64,
            report.corpus
        );
        return Ok(0);
    }

    let gravity: f64 = flag_value(args, "--gravity")
        .and_then(|v| v.parse().ok())
        .unwrap_or(cfg.gravity);
    if !(0.0..=kindred_rs::profile::MAX_GRAVITY).contains(&gravity) {
        anyhow::bail!(
            "--gravity must be within 0..={} (got {gravity})",
            kindred_rs::profile::MAX_GRAVITY
        );
    }
    let embed: f64 = flag_value(args, "--embed")
        .and_then(|v| v.parse().ok())
        .unwrap_or(cfg.embed_weight);
    if !(0.0..=kindred_rs::embed::MAX_EMBED).contains(&embed) {
        anyhow::bail!(
            "--embed must be within 0..={} (got {embed})",
            kindred_rs::embed::MAX_EMBED
        );
    }

    let algo = flag_value(args, "--algo").unwrap_or_default();
    let against = flag_value(args, "--against").unwrap_or_default();
    let k: usize = flag_value(args, "--k")
        .and_then(|v| v.parse().ok())
        .unwrap_or(10);
    let max_readers: usize = flag_value(args, "--readers")
        .and_then(|v| v.parse().ok())
        .unwrap_or(200);
    let min_readers: usize = flag_value(args, "--min-readers")
        .and_then(|v| v.parse().ok())
        .unwrap_or(kindred_rs::eval::MIN_READERS);
    let dump = flag_value(args, "--dump-users");

    let sources_b = match flag_value(args, "--sources").as_deref() {
        None => kindred_rs::pool_cache::SRC_ALL,
        Some(spec) => {
            let mut mask = 0u8;
            for part in spec.split(',') {
                match part.trim() {
                    "tags" | "tag" => mask |= kindred_rs::pool_cache::SRC_TAG,
                    "collab" => mask |= kindred_rs::pool_cache::SRC_COLLAB,
                    "neighbours" | "neighbors" | "neighbour" => {
                        mask |= kindred_rs::pool_cache::SRC_NEIGHBOUR
                    }
                    "all" => mask |= kindred_rs::pool_cache::SRC_ALL,
                    other => {
                        return Err(anyhow::anyhow!(
                            "--sources: {other} is not a pool source (tags, collab, neighbours, all)"
                        ))
                    }
                }
            }
            if mask == 0 {
                return Err(anyhow::anyhow!(
                    "--sources: empty mask, so arm B has no candidates"
                ));
            }
            mask
        }
    };
    let metric = match flag_value(args, "--metric").as_deref() {
        None | Some("all") => kindred_rs::eval::Metric::All,
        Some("tag-disjoint") => kindred_rs::eval::Metric::TagDisjoint,
        Some(other) => {
            return Err(anyhow::anyhow!(
                "--metric: {other} is not a metric (all, tag-disjoint)"
            ))
        }
    };
    let report = kindred_rs::eval::run(
        &engine,
        &algo,
        &against,
        max_readers,
        k,
        min_readers,
        kindred_rs::pool_cache::SRC_ALL,
        sources_b,
        flag_value(args, "--embed").and_then(|v| v.parse::<f64>().ok()),
        flag_value(args, "--gravity").and_then(|v| v.parse::<f64>().ok()),
        metric,
    )?;

    // A dump is a deliverable in its own right: the caller asked for per-reader recalls to feed
    // a second arm, and this run's own A/B verdict is beside the point. It used to exit 1 anyway
    // (because the default comparison is a profile against itself and therefore has no verdict),
    // so a script driving `--dump-users` saw failure for a file it was holding.
    let mut wrote_dump = false;
    if let Some(path) = dump {
        use std::io::Write;
        let lists = engine.corpus.reader_lists(3, max_readers)?;
        let req_a = kindred_rs::engine::RecReq::new(k, engine.cfg_pool_cap(), "full".into())
            .with_gravity(Some(gravity))
            .with_embed(Some(embed))
            .with_algo(if algo.is_empty() || algo == "full" {
                None
            } else {
                Some(algo.clone())
            });
        let mut out = std::fs::File::create(&path)
            .map_err(|e| anyhow::anyhow!("cannot write {path}: {e}"))?;
        for (user, works) in &lists {
            let seed = works.iter().copied().min().unwrap_or(0);
            let held: std::collections::HashSet<i64> =
                works.iter().copied().filter(|w| *w != seed).collect();
            let hit = engine
                .recommend(seed, &req_a)
                .map(|r| r.items.iter().filter(|i| held.contains(&i.card.id)).count())
                .unwrap_or(0);
            let recall = if held.is_empty() {
                0.0
            } else {
                hit as f64 / held.len().min(k) as f64
            };
            writeln!(
                out,
                "{}",
                kindred_rs::eval::dump_line(*user, seed, held.len(), recall, 0.0)
            )?;
        }
        println!("dump: {} readers written to {path}", lists.len());
        wrote_dump = true;
    }

    // A run is recorded as a file, not a row. The running server holds the state DB
    // open immutable, which is sound only while nothing writes it; a CLI that wrote
    // eval_runs would quietly break that promise. /eval reads this directory too.
    let runs_dir = std::env::var("KINDRED_EVAL_RUNS")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| {
            cfg.cache_file
                .parent()
                .map(|p| p.join("eval-runs"))
                .unwrap_or_else(|| std::path::PathBuf::from("eval-runs"))
        });
    if std::fs::create_dir_all(&runs_dir).is_ok() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let path = runs_dir.join(format!("run-{stamp}.json"));
        let doc = serde_json::json!({
            "algo": report.algo_a,
            "against": report.algo_b,
            "readers": report.readers,
            "k": report.k,
            "recall_a": report.recall_a,
            "recall_b": report.recall_b,
            "diff": report.diff,
            "ci_lo": report.ci_lo,
            "ci_hi": report.ci_hi,
            "verdict": report.verdict,
            "why": report.why,
        });
        if let Ok(text) = serde_json::to_string_pretty(&doc) {
            let _ = std::fs::write(&path, text);
            println!("run recorded: {}", path.display());
        }
    }

    println!(
        "eval: {} [pool: {}] vs {} [pool: {}, g={}] over {} paired readers / {} pairs at k={} (metric: {})\n  recall@{} {} {:.4} / {} {:.4}\n  difference {:+.4}  95% CI [{:+.4}, {:+.4}]\n  VERDICT: {} — {}",
        report.algo_a,
        mask_label(report.sources_a),
        report.algo_b,
        mask_label(report.sources_b),
        match report.gravity_b {
            Some(g) => format!("{g:.2}"),
            None => "off".to_string(),
        },
        report.readers,
        report.pairs,
        report.k,
        report.metric,
        report.k,
        report.algo_a,
        report.recall_a,
        report.algo_b,
        report.recall_b,
        report.diff,
        report.ci_lo,
        report.ci_hi,
        report.verdict.to_uppercase(),
        report.why
    );

    // The exit code is the decision: 0 when a dump was written (that was the ask), otherwise 0
    // only when the interval excludes zero and the sample clears the floor. A refusal is a
    // result, so it must be visible to a script rather than left in the text.
    Ok(if wrote_dump || report.is_verdict() { 0 } else { 1 })
}

/// A pool source mask as a word, for a report that must name what it measured.
fn mask_label(mask: u8) -> String {
    if mask & kindred_rs::pool_cache::SRC_ALL == kindred_rs::pool_cache::SRC_ALL {
        return "all".to_string();
    }
    if mask == 0 {
        return "none".to_string();
    }
    let mut parts: Vec<&str> = Vec::new();
    if mask & kindred_rs::pool_cache::SRC_TAG != 0 {
        parts.push("tags");
    }
    if mask & kindred_rs::pool_cache::SRC_COLLAB != 0 {
        parts.push("collab");
    }
    if mask & kindred_rs::pool_cache::SRC_NEIGHBOUR != 0 {
        parts.push("neighbours");
    }
    parts.join("+")
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("serve");

    if cmd == "build-search" {
        // Rebuilds the searchable snapshot from the mirror. Never touches the mirror's
        // own file and never runs in the request path: the server only reads what this
        // writes, and `--out` defaults beside the index cache.
        // `--out` is this subcommand's own flag, so it is lifted out before the config
        // parser sees the rest: `Config::from_args` refuses what it does not know, which
        // is right, and would otherwise refuse this.
        let mut rest: Vec<String> = Vec::new();
        let mut out: Option<std::path::PathBuf> = None;
        let mut i = 1;
        while i < args.len() {
            if args[i] == "--out" {
                out = args.get(i + 1).map(std::path::PathBuf::from);
                i += 2;
            } else {
                rest.push(args[i].clone());
                i += 1;
            }
        }
        let cfg = kindred_rs::config::Config::from_args(&rest)?;
        let out = out.unwrap_or_else(|| cfg.search_db.clone());
        let corpus = kindred_rs::corpus::Corpus::open(&cfg.corpus, 2)?;
        let report = kindred_rs::search_db::build(&corpus, &out)?;
        println!(
            "search db: {} works, {} tag rows, {:.0} MB in {} ms \
             (works {} ms, tags {} ms, index {} ms)",
            report.works,
            report.tags,
            report.bytes as f64 / 1_048_576.0,
            report.total_ms,
            report.works_ms,
            report.tags_ms,
            report.index_ms
        );
        println!("written: {}", report.path.display());
        return Ok(());
    }

    if cmd == "build-lists" {
        // The landing page's shelves (ROADMAP R4). Every query here is a full pass over
        // `works` or `work_tags`, which is why it is a build subcommand and not a request:
        // the page reads the JSON it writes, and each pick carries the sentence it will
        // print with the number in it.
        let mut rest: Vec<String> = Vec::new();
        let mut out: Option<std::path::PathBuf> = None;
        let mut per: usize = 8;
        let mut i = 1;
        while i < args.len() {
            match args[i].as_str() {
                "--out" => {
                    out = args.get(i + 1).map(std::path::PathBuf::from);
                    i += 2;
                }
                "--per-shelf" => {
                    per = args
                        .get(i + 1)
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(8)
                        .max(3);
                    i += 2;
                }
                other => {
                    rest.push(other.to_string());
                    i += 1;
                }
            }
        }
        let cfg = kindred_rs::config::Config::from_args(&rest)?;
        let out = out.unwrap_or_else(|| cfg.lists.clone());
        // From the search snapshot, never the mirror: see lists::build's note on the
        // 25-minute scan this replaced.
        let started = std::time::Instant::now();
        let lists = kindred_rs::lists::build(&cfg.search_db, per)?;
        kindred_rs::lists::write(&lists, &out)?;
        println!(
            "lists: {} picks over {} shelves ({}), written to {} in {} ms",
            lists.picks.len(),
            {
                let mut names: Vec<&str> = lists.picks.iter().map(|p| p.shelf.as_str()).collect();
                names.sort_unstable();
                names.dedup();
                names.len()
            },
            lists.mirror,
            out.display(),
            started.elapsed().as_millis()
        );
        for pick in lists.picks.iter().take(4) {
            println!("  {}  {}", pick.id, pick.reason);
        }
        return Ok(());
    }

    if cmd == "build-sitemap" {
        // The sitemap is a build artefact: it lists the paths SPEC §6d declares
        // indexable, and it is regenerated whenever the mirror moves so its `lastmod`
        // names the snapshot. It is written beside the web root because the server
        // serves it as a static file and must never build it in a request.
        let mut rest: Vec<String> = Vec::new();
        let mut out: Option<std::path::PathBuf> = None;
        let mut base: Option<String> = None;
        let mut i = 1;
        while i < args.len() {
            match args[i].as_str() {
                "--out" => {
                    out = args.get(i + 1).map(std::path::PathBuf::from);
                    i += 2;
                }
                "--base" => {
                    base = args.get(i + 1).cloned();
                    i += 2;
                }
                other => {
                    rest.push(other.to_string());
                    i += 1;
                }
            }
        }
        let cfg = kindred_rs::config::Config::from_args(&rest)?;
        let out = out.unwrap_or_else(|| cfg.web_dir.join("sitemap.xml"));
        let base = base.unwrap_or_else(|| cfg.public_base.clone());
        // The snapshot's name comes from the index cache the server is already using, not
        // from a COUNT(*) over the mirror: same fact, 4 m 29 s cheaper. A stale cache
        // names a stale snapshot, which is true of the sitemap as well.
        let version = std::fs::read(&cfg.cache_file)
            .ok()
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .map(|v| {
                // `max_updated` + `total_works`, not the cached `mirror_version`: a cache
                // written before the ISO change stores a string the current format would
                // not produce, and the two facts are what the format is made of.
                let max_updated = v
                    .get("max_updated")
                    .and_then(|m| m.as_str())
                    .unwrap_or("unknown");
                let count = v.get("total_works").and_then(|c| c.as_u64()).unwrap_or(0);
                let date = kindred_rs::model::iso_date(max_updated)
                    .unwrap_or_else(|| max_updated.replace(' ', "-"));
                format!("{date}@{count}")
            })
            .unwrap_or_else(|| {
                kindred_rs::corpus::Corpus::open(&cfg.corpus, 2)
                    .and_then(|c| c.version_string())
                    .unwrap_or_else(|_| "unknown".to_string())
            });
        let n = kindred_rs::sitemap::build(&version, &base, &out)?;
        println!("sitemap: {n} urls under {base}, written to {}", out.display());
        return Ok(());
    }

    if cmd == "build-profile" {
        // SPEC §6a F5: the owner's taste profile, built from the owner's own reading list.
        // Titles are matched into the mirror; a work that does not match is not counted, and
        // `offered` vs `works` prints the shortfall.
        let mut rest: Vec<String> = Vec::new();
        let mut out: Option<std::path::PathBuf> = None;
        let mut name: Option<String> = None;
        let mut files: Vec<std::path::PathBuf> = Vec::new();
        let mut i = 1;
        while i < args.len() {
            match args[i].as_str() {
                "--out" => {
                    out = args.get(i + 1).map(std::path::PathBuf::from);
                    i += 2;
                }
                "--name" => {
                    name = args.get(i + 1).cloned();
                    i += 2;
                }
                "--from" => {
                    if let Some(f) = args.get(i + 1) {
                        files.push(std::path::PathBuf::from(f));
                    }
                    i += 2;
                }
                other => {
                    rest.push(other.to_string());
                    i += 1;
                }
            }
        }
        let cfg = kindred_rs::config::Config::from_args(&rest)?;
        if files.is_empty() {
            anyhow::bail!("build-profile needs at least one --from <reading-list file>");
        }
        let out = out.unwrap_or_else(kindred_rs::profile::default_path);
        let name = name
            .or_else(|| std::env::var("KINDRED_OWNER").ok())
            .unwrap_or_else(|| "owner".to_string());
        let corpus = kindred_rs::corpus::Corpus::open(&cfg.corpus, 2)?;
        let sources: Vec<(std::path::PathBuf, kindred_rs::profile::Source)> = files
            .into_iter()
            .map(|f| {
                let kind = kindred_rs::profile::source_kind(&f);
                (f, kind)
            })
            .collect();
        let t0 = std::time::Instant::now();
        let profile = kindred_rs::profile::build(&corpus, &name, &sources)?;
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&out, serde_json::to_vec_pretty(&profile)?)?;
        println!(
            "profile {}: {} works matched from {} offered, {} tags ({} evidenced), mirror {}, written to {} in {:.1} s",
            profile.profile,
            profile.works,
            profile.offered,
            profile.tags.len(),
            profile.evidenced_tags(),
            profile.mirror,
            out.display(),
            t0.elapsed().as_secs_f64()
        );
        if let Some(why) = profile.refusal() {
            println!("  BELOW THE SPEC 6a GATE: {why}");
        }
        return Ok(());
    }

    if cmd == "build-tag-graph" {
        // ROADMAP P2: fold 7.75M co-occurrence rows into a per-tag top-N so a cold pool build
        // never reads them again. Measured before this existed: 2.2 s per seed tag, and the
        // cost is page cache — the same query is 0.01 s warm, which is why the answer has to be
        // computed once rather than asked for every time.
        let mut rest: Vec<String> = Vec::new();
        let mut out: Option<std::path::PathBuf> = None;
        let mut top: u32 = 64;
        let mut min_df: u32 = 100;
        let mut i = 1;
        while i < args.len() {
            match args[i].as_str() {
                "--out" => {
                    out = args.get(i + 1).map(std::path::PathBuf::from);
                    i += 2;
                }
                "--top" => {
                    top = args.get(i + 1).and_then(|v| v.parse().ok()).unwrap_or(top);
                    i += 2;
                }
                "--min-df" => {
                    min_df = args.get(i + 1).and_then(|v| v.parse().ok()).unwrap_or(min_df);
                    i += 2;
                }
                other => {
                    rest.push(other.to_string());
                    i += 1;
                }
            }
        }
        let cfg = kindred_rs::config::Config::from_args(&rest)?;
        let out = out.unwrap_or_else(|| cfg.tag_graph.clone());
        let t0 = std::time::Instant::now();
        let corpus = kindred_rs::corpus::Corpus::open(&cfg.corpus, 8)?;
        let index = kindred_rs::index::Index::load(&corpus, &cfg)?;
        let graph = kindred_rs::taggraph::build_from_corpus(&corpus, &index, top, min_df)?;
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&out, graph.to_bytes())?;
        let bytes = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
        println!(
            "tag graph: {} tags, top {} each, min df {}, {} bytes written to {} in {:.1} s",
            graph.tags(),
            graph.top(),
            min_df,
            bytes,
            out.display(),
            t0.elapsed().as_secs_f64()
        );
        return Ok(());
    }

    if cmd == "build-fandom-edges" {
        // ROADMAP A7: roll the freeform-tag layer up to a fandom-level verdict. 2,716 fandoms
        // by ~1,500 head freeforms is a build-time quantity; the page reads the sidecar.
        let mut rest: Vec<String> = Vec::new();
        let mut out: Option<std::path::PathBuf> = None;
        let mut i = 1;
        while i < args.len() {
            match args[i].as_str() {
                "--out" => {
                    out = args.get(i + 1).map(std::path::PathBuf::from);
                    i += 2;
                }
                other => {
                    rest.push(other.to_string());
                    i += 1;
                }
            }
        }
        let cfg = kindred_rs::config::Config::from_args(&rest)?;
        let out = out.unwrap_or_else(kindred_rs::fandoms::default_path);
        let t0 = std::time::Instant::now();
        let edges = kindred_rs::fandoms::build(&cfg.search_db)?;
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&out, serde_json::to_vec(&edges)?)?;
        println!(
            "fandom edges: {} fandoms over {} head freeforms, mirror {}, written to {} in {:.1} s",
            edges.fandoms.len(),
            edges.features,
            edges.mirror,
            out.display(),
            t0.elapsed().as_secs_f64()
        );
        return Ok(());
    }

    if cmd == "arena-parity" {
        // W6's hard gate: replay the recorded comparisons and refuse to go further
        // if the ratings do not reproduce. Takes an explicit DB path because this
        // must be a COPY, never the live file.
        let db = flag_value(&args, "--db")
            .ok_or_else(|| anyhow::anyhow!("arena-parity needs --db <path to a state DB copy>"))?;
        let tol = flag_value(&args, "--tol")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0.01);
        let path = std::path::PathBuf::from(db);
        let folds: usize = flag_value(&args, "--folds")
            .and_then(|v| v.parse().ok())
            .unwrap_or(1);
        let p = kindred_rs::arena_replay::compare_with(&path, tol, folds)?;
        println!(
            "arena parity: {} works compared · max |dmu| {:.6} · max |dphi| {:.6} (tolerance {tol})",
            p.compared, p.max_dmu, p.max_dphi
        );
        if !p.replay_only.is_empty() {
            println!("  replayed but not stored: {:?}", p.replay_only);
        }
        if !p.stored_only.is_empty() {
            println!("  stored but not replayed: {:?}", p.stored_only);
        }
        for d in &p.rows {
            println!(
                "  {:>9}  mu {:>10.4} vs {:>10.4} ({:+.4})   phi {:>8.3} vs {:>8.3} ({:+.3})",
                d.work,
                d.mu_new,
                d.mu_stored,
                d.mu_new - d.mu_stored,
                d.phi_new,
                d.phi_stored,
                d.phi_new - d.phi_stored
            );
        }
        if p.passes(tol) {
            println!("PARITY OK — the Rust maths reproduces every stored rating within {tol}");
        } else {
            println!("PARITY FAILED — do not enable writes");
        }
        std::process::exit(if p.passes(tol) { 0 } else { 1 });
    }

    if cmd == "eval" || cmd == "promote" {
        // `promote` is `eval` with the decision as the exit code; both print the
        // interval, because a promotion without one is a coin toss with a changelog.
        std::process::exit(run_eval(&args)?);
    }

    if cmd == "--version" || cmd == "version" {
        println!("kindred-rs {} ({})", env!("CARGO_PKG_VERSION"), build_rev());
        return Ok(());
    }

    let cfg = Config::from_args(&args)?;

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,kindred_rs=info".into()),
        )
        .json()
        .init();

    if cfg.preflight {
        return preflight(cfg);
    }

    let corpus = Arc::new(Corpus::open(&cfg.corpus, cfg.pool_connections)?);

    // Both optional: a missing state DB or catalogue disables the pages that
    // read them, and the rest of the server is unaffected.
    let state_db = match cfg.state_db.as_ref() {
        Some(path) => match kindred_rs::state_db::StateDb::open(path) {
            Ok(db) => {
                tracing::info!(path = %path.display(), "state database opened read-only");
                Some(Arc::new(db))
            }
            Err(e) => {
                tracing::warn!(error = %e, "state database unavailable; arena pages degrade");
                None
            }
        },
        None => None,
    };
    let catalog = match cfg.catalog.as_ref() {
        Some(path) => match kindred_rs::catalog::Catalog::load(path) {
            Ok(cat) => {
                tracing::info!(
                    media = cat.media.len(),
                    fandoms = cat.fandoms,
                    "harvest catalogue loaded"
                );
                Some(Arc::new(cat))
            }
            Err(e) => {
                tracing::warn!(error = %e, "catalogue unavailable; /media degrades");
                None
            }
        },
        None => None,
    };
    let lists = kindred_rs::lists::load(&cfg.lists);
    if let Some(l) = &lists {
        tracing::info!(
            path = %cfg.lists.display(),
            picks = l.picks.len(),
            built_at = %l.built_at,
            "lists sidecar loaded"
        );
    } else {
        tracing::info!(
            path = %cfg.lists.display(),
            "no lists sidecar; the landing page will use the index order"
        );
    }
    let fandom_edges = match kindred_rs::fandoms::Edges::load(&cfg.fandom_edges) {
        Ok(e) => {
            tracing::info!(
                path = %cfg.fandom_edges.display(),
                fandoms = e.fandoms.len(),
                features = e.features,
                "fandom-edges sidecar loaded"
            );
            Some(Arc::new(e))
        }
        Err(e) => {
            tracing::info!(
                path = %cfg.fandom_edges.display(),
                why = %e,
                "no fandom-edges sidecar; /neighbours shows the co-occurrence half only"
            );
            None
        }
    };
    let owner_profile = match kindred_rs::profile::OwnerProfile::load(&cfg.profile) {
        Ok(p) => {
            tracing::info!(
                path = %cfg.profile.display(),
                profile = %p.profile,
                tags = p.tags.len(),
                evidenced = p.evidenced_tags(),
                works = p.works,
                clears_gate = p.clears_gate(),
                "owner profile loaded"
            );
            Some(Arc::new(p))
        }
        Err(e) => {
            tracing::info!(
                path = %cfg.profile.display(),
                why = %e,
                "no owner profile; gravity cannot apply and every response will say so"
            );
            None
        }
    };
    if let Some(p) = owner_profile.as_deref() {
        if let Some(why) = p.refusal() {
            tracing::warn!(why = %why, gravity_env = cfg.gravity, "owner profile below the SPEC 6a gate; gravity is forced to 0");
        }
    }
    let tag_graph =
        kindred_rs::taggraph::open(&cfg.search_db, &cfg.tag_graph).map(Arc::new);
    // The semantic axis is optional in a way the others are not: a sidecar built from a
    // different mirror must not be used at all, because the ids still resolve and the vectors
    // would score confidently against the wrong works. The stamp check happens once the index
    // is loaded (below); here we only refuse a file that does not parse.
    let embed = match kindred_rs::embed::Embedding::open(&cfg.embeddings) {
        Ok(Some(e)) => {
            tracing::info!(
                path = %cfg.embeddings.display(),
                dims = e.dims,
                works = e.works(),
                tags = e.tags(),
                stamp = %e.stamp,
                weight = cfg.embed_weight,
                "embeddings loaded"
            );
            Some(Arc::new(e))
        }
        Ok(None) => {
            tracing::warn!(
                path = %cfg.embeddings.display(),
                "no embeddings sidecar; the semantic axis is off and every ranking says so"
            );
            None
        }
        Err(e) => {
            tracing::error!(
                path = %cfg.embeddings.display(),
                why = %e,
                "embeddings sidecar rejected; the semantic axis is off"
            );
            None
        }
    };
    let state = Arc::new(kindred_rs::AppState {
        corpus: corpus.clone(),
        lists: lists.map(Arc::new),
        fandom_edges,
        owner_profile,
        tag_graph,
        embed,
        index: RwLock::new(None),
        ready: AtomicBool::new(false),
        started: Instant::now(),
        version: build_rev(),
        limiter: kindred_rs::RateLimiter::new(cfg.rate_hour, cfg.rate_day)
            .with_page_limits(cfg.rate_page_hour, cfg.rate_page_day),
        state_db,
        catalog,
        assoc: Arc::new(kindred_rs::state::Assoc::new()),
        pool_cache: Arc::new(kindred_rs::pool_cache::PoolCache::new()),
        self_test: Arc::new(RwLock::new(kindred_rs::state::SelfTest::default())),
        reloading: std::sync::atomic::AtomicBool::new(false),
        reloads: std::sync::atomic::AtomicU64::new(0),
        last_reload_ms: std::sync::atomic::AtomicU64::new(0),
        cfg: cfg.clone(),
    });

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    runtime.block_on(async move {
        // Load the corpus-wide artefacts once, off the request path. Until this
        // finishes /api/v1/health answers 503, so a load balancer never sends a
        // reader to a server that cannot answer yet.
        // The mirror watcher starts before the first load finishes and waits for
        // readiness itself, so there is no ordering between "the index is up" and
        // "something is watching the file".
        {
            let watcher_state = state.clone();
            tokio::spawn(async move {
                while !watcher_state
                    .ready
                    .load(std::sync::atomic::Ordering::Relaxed)
                {
                    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                }
                kindred_rs::reload::watch(watcher_state).await;
            });
        }

        let loader_state = state.clone();
        tokio::task::spawn_blocking(move || {
            let corpus = loader_state.corpus.clone();
            let cfg = loader_state.cfg.clone();
            match Index::load(&corpus, &cfg) {
                Ok(idx) => {
                    tracing::info!(
                        works = idx.total_works,
                        tags = idx.total_tags,
                        interactions = idx.interactions,
                        fandoms = idx.fandoms.len(),
                        mirror = %idx.mirror_version,
                        "index loaded"
                    );
                    let idx = Arc::new(idx);
                    // Coverage, not a refusal: a vector is keyed by a work id that AO3 never
                    // reuses, so an older sidecar is a slightly stale description of the same
                    // work, and a partial one simply leaves works without the component. Both
                    // are worth naming once at boot, and neither is worth going dark over.
                    if let Some(e) = loader_state.embed.as_ref() {
                        let covered = e.works() as u64;
                        if covered < idx.total_works {
                            tracing::warn!(
                                stamp = %e.stamp,
                                sidecar_works = covered,
                                live_works = idx.total_works,
                                missing = idx.total_works - covered,
                                "embeddings cover only part of the mirror; the works without a \
                                 vector are ranked on the other signals alone"
                            );
                        }
                    }
                    if let Ok(mut slot) = loader_state.index.write() {
                        *slot = Some(idx.clone());
                    }
                    // Warm the request path before declaring readiness: the
                    // first recommendation on a cold page cache took 45 s on
                    // this disk. Ready must mean "can answer", not "loaded".
                    if let Some(seed) = idx.top_works(1).first().map(|w| w.id) {
                        let eng = engine::Engine::new(corpus.clone(), idx);
                        match eng.recommend(
                            seed,
                            &engine::RecReq::new(5, 400, cfg.tune.clone()),
                        ) {
                            Ok(r) => {
                                tracing::info!(
                                    seed,
                                    items = r.items.len(),
                                    took_ms = r.meta.took_ms,
                                    "recommendation path warmed"
                                );
                                // The result of that recommendation IS the self-test:
                                // the same call, recorded instead of discarded, so
                                // health can report a latency a reader would recognise.
                                if let Ok(mut slot) = loader_state.self_test.write() {
                                    *slot = kindred_rs::state::SelfTest {
                                        seed,
                                        items: r.items.len(),
                                        took_ms: r.meta.took_ms,
                                        ok: !r.items.is_empty(),
                                    };
                                }
                            }
                            Err(e) => {
                                tracing::warn!(error = %e, "warm-up recommendation failed");
                                if let Ok(mut slot) = loader_state.self_test.write() {
                                    *slot = kindred_rs::state::SelfTest {
                                        seed,
                                        items: 0,
                                        took_ms: 0,
                                        ok: false,
                                    };
                                }
                            }
                        }
                    }
                    loader_state.ready.store(true, Ordering::SeqCst);
                }
                Err(e) => {
                    tracing::error!(error = %e, "index load failed; health stays 503");
                }
            }
        });

        let app = api::router(state.clone());

        // Warm what reads the mirror in bulk, once the index is up. /stats scans 583 MB of
        // snapshot for its histograms: 162.9 s on the first request after a restart, 3.7 ms
        // cached. A reader should never be the one who pays for it.
        {
            let warm_state = state.clone();
            tokio::spawn(async move {
                for _ in 0..120 {
                    if warm_state.index().is_some() {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                }
                let started = std::time::Instant::now();
                let state_for_warm = warm_state.clone();
                match tokio::task::spawn_blocking(move || {
                    kindred_rs::pages_extra::warm_stats(&state_for_warm)
                })
                .await
                {
                    Ok(()) => tracing::info!(
                        ms = started.elapsed().as_millis() as u64,
                        "warmed stats"
                    ),
                    Err(e) => tracing::warn!(why = %e, "warming stats failed"),
                }
            });
        }

        let addr: std::net::SocketAddr = cfg.listen.parse()?;
        let listener = tokio::net::TcpListener::bind(addr).await?;
        // Log the address the socket actually got, not the one that was asked for: with
        // `--listen 127.0.0.1:0` the kernel picks the port, and a caller that has to guess
        // afterwards is a caller that will collide with whatever else is on the host.
        let bound = listener.local_addr().unwrap_or(addr);
        tracing::info!(addr = %bound, version = build_rev(), "kindred-rs listening");

        axum::serve(listener, app)
            .with_graceful_shutdown(shutdown_signal())
            .await?;
        Ok::<(), anyhow::Error>(())
    })?;

    Ok(())
}

fn preflight(cfg: Config) -> anyhow::Result<()> {
    println!(
        "corpus: {} ({} bytes)",
        cfg.corpus.display(),
        std::fs::metadata(&cfg.corpus).map(|m| m.len()).unwrap_or(0)
    );
    println!("listen: {}", cfg.listen);
    println!("mode: {}", cfg.mode);
    println!("web_dir: {}", cfg.web_dir.display());
    println!(
        "max_results: {} pool_cap: {} evidence_limit: {}",
        cfg.max_results, cfg.pool_cap, cfg.evidence_limit
    );

    let corpus = Arc::new(Corpus::open(&cfg.corpus, 1)?);
    let idx = Arc::new(Index::load(&corpus, &cfg)?);
    println!(
        "index: {} works, {} tags, {} interactions, mirror {}",
        idx.total_works, idx.total_tags, idx.interactions, idx.mirror_version
    );
    let seed = idx
        .top_works(1)
        .first()
        .map(|w| w.id)
        .ok_or_else(|| anyhow::anyhow!("the corpus holds no works"))?;
    let eng = engine::Engine::new(corpus.clone(), idx);
    let res = eng.recommend(
        seed,
        &engine::RecReq::new(5, 200, cfg.tune.clone()),
    )?;
    println!(
        "recommend: seed={} items={} degraded={:?} took_ms={}",
        seed,
        res.items.len(),
        res.meta.degraded,
        res.meta.took_ms
    );
    if res.items.is_empty() {
        anyhow::bail!("recommend returned no items for the most-kudosed work");
    }
    println!("preflight OK");
    Ok(())
}

fn build_rev() -> &'static str {
    option_env!("KINDRED_BUILD_REV").unwrap_or(env!("CARGO_PKG_VERSION"))
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = term => {},
    }
}
