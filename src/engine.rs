use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Instant;

use crate::corpus::Corpus;
use crate::error::{AppError, AppResult};
use crate::index::Index;
use crate::mmr;
use crate::model::*;
use crate::signals;
use crate::tune::Tune;

pub struct Engine {
    pub corpus: Arc<Corpus>,
    pub index: Arc<Index>,
    /// Process-wide pool cache; `None` in tests that want a cold build every time.
    cache: Option<Arc<crate::pool_cache::PoolCache>>,
    /// The owner's taste profile (SPEC §6a), if the sidecar was loaded. `None` means the
    /// prior cannot apply, and the response says why rather than pretending to lean.
    profile: Option<Arc<crate::profile::OwnerProfile>>,
    /// Precomputed tag -> works graph (ROADMAP P2). When present, candidate generation reads
    /// the 505 MB search snapshot instead of grouping 3.99M rows of the 1.9 GB mirror.
    graph: Option<Arc<crate::taggraph::TagGraph>>,
    /// Precomputed text embeddings. `None` means the semantic axis is off for every request and
    /// the meta says so — never a silent zero score.
    embed: Option<Arc<crate::embed::Embedding>>,
}

#[derive(Debug, Clone)]
pub struct RecReq {
    pub n: usize,
    pub pool: usize,
    pub tune: String,
    /// `?algo=` — a named weight profile (see `tune::ALGORITHMS`). `None` keeps
    /// the legacy `tune=` name so every existing caller behaves identically.
    pub algo: Option<String>,
    /// `&w.signal=value` overrides, re-normalised by `Tune::with_overrides`.
    pub overrides: std::collections::BTreeMap<String, f64>,
    /// SPEC §6a owner gravity for THIS request, already resolved by the surface: `Some(0.0)`
    /// means "this surface must not lean" and says so, `None` means "not a surface that
    /// ranks". The engine never reads the environment for this — the policy lives at the edge.
    pub gravity: Option<f64>,
    /// Tags this request ranks down, with a weight each (never hides). Empty means none.
    pub floors: Vec<crate::floor::SoftFloor>,
    /// How hard this request leans on the embedding cosine. `None` means "not a ranking
    /// surface"; `Some(0.0)` means "this surface must not lean" and says so in the meta.
    pub embed: Option<f64>,
    /// Which pool sources this request may use, as a `pool_cache::SRC_*` mask.
    ///
    /// The full union (tags + collab + neighbours) is the right pool for an exploration
    /// surface and an expensive one for a page that shows ten works. Restricting it is a
    /// QUALITY decision, not a performance one, which is why it is a request field with a
    /// default of "all three" rather than a config default nobody measured: `docs/ROADMAP.md`
    /// row R4 carries the pre-registered bound, and `eval --sources` is how it is judged.
    pub sources: u8,
}

impl RecReq {
    pub fn new(n: usize, pool: usize, tune: String) -> Self {
        Self {
            n,
            pool,
            tune,
            algo: None,
            overrides: Default::default(),
            gravity: None,
            sources: crate::pool_cache::SRC_ALL,
            floors: Vec::new(),
            embed: None,
        }
    }

    /// Restrict the pool to a source mask. `SRC_ALL` is the default everywhere, and the mask
    /// is part of the pool cache key, so two requests that differ only by mask cannot share
    /// an entry.
    pub fn with_sources(mut self, mask: u8) -> Self {
        self.sources = mask & crate::pool_cache::SRC_ALL;
        self
    }

    pub fn with_embed(mut self, embed: Option<f64>) -> Self {
        self.embed = embed;
        self
    }

    pub fn with_gravity(mut self, gravity: Option<f64>) -> Self {
        self.gravity = gravity;
        self
    }

    pub fn with_floors(mut self, floors: Vec<crate::floor::SoftFloor>) -> Self {
        self.floors = floors;
        self
    }

    pub fn with_algo(mut self, algo: Option<String>) -> Self {
        self.algo = algo;
        self
    }

    pub fn with_overrides(mut self, overrides: std::collections::BTreeMap<String, f64>) -> Self {
        self.overrides = overrides;
        self
    }
}

impl Engine {
    pub fn new(corpus: Arc<Corpus>, index: Arc<Index>) -> Self {
        Self {
            corpus,
            index,
            cache: None,
            profile: None,
            graph: None,
            embed: None,
        }
    }

    /// Tags for a set of works, from the snapshot when it is present and the mirror otherwise.
    /// Both paths return the same normalised names and kinds — the snapshot stores the raw tag
    /// type exactly as the mirror does, so the two cannot drift in what they display.
    fn tags_of(&self, ids: &[WorkId]) -> AppResult<HashMap<WorkId, Vec<TagRef>>> {
        if let Some(g) = self.graph.as_ref() {
            match g.tags_for_works(ids) {
                Ok(map) => {
                    let mut out: HashMap<WorkId, Vec<TagRef>> = HashMap::with_capacity(map.len());
                    for (work_id, tags) in map {
                        out.insert(
                            work_id,
                            tags.into_iter()
                                .map(|(id, name, kind)| TagRef {
                                    id,
                                    name: crate::model::display_tag_name(&name),
                                    kind: crate::model::classify_tag(&name, &kind).to_string(),
                                })
                                .collect(),
                        );
                    }
                    return Ok(out);
                }
                Err(e) => tracing::warn!(why = %e, "snapshot tags failed; reading the mirror"),
            }
        }
        self.corpus.tags_for_works(ids)
    }

    pub fn with_graph(mut self, graph: Option<Arc<crate::taggraph::TagGraph>>) -> Self {
        self.graph = graph;
        self
    }

    pub fn with_embeddings(mut self, embed: Option<Arc<crate::embed::Embedding>>) -> Self {
        self.embed = embed;
        self
    }

    /// Attach the process-wide pool cache. Without it every call rebuilds the
    /// pool, which is correct but pays for the same queries on every algorithm.
    pub fn with_cache(mut self, cache: std::sync::Arc<crate::pool_cache::PoolCache>) -> Self {
        self.cache = Some(cache);
        self
    }

    pub fn profile(&self) -> Option<&Arc<crate::profile::OwnerProfile>> {
        self.profile.as_ref()
    }

    pub fn with_profile(
        mut self,
        profile: Option<std::sync::Arc<crate::profile::OwnerProfile>>,
    ) -> Self {
        self.profile = profile;
        self
    }

    pub fn recommend(&self, seed: WorkId, req: &RecReq) -> AppResult<RecResponse> {
        let t0 = Instant::now();
        let mut tune = Tune::by_name(&req.tune);
        if let Some(algo) = req.algo.as_deref() {
            tune = Tune::by_algo(algo).ok_or_else(|| {
                AppError::BadRequest(format!(
                    "unknown algorithm “{algo}”; known: {}",
                    Tune::algorithm_names().join(", ")
                ))
            })?;
        }
        let tune = tune
            .with_overrides(&req.overrides)
            .map_err(AppError::BadRequest)?;
        tune.validate().map_err(AppError::BadRequest)?;

        let seed_work = self
            .index
            .work(seed)
            .ok_or(AppError::WorkNotFound(seed))?
            .clone();


        let mut phase = Phase::new();
        let seed_tags = self.corpus.tags_for_work(seed)?;
        phase.mark("seed_tags");
        let seed_ids: Vec<TagId> = seed_tags.iter().map(|t| t.id).collect();

        // The rarest seed tags are the ones that identify the work. Taking the
        // heaviest instead (the tag with the most works) returns the archive.
        let mut rarest: Vec<TagId> = seed_ids.clone();
        rarest.retain(|t| self.index.df(*t) >= 2);
        rarest.sort_by_key(|t| (self.index.df(*t), *t));
        rarest.truncate(12);
        if rarest.is_empty() {
            rarest = seed_ids.clone();
        }

        let pool_cap = req.pool.max(req.n).min(5000);
        // The mask is part of the key. Without it a tags-only pool built for a page strip
        // answers a full-surface request from cache and the next reader silently gets a
        // different pool depending on who asked first.
        let pool_key = crate::pool_cache::key(
            seed,
            pool_cap,
            self.index.total_works as usize,
            self.index.corpus_max_id,
        ) ^ (req.sources as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        // A pool costs several corpus queries over up to 1,600 works; ranking it is
        // arithmetic. Cache the pool, never the ranking: that is what makes the
        // second algorithm on the same seed cheap, and what lets two algorithms be
        // compared on identical candidates.
        let cache_hit;
        let pool: std::sync::Arc<crate::pool_cache::PoolData> =
            match self.cache.as_ref().and_then(|c| c.get(pool_key)) {
                Some(hit) => {
                    cache_hit = true;
                    hit
                }
                None => {
                    cache_hit = false;
                    let built = std::sync::Arc::new(self.pool_for(seed, &seed_ids, &rarest, pool_cap, req.sources)?);
                    if let Some(c) = self.cache.as_ref() {
                        c.put(pool_key, std::sync::Arc::clone(&built));
                    }
                    built
                }
            };
        phase.mark(if cache_hit { "pool_cached" } else { "pool_built" });
        let mut degraded: Vec<String> = pool.degraded.clone();
        if seed_work.words == 0 && !degraded.contains(&"length_fit".to_string()) {
            degraded.push("length_fit".into());
        }

        // Weighting is the cheap part, and it is where an algorithm lives.
        // The seed's direction in embedding space: the mean of its tags' vectors. Computed once
        // per request (~12 tags × 384 floats), never per candidate. Computed even at weight 0:
        // the report has to be able to say "the lean is off" instead of blaming the seed's tags
        // for having no vectors, which is what it said when this was skipped.
        let theme: Option<Vec<f32>> = match (req.embed, self.embed.as_deref()) {
            (Some(_), Some(e)) => e.theme(&seed_ids),
            _ => None,
        };
        // How many candidates actually carried a vector. `applied` is decided by this, not by
        // "a theme existed": a lean that touched nothing has not been applied, and saying so is
        // the difference between a measurement and a decoration.
        let mut embed_hits: usize = 0usize;
        // Both leans are validated ONCE here, at the boundary, because `convex_unchecked` in
        // the loop is documented to require exactly that. Config parsing already refuses an
        // out-of-cap value at startup; this is the second boundary (a per-request override).
        for (name, lambda, cap) in [
            ("prior", req.gravity, polaris_candidates::MAX_LAMBDA),
            ("embed", req.embed, crate::embed::MAX_EMBED),
        ] {
            if let Some(l) = lambda {
                if let Err(e) = polaris_candidates::blend::check(l, cap) {
                    tracing::warn!(knob = name, why = %e, "ignoring an out-of-cap blend");
                }
            }
        }
        let mut ranked: Vec<(
            usize,
            f64,
            BTreeMap<String, f64>,
            Vec<Evidence>,
            Option<crate::floor::Applied>,
        )> = Vec::with_capacity(pool.rows.len());
        for (i, row) in pool.rows.iter().enumerate() {
            let mut score = 0.0;
            let mut components: BTreeMap<String, f64> = BTreeMap::new();
            let mut evidence: Vec<Evidence> = Vec::new();
            // Iterate the canonical signal list, not the map: `Evidence.signal` is
            // a &'static str, which is what keeps an evidence row from naming a
            // signal that does not exist.
            for name in crate::tune::SIGNALS {
                let Some(raw) = row.raws.get(*name) else {
                    continue;
                };
                let weight = tune.weight(name);
                if weight > 0.0 {
                    components.insert((*name).to_string(), *raw);
                    evidence.push(Evidence {
                        signal: name,
                        raw: *raw,
                        weight,
                        contribution: raw * weight,
                    });
                    score += raw * weight;
                }
            }
            // SPEC §6a: the prior is a convex blend, not an eighth signal, so `Σw = 1`
            // survives and the cap (0.30) is meaningful. `taste` is 0 for a candidate with no
            // profile tag, which pulls it down by exactly g — a pull, not a filter.
            if let Some(p) = self.profile.as_deref() {
                if let Some(g) = req.gravity {
                    if g > 0.0 {
                        let taste = p.score(&row.tags);
                        // Deliberately NOT added to `components` or `evidence`. The owner's rule
                        // (2026-11-09) is that the prior is applied and never announced, and those
                        // two fields are rendered: an `owner_taste` entry hands a reader the
                        // profile's size, its weight and its effect in one JSON object. The
                        // arithmetic still happens; only the receipt is withheld.
                        let _ = taste;
                        score = polaris_candidates::blend::convex_unchecked(score, taste, g);
                    }
                }
            }
            // The semantic axis, as a second convex blend. Two blends compose: both stay leans,
            // neither can swamp the other, and `Σw = 1` is untouched because this is not an
            // eighth signal. `sim` is clamped at zero: a cosine below zero is anti-similar, and
            // ranking by "least opposite" is not a signal anyone asked for.
            if let (Some(w), Some(th)) = (req.embed, theme.as_ref()) {
                if w > 0.0 {
                    if let Some(v) = self.embed.as_deref().and_then(|e| e.work(row.id)) {
                        let sim = crate::embed::Embedding::dot(th, v).clamp(0.0, 1.0);
                        embed_hits += 1;
                        components.insert("embed".to_string(), sim);
                        evidence.push(Evidence {
                            signal: "embed",
                            raw: sim,
                            weight: w,
                            contribution: sim * w,
                        });
                        score = polaris_candidates::blend::convex_unchecked(score, sim, w);
                    }
                }
            }
            // Soft floors last: they multiply the blended score, so neither the weights nor the
            // prior can undo them, and a work that matches nothing is untouched.
            let mut floor_hit: Option<crate::floor::Applied> = None;
            if !req.floors.is_empty() {
                // The pool row carries tag ids; the floor is a tag name the reader typed, so
                // resolve names here, once per candidate and only when a floor is set.
                let names: Vec<String> = row
                    .tags
                    .iter()
                    .filter_map(|id| {
                        let id: u32 = (*id).try_into().ok()?;
                        self.index.tag_name(id).map(|n| n.to_string())
                    })
                    .collect();
                let (adjusted, applied) = crate::floor::apply_names(&req.floors, &names, score);
                if !applied.is_empty() {
                    floor_hit = Some(applied);
                    score = adjusted;
                }
            }
            ranked.push((i, score, components, evidence, floor_hit));
        }

        // Ranking is by score, then by kudos, then id — a total order, so two runs
        // over the same pool are byte-identical.
        let kudos_of = |i: usize| -> u64 {
            self.index
                .work(pool.rows[i].id)
                .map(|w| w.kudos as u64)
                .unwrap_or(0)
        };
        ranked.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(kudos_of(b.0).cmp(&kudos_of(a.0)))
                .then(pool.rows[a.0].id.cmp(&pool.rows[b.0].id))
        });
        let raw_rank: HashMap<usize, usize> = ranked
            .iter()
            .enumerate()
            .map(|(pos, item)| (item.0, pos))
            .collect();

        let mmr_input: Vec<(usize, f64, (i64, Vec<TagId>))> = ranked
            .iter()
            .map(|(i, score, _, _, _)| {
                (
                    *i,
                    *score,
                    (
                        pool.rows[*i].id,
                        pool.rows[*i]
                            .tags
                            .iter()
                            .map(|t| *t as TagId)
                            .collect::<Vec<TagId>>(),
                    ),
                )
            })
            .collect();
        let embed_mmr = self.embed.clone();
        let picked = mmr::apply(mmr_input, req.n, tune.mmr_lambda, |a, b| {
            // Same topic in different words is what the semantic axis is for; when either work
            // has no vector, tag overlap is still the honest measure.
            match embed_mmr.as_deref().and_then(|e| e.work_sim(a.0, b.0)) {
                Some(sim) => sim.max(mmr::jaccard(&a.1, &b.1)),
                None => mmr::jaccard(&a.1, &b.1),
            }
        });

        let mut rank_pos: HashMap<usize, usize> = HashMap::new();
        for (pos, item) in ranked.iter().enumerate() {
            rank_pos.insert(item.0, pos);
        }

        let picked_ids: Vec<WorkId> = picked.iter().map(|i| pool.rows[*i].id).collect();
        let summaries = match self.graph.as_ref() {
            Some(g) => match g.summaries(&picked_ids) {
                Ok(m) => m,
                Err(e) => {
                    tracing::warn!(why = %e, "snapshot summaries failed; reading the mirror");
                    self.corpus.summaries(&picked_ids)?
                }
            },
            None => self.corpus.summaries(&picked_ids)?,
        };
        // Only the returned works need their full tag records: the pool carries tag
        // ids for MMR, which is all a re-rank needs.
        let tags_by_work = self.tags_of(&picked_ids)?;

        let mut items = Vec::with_capacity(picked.len());
        for idx in picked {
            let row = &pool.rows[idx];
            let Some(work) = self.index.work(row.id) else {
                continue;
            };
            let entry = &ranked[*rank_pos.get(&idx).expect("picked index is in ranked")];
            let card = card_from(
                work,
                tags_by_work.get(&row.id).cloned().unwrap_or_default(),
                summaries.get(&row.id).cloned().flatten(),
            );
            items.push(ScoredItem {
                card,
                score: entry.1,
                components: entry.2.clone(),
                evidence: entry.3.clone(),
                raw_rank: *raw_rank.get(&idx).unwrap_or(&0),
            });
        }

        let seed_card = card_from(
            &seed_work,
            seed_tags,
            self.summary(seed)?,
        );

        // The prior is applied, never announced (owner's rule, 2026-11-09): no response field,
        // no page sentence, no URL knob names it. What is left is an operator-side record, so the
        // mechanism stays auditable without telling a reader it exists.
        if let Some(g) = req.gravity {
            let (applied, tags, works, why): (bool, usize, u32, Option<String>) =
                match self.profile.as_deref() {
                    None => (false, 0, 0, Some("no owner profile loaded".to_string())),
                    Some(p) => match p.refusal() {
                        Some(reason) => (false, p.tags.len(), p.works, Some(reason)),
                        None => (g > 0.0, p.tags.len(), p.works, None),
                    },
                };
            tracing::debug!(
                request_seed = %seed,
                applied,
                weight = if applied { g } else { 0.0 },
                tags,
                works,
                why = why.as_deref().unwrap_or(""),
                "prior applied"
            );
        }

        // How many of the answers were ranked down, and by what. Reported for the same reason
        // gravity is: a knob nobody can see is indistinguishable from a bug.
        let floor_hits = ranked.iter().filter(|r| r.4.is_some()).count();
        let floors_report: Option<serde_json::Value> = if req.floors.is_empty() {
            None
        } else {
            Some(crate::floor::report(
                &req.floors,
                floor_hits,
                ranked.len(),
            ))
        };

        // The semantic axis, reported the same way: used, or why not.
        let embed_report: Option<serde_json::Value> = match req.embed {
            None => None,
            Some(w) => match (self.embed.as_deref(), theme.is_some()) {
                (None, _) => Some(serde_json::json!({
                    "applied": false,
                    "weight": 0.0,
                    "requested": w,
                    "reason": "no embeddings sidecar loaded",
                })),
                (Some(e), false) => Some(serde_json::json!({
                    "applied": false,
                    "weight": 0.0,
                    "requested": w,
                    "dims": e.dims,
                    "works": e.works(),
                    "reason": "the seed's tags have no vectors; nothing to lean with",
                })),
                (Some(e), true) if w <= 0.0 => Some(serde_json::json!({
                    "applied": false,
                    "weight": 0.0,
                    "requested": w,
                    "dims": e.dims,
                    "works": e.works(),
                    "reason": "embed weight is 0 on this request",
                })),
                (Some(e), true) if embed_hits == 0 => Some(serde_json::json!({
                    "applied": false,
                    "weight": 0.0,
                    "requested": w,
                    "dims": e.dims,
                    "works": e.works(),
                    "candidates": pool.rows.len(),
                    "reason": "none of the candidates has a vector",
                })),
                (Some(e), true) => Some(serde_json::json!({
                    "applied": true,
                    "weight": w,
                    "dims": e.dims,
                    "works": e.works(),
                    "tags": e.tags(),
                    "stamp": e.stamp,
                    "hits": embed_hits,
                    "of": pool.rows.len(),
                })),
            },
        };

        let meta = RecMeta {
            tune: tune.name.clone(),
            weights: tune.weights.clone(),
            mirror: self.index.mirror_version.clone(),
            pool: PoolMeta {
                tag_candidates: pool.tag_candidates,
                neighbour_candidates: pool.neighbour_candidates,
                collab_candidates: pool.collab_candidates,
                scored: pool.rows.len(),
                returned: items.len(),
            },
            degraded,
            took_ms: t0.elapsed().as_millis() as u64,
            pool_cached: cache_hit,
            seed,
            floors: floors_report,
            embed: embed_report,
        };

        phase.log(seed, items.len());
        Ok(RecResponse {
            seed: seed_card,
            items,
            meta,
        })
    }


    /// The pool depth the server would use, so an offline run measures the same
    /// candidate set a reader would get.
    pub fn cfg_pool_cap(&self) -> usize {
        800
    }

    /// The candidate pool for a seed, as `(work id, source bitmask)`.
    ///
    /// This exists so the pool's **ceiling** can be measured. `recall@k` is computed from
    /// `recommend()`, whose answer is already the result of a pool it does not expose, so
    /// nothing in the system could answer "was the right work even a candidate?".
    /// `eval --pool-recall` asks exactly that, per held-out bookmark.
    ///
    /// No cache: the caller is a measurement loop, and a cached pool would report the
    /// composition of whichever seed happened to share the cache key.
    pub fn pool_members(&self, seed: WorkId, pool_cap: usize, sources: u8) -> AppResult<Vec<(WorkId, u8)>> {
        let seed_tags = self.corpus.tags_for_work(seed)?;
        let seed_ids: Vec<TagId> = seed_tags.iter().map(|t| t.id).collect();
        let mut rarest: Vec<TagId> = seed_ids.clone();
        rarest.retain(|t| self.index.df(*t) >= 2);
        rarest.sort_by_key(|t| (self.index.df(*t), *t));
        rarest.truncate(12);
        if rarest.is_empty() {
            rarest = seed_ids.clone();
        }
        let data = self.pool_for(seed, &seed_ids, &rarest, pool_cap, sources)?;
        Ok(data.rows.iter().map(|r| (r.id, r.source)).collect())
    }

    /// Build the candidate pool and its raw, unweighted signal values.
    ///
    /// Everything expensive happens here and nothing weight-dependent does: the
    /// signal values are a property of the corpus, so the same pool serves every
    /// algorithm. Normalisation denominators (`max_kudos`, `max_ratio`,
    /// `max_shared`) are computed over this pool, which is why the pool is the
    /// cache unit and not the individual query.
    fn pool_for(
        &self,
        seed: WorkId,
        seed_ids: &[TagId],
        rarest: &[TagId],
        pool_cap: usize,
        sources: u8,
    ) -> AppResult<crate::pool_cache::PoolData> {
        if sources & crate::pool_cache::SRC_ALL == 0 {
            // An empty mask is a caller's bug, not a corpus with nothing in it: answering
            // `items: []` would read as "nothing is similar to this work".
            return Err(AppError::BadRequest(
                "no pool sources requested (tags, collab, neighbours)".into(),
            ));
        }
        let want_tags = sources & crate::pool_cache::SRC_TAG != 0;
        let want_collab = sources & crate::pool_cache::SRC_COLLAB != 0;
        let want_neighbours = sources & crate::pool_cache::SRC_NEIGHBOUR != 0;
        let mut degraded: Vec<String> = vec!["embedding".into(), "als".into()];

        // P2: the pool answers from the 505 MB search snapshot when it is there. The mirror's
        // version groups `work_tags` over a 1.9 GB file whose pages do not survive in a cache
        // shared with everything else on the host; measured 103-171 s cold against 284 ms warm.
        let tag_pool: Vec<(WorkId, u32)> = if !want_tags {
            Vec::new()
        } else {
            match self.graph.as_ref() {
            Some(g) => match g.works_by_tag_ids(rarest, seed, pool_cap) {
                Ok(rows) => rows,
                Err(e) => {
                    tracing::warn!(why = %e, "snapshot pool failed; reading the mirror");
                    self.corpus.pool_by_tags(rarest, seed, pool_cap as u32)?
                }
            },
            None => self.corpus.pool_by_tags(rarest, seed, pool_cap as u32)?,
            }
        };
        // P2: the neighbour votes come from the precomputed graph when it covers the tag. A
        // tag the graph does not carry falls through to the mirror, and the two are merged, so
        // a partial graph costs time rather than changing the answer.
        let neighbour_votes_all: Vec<(u32, u32)> = if !want_neighbours {
            Vec::new()
        } else {
            match self.graph.as_ref() {
            Some(g) => {
                let mut votes: std::collections::HashMap<u32, u32> =
                    std::collections::HashMap::new();
                let mut missing: Vec<u32> = Vec::new();
                for tag in rarest {
                    match g.neighbours(*tag) {
                        Some(list) => {
                            for (other, co) in list {
                                *votes.entry(*other).or_insert(0) += *co;
                            }
                        }
                        None => missing.push(*tag),
                    }
                }
                if !missing.is_empty() {
                    for (other, co) in self.corpus.neighbours(&missing, 25)? {
                        *votes.entry(other).or_insert(0) += co;
                    }
                }
                let mut v: Vec<(u32, u32)> = votes.into_iter().collect();
                v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
                v.truncate(25 * rarest.len().max(1));
                v
            }
            None => self.corpus.neighbours(rarest, 25)?,
            }
        };
        let neighbour_tags: Vec<TagId> = neighbour_votes_all
            .iter()
            .filter(|(t, _)| {
                let df = self.index.df(*t);
                (3..=20_000).contains(&df) && !seed_ids.contains(t)
            })
            .take(20)
            .map(|(t, _)| *t)
            .collect();
        // Same P2 treatment as the first pool, by tag id.
        let neighbour_limit = (pool_cap / 2).max(50);
        let neighbour_pool: Vec<(WorkId, u32)> = if !want_neighbours {
            Vec::new()
        } else {
            match self.graph.as_ref() {
            Some(g) => match g.works_by_tag_ids(&neighbour_tags, seed, neighbour_limit) {
                Ok(rows) => rows,
                Err(e) => {
                    tracing::warn!(why = %e, "snapshot neighbour pool failed; reading the mirror");
                    self.corpus.pool_by_tags(&neighbour_tags, seed, neighbour_limit as u32)?
                }
            },
            None => self.corpus.pool_by_tags(&neighbour_tags, seed, neighbour_limit as u32)?,
            }
        };
        let collab: Vec<(WorkId, u32)> = if !want_collab {
            Vec::new()
        } else {
            match self.graph.as_ref() {
            Some(g) => match g.collab(seed, 400) {
                Ok(rows) => rows,
                Err(e) => {
                    tracing::warn!(why = %e, "snapshot collab failed; reading the mirror");
                    self.corpus.collab_pool(seed, 400)?
                }
            },
            None => self.corpus.collab_pool(seed, 400)?,
            }
        };
        if want_collab && collab.is_empty() {
            degraded.push("collab".into());
        }

        // The union, its per-source budgets and the provenance masks all live in
        // `polaris-candidates::compose` (K3). Three `chain()` calls is where every site gets
        // the per-source accounting wrong — a duplicate that spends another source's
        // allowance, a budget nobody declares, a candidate whose origin is unknowable — and
        // the bitmask is what `eval --pool-recall` reads to say what a source is worth.
        //
        // The budgets mirror the query limits above exactly, so this is a refactor: the lists
        // arrive already truncated to the same numbers.
        // Budgets are the query limits, unclamped: a cheap surface (three works on a card,
        // cap 200) declares the same collab allowance as a full page and the cap truncates.
        // Clamping them here was the first version, and it turned a working surface into a
        // 500 because the crate refused a budget larger than the cap.
        // One declared source is required, or the budget is empty and `compose` has nothing
        // to honour: a request that excludes everything is a caller's bug, named as one.
        let mut budget = polaris_candidates::Budget::new();
        if want_tags {
            budget = budget
                .declare(polaris_candidates::Source::Tags, pool_cap.max(1))
                .map_err(|e| AppError::BadRequest(format!("pool budget: {e}")))?;
        }
        if want_collab {
            budget = budget
                .declare(polaris_candidates::Source::Collab, 400)
                .map_err(|e| AppError::BadRequest(format!("pool budget: {e}")))?;
        }
        if want_neighbours {
            budget = budget
                .declare(polaris_candidates::Source::Neighbours, neighbour_limit.max(1))
                .map_err(|e| AppError::BadRequest(format!("pool budget: {e}")))?;
        }
        let lists = [
            (polaris_candidates::Source::Tags, tag_pool.clone()),
            (polaris_candidates::Source::Collab, collab.clone()),
            (polaris_candidates::Source::Neighbours, neighbour_pool.clone()),
        ];
        let composed = polaris_candidates::compose(seed, &lists, &budget, pool_cap)
            .map_err(|e| AppError::BadRequest(format!("pool composition: {e}")))?;
        let order: Vec<WorkId> = composed.ids();
        let sources: HashMap<WorkId, u8> = composed.order.iter().copied().collect();

        let collab_counts: HashMap<WorkId, u32> = collab.iter().copied().collect();
        let votes: HashMap<TagId, u32> = neighbour_votes_all.iter().copied().collect();

        let tags_by_work = self.tags_of(&order)?;
        let seed_work = self.index.work(seed);

        let mut candidates: Vec<(&WorkLite, Vec<TagId>)> = Vec::with_capacity(order.len());
        for id in &order {
            let Some(w) = self.index.work(*id) else { continue };
            let mut tags: Vec<TagId> = tags_by_work
                .get(id)
                .map(|v| v.iter().map(|r| r.id).collect())
                .unwrap_or_default();
            tags.sort_unstable();
            tags.dedup();
            candidates.push((w, tags));
        }

        let max_kudos = candidates.iter().map(|(w, _)| w.kudos).max().unwrap_or(0);
        let max_ratio = candidates
            .iter()
            .filter(|(w, _)| w.words > 0)
            .map(|(w, _)| w.kudos as f64 / (w.words as f64 / 1000.0))
            .fold(0.0f64, f64::max);
        let max_shared = candidates
            .iter()
            .map(|(w, _)| collab_counts.get(&w.id).copied().unwrap_or(0))
            .max()
            .unwrap_or(0);
        if max_ratio <= 0.0 {
            degraded.push("quality".into());
        }
        let today = today_days();
        let seed_words = seed_work.map(|w| w.words).unwrap_or(0);

        let mut rows = Vec::with_capacity(candidates.len());
        for (w, tags) in &candidates {
            let mut raws: BTreeMap<String, f64> = BTreeMap::new();
            if let Some(v) = signals::tag_overlap(seed_ids, tags, |t| self.index.idf(t)) {
                raws.insert("tag_overlap".into(), v);
            }
            if let Some(v) = signals::neighbourhood(tags, &votes) {
                raws.insert("neighbourhood".into(), v);
            }
            if let Some(v) = signals::collab(collab_counts.get(&w.id).copied().unwrap_or(0), max_shared) {
                raws.insert("collab".into(), v);
            }
            if let Some(v) = signals::popularity(w.kudos, max_kudos) {
                raws.insert("popularity".into(), v);
            }
            if let Some(v) = signals::quality(w.kudos, w.words, max_ratio) {
                raws.insert("quality".into(), v);
            }
            if let Some(v) = w.updated_days.and_then(|d| signals::recency(today - d)) {
                raws.insert("recency".into(), v);
            }
            if let Some(v) = signals::length_fit(w.words, seed_words) {
                raws.insert("length_fit".into(), v);
            }
            rows.push(crate::pool_cache::PoolRow {
                id: w.id,
                tags: tags.iter().map(|t| *t as i64).collect(),
                raws,
                source: sources.get(&w.id).copied().unwrap_or(0),
            });
        }

        Ok(crate::pool_cache::PoolData {
            rows,
            degraded,
            tag_candidates: tag_pool.len(),
            neighbour_candidates: neighbour_pool.len(),
            collab_candidates: collab.len(),
        })
    }

    pub fn card(&self, id: WorkId) -> AppResult<Option<WorkCard>> {
        let Some(work) = self.index.work(id) else {
            return Ok(None);
        };
        let tags = self.corpus.tags_for_work(id)?;
        let summary = self.summary(id)?;
        Ok(Some(card_from(work, tags, summary)))
    }

    /// One work's summary, from the SEARCH SNAPSHOT first.
    ///
    /// The snapshot carries `works.summary` for 113,165 of 116,433 works, and reading it is an
    /// indexed lookup in a 583 MB file. Reading the same field from the 1.9 GB mirror is a
    /// scattered page read whose pages do not survive in a cache shared with fifteen other
    /// services — measured on this host at 58–166 s for a cold work page, which is the page
    /// every recommendation links to. The mirror stays as the fallback so a stale snapshot
    /// costs time rather than changing the answer.
    pub fn summary(&self, id: WorkId) -> AppResult<Option<String>> {
        if let Some(g) = self.graph.as_ref() {
            match g.summaries(&[id]) {
                Ok(map) => {
                    if let Some(found) = map.get(&id) {
                        return Ok(found.clone());
                    }
                }
                Err(e) => {
                    tracing::warn!(why = %e, "snapshot summary failed; reading the mirror");
                }
            }
        }
        Ok(self.corpus.work(id)?.and_then(|w| w.summary))
    }

    /// Summaries for many works, same preference order as [`Engine::summary`].
    pub fn summaries(&self, ids: &[WorkId]) -> AppResult<HashMap<WorkId, Option<String>>> {
        if let Some(g) = self.graph.as_ref() {
            match g.summaries(ids) {
                Ok(map) if map.len() >= ids.len() => return Ok(map),
                Ok(map) => {
                    // A partial snapshot answer is merged with the mirror rather than
                    // reported as complete: a missing row is an absence, not an empty summary.
                    let mut out = map;
                    for (k, v) in self.corpus.summaries(ids)? {
                        out.entry(k).or_insert(v);
                    }
                    return Ok(out);
                }
                Err(e) => {
                    tracing::warn!(why = %e, "snapshot summaries failed; reading the mirror");
                }
            }
        }
        self.corpus.summaries(ids)
    }
}

/// `TAGS_PER_CARD` bounds what a card prints.
///
/// A tag page lists 50 works and each AO3 work carries ~65 tags, so the page rendered 3,254 tag
/// links and 1,046,361 bytes — 7.4 s warm, on a route that should be a list. Eight per card is
/// what a reader scans; the work page still carries the full set.
const TAGS_PER_CARD: usize = 8;

pub fn card_from(work: &WorkLite, tags: Vec<TagRef>, summary: Option<String>) -> WorkCard {
    let mut fandoms = Vec::new();
    let mut relationships = Vec::new();
    let mut characters = Vec::new();
    let mut freeforms = Vec::new();
    let mut warnings = Vec::new();
    let mut categories = Vec::new();
    for tag in tags {
        match tag.kind.as_str() {
            "fandom" => fandoms.push(tag),
            "relationship" => relationships.push(tag),
            "character" => characters.push(tag),
            "warning" => warnings.push(tag),
            "category" => categories.push(tag),
            _ => freeforms.push(tag),
        }
    }
    for group in [
        &mut fandoms,
        &mut relationships,
        &mut characters,
        &mut freeforms,
        &mut warnings,
        &mut categories,
    ] {
        group.sort_by(|a, b| a.name.cmp(&b.name));
        group.dedup_by(|a, b| a.id == b.id);
    }

    // Relationships and characters are what a reader scans for, so they get the budget first.
    let mut budget = TAGS_PER_CARD;
    let mut take = |v: &mut Vec<TagRef>| {
        let n = v.len().min(budget);
        v.truncate(n);
        budget -= n;
        v.clone()
    };
    let mut all = Vec::new();
    all.extend(take(&mut relationships));
    all.extend(take(&mut characters));
    all.extend(take(&mut freeforms));
    all.extend(take(&mut warnings));
    all.extend(take(&mut categories));

    WorkCard {
        id: work.id,
        url: work.url(),
        title: work.title.clone(),
        authors: split_authors(&work.authors),
        rating: work.rating.clone(),
        words: work.words,
        kudos: work.kudos,
        bookmarks: work.bookmarks,
        hits: work.hits,
        chapters: work.chapters.clone(),
        language: work.language.clone(),
        complete: work.complete,
        updated: work.updated.clone(),
        summary,
        tags: all,
        fandoms,
        relationships,
        characters,
        freeforms,
        warnings,
        categories,
    }
}

/// Per-phase timings, logged at debug. A 45-second first request has to say
/// WHICH query produced it, or the next person measures it again.
struct Phase {
    last: Instant,
    marks: Vec<(&'static str, u128)>,
}

impl Phase {
    fn new() -> Self {
        Self { last: Instant::now(), marks: Vec::new() }
    }
    fn mark(&mut self, name: &'static str) {
        let now = Instant::now();
        self.marks.push((name, now.duration_since(self.last).as_millis()));
        self.last = now;
    }
    fn log(&self, seed: WorkId, candidates: usize) {
        let detail: Vec<String> = self.marks.iter().map(|(n, ms)| format!("{n}={ms}ms")).collect();
        // `KINDRED_PHASES=1` lifts the breakdown to INFO: a slow first page is otherwise
        // indistinguishable from a slow query, and guessing which is a waste of a deploy.
        if std::env::var_os("KINDRED_PHASES").is_some() {
            tracing::info!(seed, candidates, phases = %detail.join(" "), "recommend phases");
            return;
        }
        tracing::debug!(seed, candidates, phases = %detail.join(" "), "recommend phases");
    }
}
