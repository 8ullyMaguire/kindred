use std::collections::{BTreeMap, HashMap, HashSet};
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
}

#[derive(Debug, Clone)]
pub struct RecReq {
    pub n: usize,
    pub pool: usize,
    pub tune: String,
}

impl Engine {
    pub fn new(corpus: Arc<Corpus>, index: Arc<Index>) -> Self {
        Self { corpus, index }
    }

    pub fn recommend(&self, seed: WorkId, req: &RecReq) -> AppResult<RecResponse> {
        let t0 = Instant::now();
        let tune = Tune::by_name(&req.tune);
        tune.validate().map_err(AppError::BadRequest)?;

        let seed_work = self
            .index
            .work(seed)
            .ok_or(AppError::WorkNotFound(seed))?
            .clone();

        let mut degraded: Vec<String> = vec!["embedding".into(), "als".into()];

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
        let tag_pool = self.corpus.pool_by_tags(&rarest, seed, pool_cap as u32)?;
        phase.mark("tag_pool");

        // Neighbour tags give the pool a second hop: candidates that share the
        // seed's neighbourhood but not a literal tag.
        let neighbour_votes_all = self.corpus.neighbours(&rarest, 25)?;
        phase.mark("neighbours");
        let neighbour_tags: Vec<TagId> = neighbour_votes_all
            .iter()
            .filter(|(t, _)| {
                let df = self.index.df(*t);
                (3..=20_000).contains(&df) && !seed_ids.contains(t)
            })
            .take(20)
            .map(|(t, _)| *t)
            .collect();
        let neighbour_pool = self
            .corpus
            .pool_by_tags(&neighbour_tags, seed, (pool_cap / 2).max(50) as u32)?;
        phase.mark("neighbour_pool");

        let collab = self.corpus.collab_pool(seed, 400)?;
        phase.mark("collab");
        if collab.is_empty() {
            degraded.push("collab".into());
        }

        // Union preserves priority: explicit tag overlap, then co-bookmarks,
        // then the neighbours' pool. Deduplicated by work id before any scoring.
        let mut order: Vec<WorkId> = Vec::new();
        let mut seen: HashSet<WorkId> = HashSet::new();
        for (id, _) in tag_pool.iter().chain(collab.iter()).chain(neighbour_pool.iter()) {
            if *id != seed && seen.insert(*id) {
                order.push(*id);
            }
        }
        order.truncate(pool_cap);

        let collab_counts: HashMap<WorkId, u32> = collab.iter().copied().collect();
        let votes: HashMap<TagId, u32> = neighbour_votes_all.iter().copied().collect();

        let tags_by_work = self.corpus.tags_for_works(&order)?;
        phase.mark("tags_for_works");
        let candidates: Vec<(&WorkLite, Vec<TagId>)> = order
            .iter()
            .filter_map(|id| {
                let w = self.index.work(*id)?;
                let tags: Vec<TagId> = tags_by_work
                    .get(id)
                    .map(|v| {
                        let mut t: Vec<TagId> = v.iter().map(|r| r.id).collect();
                        t.sort_unstable();
                        t.dedup();
                        t
                    })
                    .unwrap_or_default();
                Some((w, tags))
            })
            .collect();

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
        let today = today_days();
        if seed_work.words == 0 {
            degraded.push("length_fit".into());
        }
        if max_ratio <= 0.0 {
            degraded.push("quality".into());
        }

        let mut scored: Vec<(usize, f64, Vec<TagId>, BTreeMap<String, f64>, Vec<Evidence>)> =
            Vec::with_capacity(candidates.len());
        for (i, (w, tags)) in candidates.iter().enumerate() {
            let mut components: BTreeMap<String, f64> = BTreeMap::new();
            let mut evidence: Vec<Evidence> = Vec::new();

            let mut add = |name: &'static str, raw: Option<f64>| {
                if let Some(raw) = raw {
                    let weight = tune.weight(name);
                    if weight > 0.0 {
                        components.insert(name.to_string(), raw);
                        evidence.push(Evidence {
                            signal: name,
                            raw,
                            weight,
                            contribution: raw * weight,
                        });
                    }
                }
            };

            add(
                "tag_overlap",
                signals::tag_overlap(&seed_ids, tags, |t| self.index.idf(t)),
            );
            add("neighbourhood", signals::neighbourhood(tags, &votes));
            add(
                "collab",
                signals::collab(collab_counts.get(&w.id).copied().unwrap_or(0), max_shared),
            );
            add("popularity", signals::popularity(w.kudos, max_kudos));
            add("quality", signals::quality(w.kudos, w.words, max_ratio));
            add(
                "recency",
                w.updated_days
                    .and_then(|d| signals::recency(today - d)),
            );
            add("length_fit", signals::length_fit(w.words, seed_work.words));

            let score: f64 = evidence.iter().map(|e| e.contribution).sum();
            scored.push((i, score, tags.clone(), components, evidence));
        }

        // Ranking is by score, then by kudos, then id — a total order, so two
        // runs over the same pool are byte-identical.
        let mut ranked = scored;
        ranked.sort_by(|a, b| {
            let wa = candidates[a.0].0;
            let wb = candidates[b.0].0;
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(wb.kudos.cmp(&wa.kudos))
                .then(wa.id.cmp(&wb.id))
        });
        let raw_rank: HashMap<usize, usize> = ranked
            .iter()
            .enumerate()
            .map(|(pos, item)| (item.0, pos))
            .collect();

        let mmr_input: Vec<(usize, f64, Vec<TagId>)> = ranked
            .iter()
            .map(|(i, score, tags, _, _)| (*i, *score, tags.clone()))
            .collect();
        let picked = mmr::apply(mmr_input, req.n, tune.mmr_lambda, |a, b| mmr::jaccard(a, b));

        let mut rank_pos: HashMap<usize, usize> = HashMap::new();
        for (pos, item) in ranked.iter().enumerate() {
            rank_pos.insert(item.0, pos);
        }

        let picked_ids: Vec<WorkId> = picked.iter().map(|i| candidates[*i].0.id).collect();
        let summaries = self.corpus.summaries(&picked_ids)?;

        let mut items = Vec::with_capacity(picked.len());
        for idx in picked {
            let work = candidates[idx].0;
            let entry = &ranked[*rank_pos.get(&idx).expect("picked index is in ranked")];
            let card = card_from(
                work,
                tags_by_work.get(&work.id).cloned().unwrap_or_default(),
                summaries.get(&work.id).cloned().flatten(),
            );
            items.push(ScoredItem {
                card,
                score: entry.1,
                components: entry.3.clone(),
                evidence: entry.4.clone(),
                raw_rank: *raw_rank.get(&idx).unwrap_or(&0),
            });
        }

        let seed_card = card_from(
            &seed_work,
            seed_tags,
            self.corpus.work(seed)?.and_then(|w| w.summary),
        );

        let meta = RecMeta {
            tune: tune.name.clone(),
            weights: tune.weights.clone(),
            mirror: self.index.mirror_version.clone(),
            pool: PoolMeta {
                tag_candidates: tag_pool.len(),
                neighbour_candidates: neighbour_pool.len(),
                collab_candidates: collab.len(),
                scored: candidates.len(),
                returned: items.len(),
            },
            degraded,
            took_ms: t0.elapsed().as_millis() as u64,
            seed,
        };

        phase.log(seed, items.len());
        Ok(RecResponse {
            seed: seed_card,
            items,
            meta,
        })
    }

    pub fn card(&self, id: WorkId) -> AppResult<Option<WorkCard>> {
        let Some(work) = self.index.work(id) else {
            return Ok(None);
        };
        let tags = self.corpus.tags_for_work(id)?;
        let summary = self.corpus.work(id)?.and_then(|w| w.summary);
        Ok(Some(card_from(work, tags, summary)))
    }
}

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

    let mut all = Vec::new();
    all.extend(relationships.iter().cloned());
    all.extend(characters.iter().cloned());
    all.extend(freeforms.iter().cloned());
    all.extend(warnings.iter().cloned());
    all.extend(categories.iter().cloned());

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
        tracing::debug!(seed, candidates, phases = %detail.join(" "), "recommend phases");
    }
}
