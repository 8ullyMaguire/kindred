use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct Config {
    pub corpus: PathBuf,
    pub listen: String,
    pub web_dir: PathBuf,
    pub mode: String,
    pub rate_hour: u32,
    pub rate_day: u32,
    /// The budget for the HTML surfaces that build pools (`/recommend`, `/works/{id}`).
    /// Separate from the API budget on purpose: a reader clicking through twenty
    /// recommendations is normal, and the API's 120/hour would stop them in six minutes.
    /// The public origin, used for canonical URLs and the sitemap. From config, not from
    /// the Host header: a proxy can rewrite a header, and a canonical that points at a
    /// mirror the site did not choose is worse than none.
    pub public_base: String,
    /// Profiles disabled by `KINDRED_ALGO_KILL` (comma separated). A kill switch that
    /// silently accepts a typo kills nothing, so an unknown name is a startup error.
    pub algo_kill: Vec<String>,
    /// How long a work page waits for its recommendation before serving the work alone.
    /// Measured: 40-120 s cold on this host, >240 s while a 1.9 GB copy is running.
    pub work_deadline_secs: u64,
    pub rate_page_hour: u32,
    pub rate_page_day: u32,
    pub max_results: u32,
    pub pool_cap: u32,
    pub evidence_limit: u32,
    pub tune: String,
    pub secret: String,
    pub debug: bool,
    pub preflight: bool,
    pub pool_connections: usize,
    /// Where the serialized index cache lives. A full rebuild scans 1.9 GB of
    /// mirror; the cache makes a restart seconds instead of minutes.
    pub cache_file: PathBuf,
    /// The Go build's state database. Read-only; `None` disables the pages that
    /// need it rather than failing the server.
    pub state_db: Option<PathBuf>,
    /// AO3's media taxonomy (harvest-catalogue.json). `None` disables /media.
    pub catalog: Option<PathBuf>,
    /// The searchable snapshot built by `build-search`. When it is missing, /search says
    /// so and falls back to the index's substring scan rather than pretending.
    pub search_db: PathBuf,
    /// The landing page's shelves, precomputed by `build-lists` (ROADMAP R4).
    pub lists: PathBuf,
    /// Fandom-level verdicts over the freeform vocabulary, precomputed by
    /// `build-fandom-edges` (ROADMAP A7).
    pub fandom_edges: PathBuf,
    /// Neighbour sidecar built by `build-tag-graph` (ROADMAP P2).
    pub tag_graph: PathBuf,
    /// The owner's taste profile, built by `build-profile` (SPEC §6a, ROADMAP F5).
    pub profile: PathBuf,
    /// How hard discovery leans toward that profile, in 0..=0.30 (SPEC §6a, F2). A value
    /// above the cap is a startup ERROR rather than a silent clamp: an operator who sets 0.5
    /// believes the site leans 0.5, and a site that silently leans 0.3 while saying otherwise
    /// is the dishonesty the cap exists to prevent.
    pub gravity: f64,
    /// Tags this instance ranks down by default, `name=weight,...`. Same mechanism as `&floor=`
    /// on a request; data, so softening a tag never needs a rebuild.
    pub soft_floors: String,
    /// `soft_floors` parsed once at validate(); the request path only reads this.
    pub parsed_floors: Vec<crate::floor::SoftFloor>,
    /// Precomputed text embeddings (`kindred-embed`). Absent means every surface says so.
    pub embeddings: PathBuf,
    /// How hard the ranking leans on the embedding cosine, 0..=MAX_EMBED.
    pub embed_weight: f64,
}

impl Config {
    pub fn from_args(args: &[String]) -> anyhow::Result<Self> {
        let mut cfg = Self {
            corpus: std::env::var("KINDRED_CORPUS")
                .map(PathBuf::from)
                .unwrap_or_else(|_| PathBuf::from("/home/alvaro/kindling-data/ao3_metadata.db")),
            listen: std::env::var("KINDRED_LISTEN").unwrap_or_else(|_| "127.0.0.1:8030".into()),
            web_dir: std::env::var("KINDRED_WEB_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|_| PathBuf::from("web/dist")),
            mode: std::env::var("KINDRED_MODE").unwrap_or_else(|_| "full".into()),
            rate_hour: env_u32("KINDRED_RATE_HOUR", 120)?,
            rate_day: env_u32("KINDRED_RATE_DAY", 1200)?,
            algo_kill: std::env::var("KINDRED_ALGO_KILL")
                .ok()
                .map(|v| {
                    v.split(',')
                        .map(|x| x.trim().to_string())
                        .filter(|x| !x.is_empty())
                        .collect()
                })
                .unwrap_or_default(),
            public_base: std::env::var("KINDRED_PUBLIC_BASE")
                .unwrap_or_else(|_| "https://kindred.polarisocial.xyz".into()),
            work_deadline_secs: env_u32("KINDRED_WORK_DEADLINE_SECS", 25)? as u64,
            rate_page_hour: env_u32("KINDRED_PAGE_RATE_HOUR", 1200)?,
            rate_page_day: env_u32("KINDRED_PAGE_RATE_DAY", 20000)?,
            max_results: env_u32("KINDRED_MAX_RESULTS", 50)?,
            pool_cap: env_u32("KINDRED_POOL_CAP", 1200)?,
            evidence_limit: env_u32("KINDRED_EVIDENCE_LIMIT", 4000)?,
            tune: std::env::var("KINDRED_TUNE").unwrap_or_else(|_| "full".into()),
            secret: std::env::var("KINDRED_SECRET").unwrap_or_default(),
            debug: std::env::var("KINDRED_DEBUG").map(|v| v == "1" || v == "true").unwrap_or(false),
            preflight: false,
            pool_connections: 2,
            cache_file: std::env::var("KINDRED_CACHE").map(PathBuf::from).unwrap_or_else(|_| {
                let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
                PathBuf::from(home).join(".cache/kindred-rs/index-v1.json")
            }),
            state_db: env_path("KINDRED_STATE_DB").or_else(|| {
                let p = PathBuf::from("/var/lib/kindred/kindred.db");
                if p.is_file() { Some(p) } else { None }
            }),
            search_db: env_path("KINDRED_SEARCH_DB")
                .unwrap_or_else(crate::search_db::default_path),
            lists: env_path("KINDRED_LISTS").unwrap_or_else(crate::lists::default_path),
            fandom_edges: env_path("KINDRED_FANDOM_EDGES")
                .unwrap_or_else(crate::fandoms::default_path),
            tag_graph: env_path("KINDRED_TAG_GRAPH")
                .unwrap_or_else(|| {
                    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
                    PathBuf::from(home).join(".cache/kindred-rs/tag-graph.bin")
                }),
            profile: env_path("KINDRED_PROFILE").unwrap_or_else(crate::profile::default_path),
            gravity: std::env::var("KINDRED_GRAVITY")
                .ok()
                .and_then(|v| v.trim().parse::<f64>().ok())
                .unwrap_or(0.12),
            soft_floors: std::env::var("KINDRED_FLOORS").unwrap_or_default(),
            parsed_floors: Vec::new(),
            embeddings: env_path("KINDRED_EMBEDDINGS").unwrap_or_else(|| {
                let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
                PathBuf::from(home).join(".cache/kindred-rs/embeddings.bin")
            }),
            embed_weight: std::env::var("KINDRED_EMBED")
                .ok()
                .and_then(|v| v.trim().parse::<f64>().ok())
                .unwrap_or(crate::embed::DEFAULT_EMBED),
            catalog: env_path("KINDRED_CATALOG").or_else(|| {
                let p = PathBuf::from("/home/alvaro/kindling-data/harvest-catalog.json");
                if p.is_file() { Some(p) } else { None }
            }),
        };

        let mut i = 0;
        while i < args.len() {
            let arg = args[i].as_str();
            let take = |i: &mut usize| -> anyhow::Result<String> {
                *i += 1;
                args.get(*i)
                    .cloned()
                    .ok_or_else(|| anyhow::anyhow!("{arg} needs a value"))
            };
            match arg {
                "serve" | "--preflight" => {
                    if arg == "--preflight" {
                        cfg.preflight = true;
                    }
                }
                "--corpus" => cfg.corpus = PathBuf::from(take(&mut i)?),
                "--listen" => cfg.listen = take(&mut i)?,
                "--search-db" => cfg.search_db = PathBuf::from(take(&mut i)?),
                "--lists" => cfg.lists = PathBuf::from(take(&mut i)?),
                "--fandom-edges" => cfg.fandom_edges = PathBuf::from(take(&mut i)?),
                "--tag-graph" => cfg.tag_graph = PathBuf::from(take(&mut i)?),
                "--profile" => cfg.profile = PathBuf::from(take(&mut i)?),
                "--gravity" => cfg.gravity = take(&mut i)?.parse().unwrap_or(-1.0),
                "--floor" => cfg.soft_floors = take(&mut i)?,
                "--embeddings" => cfg.embeddings = PathBuf::from(take(&mut i)?),
                "--embed" => cfg.embed_weight = take(&mut i)?.parse().unwrap_or(-1.0),
                "--web-dir" => cfg.web_dir = PathBuf::from(take(&mut i)?),
                "--mode" => cfg.mode = take(&mut i)?,
                "--cache" => cfg.cache_file = PathBuf::from(take(&mut i)?),
                "--state-db" => cfg.state_db = Some(PathBuf::from(take(&mut i)?)),
                "--catalog" => cfg.catalog = Some(PathBuf::from(take(&mut i)?)),
                "-h" | "--help" => {
                    println!(
                        "kindred-rs serve [--corpus PATH] [--listen ADDR] [--web-dir DIR]\n\
                         \x20             [--mode full|lite] [--state-db PATH]\n\
                         \x20             [--catalog PATH] [--preflight] [--version]"
                    );
                    std::process::exit(0);
                }
                other if other.starts_with('-') => {
                    anyhow::bail!("unknown flag {other}; see --help")
                }
                _ => {}
            }
            i += 1;
        }

        cfg.validate()?;
        Ok(cfg)
    }

    /// Cross-field validation. Refuse to start on nonsense rather than failing
    /// on the first request: a wrong rate limit is invisible until it matters.
    pub fn validate(&mut self) -> anyhow::Result<()> {
        let mut errors = Vec::new();

        if !self.corpus.is_file() {
            errors.push(format!("corpus {} does not exist or is not a file", self.corpus.display()));
        }
        if self.corpus == PathBuf::from("-") {
            errors.push("corpus must be a path to the mirror, not stdin".into());
        }
        if self.mode != "full" && self.mode != "lite" {
            errors.push(format!("mode must be full or lite, got {:?}", self.mode));
        }
        // Soft floors are parsed at startup for the same reason gravity is capped here: a
        // malformed floor must fail the boot with a name, not shrink quietly to nothing.
        if !self.soft_floors.trim().is_empty() {
            match crate::floor::parse_list(&self.soft_floors) {
                Ok(f) => self.parsed_floors = f,
                Err(e) => errors.push(format!("soft floors: {e}")),
            }
        }
        // SPEC §6a: the cap is enforced here, not in the UI, and it is an ERROR rather than a
        // clamp — an operator who sets 0.5 must not be told "fine" while the site leans 0.30.
        if !(0.0..=crate::profile::MAX_GRAVITY).contains(&self.gravity) {
            errors.push(format!(
                "gravity must be within 0..={} (SPEC §6a caps the owner prior so it stays a lean \
                 and does not become the ranking), got {}",
                crate::profile::MAX_GRAVITY,
                self.gravity
            ));
        }
        // Same shape for the second prior: over the cap the cosine stops being a lean.
        if !(0.0..=crate::embed::MAX_EMBED).contains(&self.embed_weight) {
            errors.push(format!(
                "embed weight must be within 0..={} (above the cap the similarity stops being a \
                 lean and becomes the ranking), got {}",
                crate::embed::MAX_EMBED,
                self.embed_weight
            ));
        }
        for name in &self.algo_kill {
            if crate::tune::budget_ms(name).is_none() {
                errors.push(format!(
                    "KINDRED_ALGO_KILL names {name:?}, which is not a profile; known: {}",
                    crate::tune::algo_names().join(", ")
                ));
            }
        }
        if self.max_results == 0 {
            errors.push("max_results must be > 0".into());
        }
        if self.pool_cap == 0 {
            errors.push("pool_cap must be > 0".into());
        }
        if self.pool_cap > 5000 {
            errors.push(format!("pool_cap {} exceeds 5000; latency is linear in the pool", self.pool_cap));
        }
        if self.max_results > self.pool_cap {
            errors.push(format!(
                "max_results ({}) > pool_cap ({}): a client could request more results than the pool holds",
                self.max_results, self.pool_cap
            ));
        }
        if !self.public_base.starts_with("http") {
            return Err(anyhow::anyhow!(
                "public_base {:?} must be an absolute http(s) origin",
                self.public_base
            ));
        }
        if self.rate_page_hour == 0 || self.rate_page_day == 0 {
            return Err(anyhow::anyhow!(
                "page rate limits must be > 0 (hour {}, day {})",
                self.rate_page_hour,
                self.rate_page_day
            ));
        }
        if self.rate_page_day < self.rate_page_hour {
            return Err(anyhow::anyhow!(
                "page rate_day ({}) < rate_hour ({}): the daily window would expire before the hourly one",
                self.rate_page_day,
                self.rate_page_hour
            ));
        }
        if self.rate_hour == 0 || self.rate_day == 0 {
            errors.push("rate limits must be positive".into());
        }
        if self.rate_day < self.rate_hour {
            errors.push(format!(
                "rate_day ({}) < rate_hour ({}): the daily window would expire before the hourly one",
                self.rate_day, self.rate_hour
            ));
        }
        if self.tune != "full" && self.tune != "lite" && self.tune != "quality" {
            errors.push(format!("unknown tune {:?}; known: full, lite, quality", self.tune));
        }
        if self.listen.parse::<std::net::SocketAddr>().is_err() {
            errors.push(format!("listen {:?} is not host:port", self.listen));
        }
        if self.web_dir.join("index.html").is_file() {
            // good
        } else if !self.preflight {
            errors.push(format!(
                "web_dir {} has no index.html; build the Svelte app first (pnpm -C web build)",
                self.web_dir.display()
            ));
        }
        if self.secret == "dev-only-change-me" {
            errors.push("KINDRED_SECRET is the development placeholder; set a real value".into());
        }
        if self.secret.is_empty() {
            self.secret = random_secret();
        }
        if self.pool_connections == 0 {
            self.pool_connections = 4;
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(anyhow::anyhow!(
                "invalid configuration:\n  - {}",
                errors.join("\n  - ")
            ))
        }
    }
}

fn env_u32(name: &str, default: u32) -> anyhow::Result<u32> {
    match std::env::var(name) {
        Ok(v) => v
            .trim()
            .parse::<u32>()
            .map_err(|_| anyhow::anyhow!("{name}={v:?} is not a non-negative integer")),
        Err(_) => Ok(default),
    }
}

/// No secret literal ever ships. A fresh random value per process is enough
/// because nothing in the port signs or persists a session yet; if a signed
/// cookie arrives, this must become a required configured value.
fn random_secret() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    format!("{:032x}", nanos ^ ((pid as u128) << 64) ^ 0x9e3779b97f4a7c15u128)
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var(name).ok().filter(|v| !v.is_empty()).map(PathBuf::from)
}
