use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Instant;

use kindred_rs::{api, engine, Config, Corpus, Index};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("serve");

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
    let state = Arc::new(kindred_rs::AppState {
        corpus: corpus.clone(),
        index: RwLock::new(None),
        ready: AtomicBool::new(false),
        started: Instant::now(),
        version: build_rev(),
        limiter: kindred_rs::RateLimiter::new(cfg.rate_hour, cfg.rate_day),
        state_db,
        catalog,
        assoc: Arc::new(kindred_rs::state::Assoc::new()),
        pool_cache: Arc::new(kindred_rs::pool_cache::PoolCache::new()),
        cfg: cfg.clone(),
    });

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    runtime.block_on(async move {
        // Load the corpus-wide artefacts once, off the request path. Until this
        // finishes /api/v1/health answers 503, so a load balancer never sends a
        // reader to a server that cannot answer yet.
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
                            Ok(r) => tracing::info!(
                                seed,
                                items = r.items.len(),
                                took_ms = r.meta.took_ms,
                                "recommendation path warmed"
                            ),
                            Err(e) => tracing::warn!(error = %e, "warm-up recommendation failed"),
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
        let addr: std::net::SocketAddr = cfg.listen.parse()?;
        let listener = tokio::net::TcpListener::bind(addr).await?;
        tracing::info!(%addr, version = build_rev(), "kindred-rs listening");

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
