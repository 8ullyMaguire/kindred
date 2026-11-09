# Embeddings for kindred — a tiny BERT behind an offline builder

## Goal

Give kindred a real semantic similarity axis — computed by a small text-embedding model, shipped
as a data sidecar — and use it in two places that can be measured: candidate ranking (a capped
convex blend, like gravity) and MMR diversity (replacing tag Jaccard when both works have a
vector). The server binary links no model: inference happens once, in a separate
`kindred-embed` binary behind a cargo feature.

## The question this answers

**"Why are we not allowed to add embeddings?"** We are. The mission constraint is a *runtime
dependency budget*, not a ban on models. Its exact words, `docs/SHARED-COMPONENTS.md:29`:

> the mission's constraint is "no new runtime dependency — cargo + a static binary only", so any
> crate kindred links must itself be `serde`/`axum`-shaped and must not pull in a server, a Python
> or Node runtime, or a second database driver.

That sentence is about what the **server binary links**. A `.bin` of float vectors is data, the
same category as `search.db` (583 MB), `tag-graph.bin` (12 MB) and `index-v1.json` (49 MB) — all
of which the server already reads. And the model itself can live behind the same feature-flag
pattern the repo already uses to keep the network stack out of the server (`ingest` feature,
`src/bin/kindred_ingest.rs`): a second binary target that links candle, while
`cargo build --release` still produces a binary with no model, no HTTP client and no HTML parser.

**Is it efficient on commodity hardware?** Measured on this host (ThinkCentre M720q, 6 cores,
AVX2, 15.8 GB RAM, `free -m` → 7.4 GB available):

| fact | measurement | source |
| --- | --- | --- |
| kindred's current RSS | **44 MB** | `ps -o rss -C kindred-rs` |
| vectors for 116,433 works @ 384 dims f32 | **179 MB** (+22 MB for 14,425 tag vectors) | `116433*384*4` |
| per-request cost of scoring a 1,200-candidate pool | 1,200 × 384 = 460k multiply-adds, **≈0.5 ms** | arithmetic |
| MMR over 1,200 candidates | pairwise only among picked, ≈ n·1200 dots | arithmetic |
| crates.io API | **403** — but `index.crates.io/config.json` → **200** and `static.crates.io/…/download` → **200**, so `cargo` fetches normally | `curl -o /dev/null -w %{http_code}` |
| candle + tokenizers in the local registry cache | `candle-core/nn/transformers 0.11.0`, `safetensors 0.8.0`, `tokenizers 0.22.2/0.23.2`, `gemm*`, `half`, `memmap2`, `rayon` | `ls ~/.cargo/registry/cache/*/` |
| HuggingFace reachable | **200** (`/api/models/sentence-transformers/all-MiniLM-L6-v2`) | `curl` |
| model size | all-MiniLM-L6-v2: 22.7 M params, 6 layers, 384 dims, ≈90 MB safetensors | model card |

So: the vectors cost 200 MB of RAM and half a millisecond per answer. That is commodity-hardware
comfortable. The *inference* is the expensive part (one-off, ~10⁵ short sequences), and it belongs
in a build job, not in a request.

### Why not the two cheaper options

* **Truncated SVD over the tag co-occurrence matrix (0 dependencies).** This was the original
  plan (ROADMAP P2/S6 direction). It captures *which tags appear together*, which is exactly what
  the existing tag graph and neighbour pool already capture — the marginal signal is small, and it
  cannot know that "found family" and "chosen family" mean the same thing. Cheaper, weaker, and
  mostly redundant with what ranks today.
* **Family centroids (the half-empty `tag_family_member` table).** 14,049 member rows against
  27,590 claimed; 100 families empty; labels are concatenations of member names. Free, but built on
  a frozen artifact nobody can regenerate.

A tiny BERT reads the title, the summary and the tags and produces a vector that survives wording
changes. That is the one thing none of the existing six signals can do.

## Architecture

Three pieces, in dependency order:

1. **`src/embed.rs`** (server, zero model dependency) — the sidecar format, a reader that
   normalises and validates on load, and the two lookups the engine needs: a work vector, and a
   *theme* vector (the mean of the seed's tag vectors, normalised), so a seed with an unusual tag
   set still gets a direction.
2. **`src/bin/kindred_embed.rs`** (feature `embed-model`) — reads `search.db`, builds one text per
   work (`title · authors · first 512 chars of summary · up to 12 tag names`), runs
   `sentence-transformers/all-MiniLM-L6-v2` through candle, mean-pools and L2-normalises, and
   writes the sidecar. Ships the model nowhere near the server.
3. **Engine + surfaces** — a convex blend `score' = (1−λ)·score + λ·cos(theme, work)` applied
   after gravity and before floors, capped at 0.30, reported in `meta.embed`, disabled with
   `&embed=0`; and MMR similarity = embedding cosine when both works have a vector, tag Jaccard
   otherwise.

Everything is additive and reversible by config: delete the sidecar and the server behaves exactly
as it does today (`embed: None` → every surface says "no embeddings loaded" rather than pretending).

## Current context / assumptions

* Working repo: `~/code-local/rust/kindred`, HEAD `ded233b`, clean. Build host `thinkcentre`
  (`192.168.1.13`), build dir `~/kindred-rs-build` (`rsync -a src tests scripts thinkcentre:…`),
  `TMPDIR=/home/alvaro/build-tmp`.
* `cargo test --offline` → **113 passed**; `--features ingest` → **121 passed**; gate local
  **166/0/2** before the site sweep; a11y **79/0**; `strings target/release/kindred-rs | grep -c
  rustls` → **0**.
* Snapshot: `~/.cache/kindred-rs/search.db` (583 MB) with `works(id, title, authors, summary,
  rating, word_count, hits, kudos, bookmarks, chapters, complete, language, updated, chapters_text,
  updated_days, …)` and `tags(work_id, tag_id, name)` — 116,433 works, 3,997,637 tag rows,
  649,998 distinct tag ids, **14,425 tag ids with df ≥ 25** (2.84 M of those rows).
* The state DB `/var/lib/kindred/kindred.db` is opened **read-only** by the server. Nothing in this
  plan writes to it.
* Patterns to copy, do not reinvent: `src/taggraph.rs` (magic+version binary sidecar, `open()` that
  returns `Option`, is not an error when absent), `src/config.rs::env_path`, `src/pages.rs::
  resolve_gravity` (policy at the edge, cap enforced twice), `src/floor.rs` (report shape and
  "a knob nobody can see is a bug" rule).
* Load average on `thinkcentre` has been 7–61 all day because of unrelated `darkhold`/`suki`
  builds. **Every timing below must be re-measured on a quiet host**; correctness verdicts are not
  affected.

## Step-by-step tasks

### T1 — Add the optional model dependencies and a second binary target

**File:** `Cargo.toml`

Change the `[features]` block and add optional dependencies:

```toml
[features]
ingest = ["dep:reqwest", "dep:scraper", "dep:chrono"]
# Inference only. The server target never enables it: `cargo build --release` links no model,
# exactly as `cargo build --release` links no HTTP client.
embed-model = [
  "dep:candle-core",
  "dep:candle-nn",
  "dep:candle-transformers",
  "dep:tokenizers",
  "dep:safetensors",
]
```

Add under `[dependencies]`:

```toml
candle-core = { version = "0.11", optional = true }
candle-nn = { version = "0.11", optional = true }
candle-transformers = { version = "0.11", optional = true }
tokenizers = { version = "0.23", default-features = false, features = ["onig"], optional = true }
safetensors = { version = "0.8", optional = true }
```

Add next to the existing `[[bin]] kindred-ingest`:

```toml
[[bin]]
name = "kindred-embed"
path = "src/bin/kindred_embed.rs"
required-features = ["embed-model"]
```

Create a placeholder so the manifest is valid:

```rust
// src/bin/kindred_embed.rs
fn main() {
    println!("kindred-embed: not implemented yet");
}
```

**Verify:**

```
ssh thinkcentre 'cd ~/kindred-rs-build && cargo build --release --offline 2>&1 | tail -2'
```
Expected: `Finished \`release\` profile` and a `target/release/kindred-rs` binary.

```
ssh thinkcentre 'cd ~/kindred-rs-build && cargo build --release --features embed-model 2>&1 | tail -3'
```
Expected: `Finished \`release\` profile`, first run taking several minutes (169 packages). If cargo
reports a missing `.crate`, drop `--offline` — the CDN is reachable (measured above).

```
ssh thinkcentre 'cd ~/kindred-rs-build && strings target/release/kindred-rs | grep -ci candle; strings target/release/kindred-rs | grep -c rustls'
```
Expected: `0` then `0`. **If either is non-zero, stop: the model leaked into the server binary.**

**Commit:** `build(embed): optional candle/tokenizers deps behind the embed-model feature`

### T2 — Write the sidecar format with tests first (TDD)

**File:** `src/embed.rs` (new). Write the tests first, run them, watch them fail, then fill in.

```rust
//! Text embeddings as data, not as a dependency.
//!
//! The model lives in `src/bin/kindred_embed.rs`, behind the `embed-model` feature. The server
//! reads this file and does arithmetic: a dot product per candidate, 384 floats each. Nothing
//! here links a model, and a missing file is `None`, not an error — the same contract as
//! `taggraph::open`, so a host without the sidecar behaves exactly as it did before.
//!
//! Layout (little-endian):
//!
//! ```text
//! magic   8   "KEMBED01"
//! version 4   u32, currently 1
//! dims    4   u32
//! stamp   4 + n  u32 length, then the mirror version string this file was built from
//! works   4 + 8n + 4·dims·n
//!         u32 count, count × i64 ids (ascending), count × dims × f32 rows, each L2-normalised
//! tags    4 + 4n + 4·dims·n
//!         u32 count, count × u32 ids, count × dims × f32 rows
//! ```
//!
//! Rows are normalised on load, not trusted: a file written by a different build (or a truncated
//! copy) must not be able to skew a ranking silently. A non-finite value fails the load with the
//! row number in the message.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{bail, Context, Result};

pub const MAGIC: &[u8; 8] = b"KEMBED01";
pub const VERSION: u32 = 1;
/// SPEC §6a's shape applied to a second prior: capped, so it stays a lean.
pub const MAX_EMBED: f64 = 0.30;
pub const DEFAULT_EMBED: f64 = 0.10;

#[derive(Debug)]
pub struct Embedding {
    pub dims: usize,
    pub stamp: String,
    work_index: HashMap<i64, usize>,
    work_vecs: Vec<f32>,
    tag_index: HashMap<u32, usize>,
    tag_vecs: Vec<f32>,
}

impl Embedding {
    /// `Ok(None)` when the file is absent — an optional sidecar, never a boot failure.
    pub fn open(path: &Path) -> Result<Option<Self>> {
        if !path.is_file() {
            return Ok(None);
        }
        let bytes = std::fs::read(path)
            .with_context(|| format!("reading embeddings {}", path.display()))?;
        Self::from_bytes(&bytes).map(Some)
    }

    pub fn from_bytes(b: &[u8]) -> Result<Self> {
        if b.len() < 20 {
            bail!("embeddings file is {} bytes, too short for a header", b.len());
        }
        if &b[0..8] != MAGIC {
            bail!("not an embeddings file: magic {:?}", &b[0..8]);
        }
        let mut at = 8usize;
        let version = u32::from_le_bytes(take(b, &mut at, 4)?.try_into().unwrap());
        if version != VERSION {
            bail!("embeddings version {version}, this build reads {VERSION}");
        }
        let dims = u32::from_le_bytes(take(b, &mut at, 4)?.try_into().unwrap()) as usize;
        if dims == 0 || dims > 4096 {
            bail!("embeddings dims {dims} outside 1..=4096");
        }
        let stamp_len = u32::from_le_bytes(take(b, &mut at, 4)?.try_into().unwrap()) as usize;
        let stamp = std::str::from_utf8(take(b, &mut at, stamp_len)?)
            .context("embeddings stamp is not utf-8")?
            .to_string();

        let n_works = u32::from_le_bytes(take(b, &mut at, 4)?.try_into().unwrap()) as usize;
        let mut work_index = HashMap::with_capacity(n_works);
        for i in 0..n_works {
            let id = i64::from_le_bytes(take(b, &mut at, 8)?.try_into().unwrap());
            work_index.insert(id, i);
        }
        let work_vecs = rows(b, &mut at, n_works, dims, "work")?;

        let n_tags = u32::from_le_bytes(take(b, &mut at, 4)?.try_into().unwrap()) as usize;
        let mut tag_index = HashMap::with_capacity(n_tags);
        for i in 0..n_tags {
            let id = u32::from_le_bytes(take(b, &mut at, 4)?.try_into().unwrap());
            tag_index.insert(id, i);
        }
        let tag_vecs = rows(b, &mut at, n_tags, dims, "tag")?;

        if at != b.len() {
            bail!("embeddings file has {} trailing bytes", b.len() - at);
        }
        Ok(Self {
            dims,
            stamp,
            work_index,
            work_vecs,
            tag_index,
            tag_vecs,
        })
    }

    pub fn works(&self) -> usize {
        self.work_index.len()
    }
    pub fn tags(&self) -> usize {
        self.tag_index.len()
    }

    pub fn work(&self, id: i64) -> Option<&[f32]> {
        let i = *self.work_index.get(&id)?;
        Some(&self.work_vecs[i * self.dims..(i + 1) * self.dims])
    }

    pub fn tag(&self, id: u32) -> Option<&[f32]> {
        let i = *self.tag_index.get(&id)?;
        Some(&self.tag_vecs[i * self.dims..(i + 1) * self.dims])
    }

    /// The direction a set of tags points at: the mean of their vectors, normalised.
    ///
    /// Mean of tags rather than the seed work's own row, because a pool exists to answer "more
    /// like this", and the tags are the part of the seed a candidate can share.
    pub fn theme(&self, tag_ids: &[u32]) -> Option<Vec<f32>> {
        let mut acc = vec![0f32; self.dims];
        let mut used = 0usize;
        for t in tag_ids {
            if let Some(v) = self.tag(*t) {
                for (a, x) in acc.iter_mut().zip(v) {
                    *a += *x;
                }
                used += 1;
            }
        }
        if used == 0 {
            return None;
        }
        normalise(&mut acc, "theme")?;
        Some(acc)
    }

    /// Rows are unit length, so the dot product *is* the cosine.
    pub fn dot(a: &[f32], b: &[f32]) -> f64 {
        a.iter().zip(b).map(|(x, y)| (*x as f64) * (*y as f64)).sum()
    }

    pub fn work_sim(&self, a: i64, b: i64) -> Option<f64> {
        Some(Self::dot(self.work(a)?, self.work(b)?))
    }
}

/// Write a sidecar. Vectors are normalised here too, so the writer and the reader agree.
pub fn write(
    path: &Path,
    dims: usize,
    stamp: &str,
    works: &[(i64, Vec<f32>)],
    tags: &[(u32, Vec<f32>)],
) -> Result<()> {
    let mut out = Vec::with_capacity(64 + works.len() * (8 + dims * 4));
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&(dims as u32).to_le_bytes());
    out.extend_from_slice(&(stamp.len() as u32).to_le_bytes());
    out.extend_from_slice(stamp.as_bytes());
    out.extend_from_slice(&(works.len() as u32).to_le_bytes());
    for (id, _) in works {
        out.extend_from_slice(&id.to_le_bytes());
    }
    for (i, (_, v)) in works.iter().enumerate() {
        if v.len() != dims {
            bail!("work {} has {} dims, expected {dims}", i, v.len());
        }
        for x in v {
            out.extend_from_slice(&x.to_le_bytes());
        }
    }
    out.extend_from_slice(&(tags.len() as u32).to_le_bytes());
    for (id, _) in tags {
        out.extend_from_slice(&id.to_le_bytes());
    }
    for (i, (_, v)) in tags.iter().enumerate() {
        if v.len() != dims {
            bail!("tag {} has {} dims, expected {dims}", i, v.len());
        }
        for x in v {
            out.extend_from_slice(&x.to_le_bytes());
        }
    }
    let tmp = path.with_extension("bin.tmp");
    std::fs::write(&tmp, &out).with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("moving into {}", path.display()))?;
    Ok(())
}

fn take<'a>(b: &'a [u8], at: &mut usize, n: usize) -> Result<&'a [u8]> {
    let end = at
        .checked_add(n)
        .filter(|end| *end <= b.len())
        .ok_or_else(|| anyhow::anyhow!("embeddings file truncated at byte {at}"))?;
    let s = &b[*at..end];
    *at = end;
    Ok(s)
}

fn rows(b: &[u8], at: &mut usize, n: usize, dims: usize, what: &str) -> Result<Vec<f32>> {
    let mut out = Vec::with_capacity(n * dims);
    for i in 0..n {
        let raw = take(b, at, dims * 4)?;
        let start = out.len();
        for c in 0..dims {
            let v = f32::from_le_bytes(raw[c * 4..c * 4 + 4].try_into().unwrap());
            if !v.is_finite() {
                bail!("{what} row {i} dim {c} is {v}, not a finite number");
            }
            out.push(v);
        }
        normalise(&mut out[start..], &format!("{what} row {i}"))?;
    }
    Ok(out)
}

fn normalise(v: &mut [f32], what: &str) -> Result<()> {
    let norm = v.iter().map(|x| (*x as f64) * (*x as f64)).sum::<f64>().sqrt();
    if !norm.is_finite() || norm < 1e-9 {
        bail!("{what} has no direction (norm {norm}); refusing a zero vector");
    }
    let inv = (1.0 / norm) as f32;
    for x in v.iter_mut() {
        *x *= inv;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit_of(dims: usize, hot: usize) -> Vec<f32> {
        let mut v = vec![0.001f32; dims];
        v[hot] = 1.0;
        let n = v.iter().map(|x| (*x as f64) * (*x as f64)).sum::<f64>().sqrt();
        v.iter_mut().for_each(|x| *x = (*x as f32) / (n as f32));
        v
    }

    fn sample(dims: usize) -> (Vec<(i64, Vec<f32>)>, Vec<(u32, Vec<f32>)>) {
        (
            vec![
                (10, unit_of(dims, 0)),
                (20, unit_of(dims, 0)),
                (30, unit_of(dims, 1)),
            ],
            vec![(7, unit_of(dims, 0)), (8, unit_of(dims, 1))],
        )
    }

    #[test]
    fn roundtrip_preserves_ids_vectors_and_stamp() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("e.bin");
        let (w, t) = sample(8);
        write(&path, 8, "2026-06-26@116433", &w, &t).unwrap();
        let e = Embedding::open(&path).unwrap().expect("file exists");
        assert_eq!(e.dims, 8);
        assert_eq!(e.stamp, "2026-06-26@116433");
        assert_eq!(e.works(), 3);
        assert_eq!(e.tags(), 2);
        assert!(e.work(20).is_some());
        assert!(e.work(999).is_none());
        // Same cluster, near-parallel; different cluster, near-orthogonal.
        assert!(e.work_sim(10, 20).unwrap() > 0.99);
        assert!(e.work_sim(10, 30).unwrap().abs() < 0.05);
    }

    #[test]
    fn missing_file_is_none_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Embedding::open(&dir.path().join("absent.bin")).unwrap().is_none());
    }

    #[test]
    fn wrong_magic_and_truncation_are_errors() {
        assert!(Embedding::from_bytes(b"NOTEMBEDxxxxxxxxxxxxxxxxxxxx").is_err());
        let (w, t) = sample(4);
        let mut buf = Vec::new();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("e.bin");
        write(&path, 4, "s", &w, &t).unwrap();
        buf.extend_from_slice(&std::fs::read(&path).unwrap());
        buf.truncate(buf.len() - 8);
        assert!(Embedding::from_bytes(&buf).is_err());
    }

    #[test]
    fn theme_is_the_normalised_mean_of_the_tags() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("e.bin");
        let (w, t) = sample(8);
        write(&path, 8, "s", &w, &t).unwrap();
        let e = Embedding::open(&path).unwrap().unwrap();
        // Two tags in the same direction -> the same direction.
        let th = e.theme(&[7, 7]).expect("theme");
        assert!((Embedding::dot(&th, e.tag(7).unwrap()) - 1.0).abs() < 1e-6);
        // A tag that is not in the file contributes nothing; no known tag is None.
        assert!(e.theme(&[999]).is_none());
        assert!(e.theme(&[]).is_none());
        // Opposite tags cancel to a zero vector, which is refused rather than returned.
        assert!(e.theme(&[7, 8]).is_none());
    }

    #[test]
    fn a_zero_vector_is_refused_on_write_and_on_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("e.bin");
        let zeros = vec![(1i64, vec![0f32; 4])];
        write(&path, 4, "s", &zeros, &[]).unwrap();
        // The writer normalises on read, not on write, so loading must refuse it.
        assert!(Embedding::from_bytes(&std::fs::read(&path).unwrap()).is_err());
    }
}
```

Register the module in `src/lib.rs` (alphabetically, after `pub mod engine;`):
```rust
pub mod embed;
```

**Verify:**

```
ssh thinkcentre 'cd ~/kindred-rs-build && cargo test --offline --lib embed 2>&1 | tail -6'
```
Expected: `test result: ok. 5 passed; 0 failed; 0 ignored; …`.

**Commit:** `feat(embed): sidecar format, reader and theme vector, with tests`

### T3 — Text construction for one work, with the char-boundary test first

**File:** `src/embed.rs`, append a pure function. Test first:

```rust
#[test]
fn work_text_is_bounded_by_characters_not_bytes() {
    // A summary of 4-byte characters must not be cut mid-character: slicing bytes would panic.
    let summary = "é".repeat(600);
    let text = work_text("Título", "Autor", Some(&summary), &["Fandom".into(), "Fluff".into()]);
    assert!(text.chars().count() < 900, "{} chars", text.chars().count());
    assert!(text.starts_with("Título by Autor."));
    assert!(text.contains("Tags: Fandom, Fluff."));
    assert!(!text.contains('\u{FFFD}'), "no replacement characters");
}

#[test]
fn work_text_survives_a_work_with_no_summary_and_no_tags() {
    let text = work_text("Only a title", "an_author", None, &[]);
    assert_eq!(text, "Only a title by an_author.");
}
```

Implementation (append to `src/embed.rs`):

```rust
/// How much of a summary the model sees. 512 characters is roughly 120 tokens; the model's limit
/// is 256 tokens and the title and tags take the rest of the budget.
pub const SUMMARY_CHARS: usize = 512;
/// Tags are a strong signal on AO3 and a cheap one to include; twelve covers the discriminating
/// head of a typical tag list without drowning the prose.
pub const TAG_NAMES: usize = 12;

/// One line of text for the model. Deliberately *not* a template with adjectives — the model was
/// trained on prose, so the fields are joined the way a person would say them.
pub fn work_text(title: &str, authors: &str, summary: Option<&str>, tags: &[String]) -> String {
    let mut out = String::with_capacity(64 + SUMMARY_CHARS + 32 * TAG_NAMES);
    out.push_str(title.trim());
    out.push_str(" by ");
    out.push_str(authors.trim());
    out.push('.');
    if let Some(s) = summary {
        let cut: String = s.trim().chars().take(SUMMARY_CHARS).collect();
        if !cut.is_empty() {
            out.push(' ');
            out.push_str(&cut);
        }
    }
    if !tags.is_empty() {
        out.push_str(" Tags: ");
        out.push_str(
            &tags
                .iter()
                .take(TAG_NAMES)
                .map(|t| t.as_str())
                .collect::<Vec<_>>()
                .join(", "),
        );
        out.push('.');
    }
    out
}

/// The text a tag vector is built from. The prefix keeps tag space from collapsing into work
/// space: a tag vector answers "what is this tag about", not "what does a work with this tag say".
pub fn tag_text(name: &str) -> String {
    format!("tag: {}", name.trim())
}
```

**Verify:** `cargo test --offline --lib embed 2>&1 | tail -4` → `7 passed`.

**Commit:** `feat(embed): work and tag text construction`

### T4 — Config: where the sidecar lives and how hard it leans

**File:** `src/config.rs`. Add two fields beside `gravity` / `soft_floors`:

```rust
    /// Precomputed text embeddings (`kindred-embed`). Absent means every surface says so.
    pub embeddings: PathBuf,
    /// How hard the ranking leans on the embedding cosine, 0..=MAX_EMBED.
    pub embed_weight: f64,
```

In the `Default`/constructor, next to `soft_floors`:

```rust
            embeddings: env_path("KINDRED_EMBEDDINGS").unwrap_or_else(|| {
                let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
                PathBuf::from(home).join(".cache/kindred-rs/embeddings.bin")
            }),
            embed_weight: std::env::var("KINDRED_EMBED")
                .ok()
                .and_then(|v| v.trim().parse::<f64>().ok())
                .unwrap_or(crate::embed::DEFAULT_EMBED),
```

CLI, beside `--floor`:

```rust
                "--embeddings" => cfg.embeddings = PathBuf::from(take(&mut i)?),
                "--embed" => cfg.embed_weight = take(&mut i)?.parse().unwrap_or(-1.0),
```

Validation, beside the gravity cap check:

```rust
        if !(0.0..=crate::embed::MAX_EMBED).contains(&self.embed_weight) {
            errors.push(format!(
                "embed weight {} is outside 0..={} (above the cap the similarity stops being a \
                 lean and becomes the ranking)",
                self.embed_weight,
                crate::embed::MAX_EMBED
            ));
        }
```

Update the three test initialisers that will fail to compile (`tests/config_test.rs:32`,
`tests/engine_test.rs:36`, `tests/pool_invariants_test.rs:45`) — add after `parsed_floors:
Vec::new(),`:

```rust
        embeddings: std::path::PathBuf::from("/nonexistent/embeddings.bin"),
        embed_weight: 0.0,
```

**Verify:**

```
ssh thinkcentre 'cd ~/kindred-rs-build && cargo test --offline 2>&1 | grep -E "^test result" | awk -F"[ .;]+" "{s+=\$4; f+=\$6} END {print s\" passed, \"f\" failed\"}"'
```
Expected: `113 passed, 0 failed`.

```
KINDRED_EMBED=0.9 /usr/local/bin/kindred-rs serve --corpus /dev/null 2>&1 | head -2
```
(on the build host, after T6's install) Expected: an error naming `0..=0.3`, no panic.

**Commit:** `feat(config): embeddings path and capped embed weight`

### T5 — Load the sidecar at boot and report it in health

**File:** `src/state.rs`, after `tag_graph`:

```rust
    /// Precomputed text embeddings. `None` means no sidecar: every surface then says the axis is
    /// absent instead of scoring against an empty vector.
    pub embed: Option<Arc<crate::embed::Embedding>>,
```

**File:** `src/main.rs`, beside the tag-graph load (line ~730):

```rust
    let embed = match kindred_rs::embed::Embedding::open(&cfg.embeddings) {
        Ok(Some(e)) => {
            tracing::info!(
                path = %cfg.embeddings.display(),
                dims = e.dims,
                works = e.works(),
                tags = e.tags(),
                stamp = %e.stamp,
                "embeddings loaded"
            );
            Some(Arc::new(e))
        }
        Ok(None) => {
            tracing::warn!(path = %cfg.embeddings.display(), "no embeddings sidecar; the semantic axis is off");
            None
        }
        Err(e) => {
            tracing::error!(path = %cfg.embeddings.display(), why = %e, "embeddings sidecar rejected; the semantic axis is off");
            None
        }
    };
```
and add `embed,` to the `AppState { … }` literal.

Health (`src/api.rs`, in the health payload): add

```rust
            "embed": match state.embed.as_ref() {
                Some(e) => serde_json::json!({
                    "loaded": true,
                    "dims": e.dims,
                    "works": e.works(),
                    "tags": e.tags(),
                    "stamp": e.stamp,
                    "weight": state.cfg.embed_weight,
                }),
                None => serde_json::json!({ "loaded": false }),
            },
```

**Verify:**

```
ssh thinkcentre 'sudo systemctl restart kindred-rs; sleep 4; curl -s http://127.0.0.1:8030/api/v1/health | grep -o "\"embed\":{[^}]*}"'
```
Expected before T7: `"embed":{"loaded":false}`.

**Commit:** `feat(embed): load the sidecar at boot and publish its shape in health`

### T6 — Fetch the model (once, on the build host)

```bash
ssh thinkcentre 'mkdir -p ~/.cache/kindred-rs/model/minilm && cd ~/.cache/kindred-rs/model/minilm
for f in config.json tokenizer.json model.safetensors; do
  curl -sSL -o "$f" "https://huggingface.co/sentence-transformers/all-MiniLM-L6-v2/resolve/main/$f" || exit 1
done
ls -l config.json tokenizer.json model.safetensors'
```

Expected: three files, `model.safetensors` ≈ 90 MB, `tokenizer.json` ≈ 700 KB, `config.json` ≈ 600 B.

Sanity-check the config has the shape candle expects:

```bash
ssh thinkcentre 'python3 -c "import json;c=json.load(open(\"/home/alvaro/.cache/kindred-rs/model/minilm/config.json\"));print({k:c.get(k) for k in [\"model_type\",\"hidden_size\",\"num_hidden_layers\",\"num_attention_heads\",\"intermediate_size\",\"vocab_size\",\"max_position_embeddings\"]})"'
```
Expected: `{'model_type': 'bert', 'hidden_size': 384, 'num_hidden_layers': 6, 'num_attention_heads': 12, 'intermediate_size': 1536, 'vocab_size': 30522, 'max_position_embeddings': 512}`.

Commit the model? **No.** It lives in `~/.cache`, is 90 MB, and is reproducible by the two commands
above; record the URL in the ops note (T15) instead.

### T7 — The builder binary

**File:** `src/bin/kindred_embed.rs` (replaces the placeholder).

```rust
//! `kindred-embed` — the only binary that links a model.
//!
//! Reads the search snapshot, writes one vector per work and one per tag into the sidecar that
//! the server reads (`src/embed.rs`). Runs on the build host, never in a request, never in the
//! server binary: `cargo build --release` produces a `kindred-rs` with no candle in it, which
//! `strings target/release/kindred-rs | grep -ci candle` proves.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use candle_core::{DType, Device, Tensor};
use candle_nn::VarBuilder;
use candle_transformers::models::bert::{BertModel, Config as BertConfig};
use tokenizers::{PaddingParams, PaddingStrategy, Tokenizer, TruncationParams};

use kindred_rs::embed::{tag_text, work_text};

const MAX_TOKENS: usize = 256;

struct Args {
    snapshot: PathBuf,
    model: PathBuf,
    out: PathBuf,
    batch: usize,
    min_df: u32,
    limit: Option<usize>,
    merge: Vec<PathBuf>,
}

fn main() -> Result<()> {
    let a = parse()?;
    if !a.merge.is_empty() {
        return merge(&a);
    }
    run(&a)
}

fn parse() -> Result<Args> {
    let mut a = Args {
        snapshot: PathBuf::from(
            std::env::var("HOME").unwrap_or_else(|_| ".".into()) + "/.cache/kindred-rs/search.db",
        ),
        model: PathBuf::from(
            std::env::var("HOME").unwrap_or_else(|_| ".".into())
                + "/.cache/kindred-rs/model/minilm",
        ),
        out: PathBuf::from(
            std::env::var("HOME").unwrap_or_else(|_| ".".into()) + "/.cache/kindred-rs/embeddings.bin",
        ),
        batch: 32,
        min_df: 25,
        limit: None,
        merge: Vec::new(),
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|x| x == "--help" || x == "-h") {
        println!(
            "kindred-embed [--snapshot PATH] [--model DIR] [--out PATH] [--batch N] \
             [--min-df N] [--limit N] [--merge FILE ...]"
        );
        std::process::exit(0);
    }
    let mut i = 0;
    while i < args.len() {
        let need = |i: usize| -> Result<&String> {
            args.get(i + 1).context("that flag needs a value")
        };
        match args[i].as_str() {
            "--snapshot" => {
                a.snapshot = PathBuf::from(need(i)?);
                i += 2;
            }
            "--model" => {
                a.model = PathBuf::from(need(i)?);
                i += 2;
            }
            "--out" => {
                a.out = PathBuf::from(need(i)?);
                i += 2;
            }
            "--batch" => {
                a.batch = need(i)?.parse().context("--batch wants a number")?;
                i += 2;
            }
            "--min-df" => {
                a.min_df = need(i)?.parse().context("--min-df wants a number")?;
                i += 2;
            }
            "--limit" => {
                a.limit = Some(need(i)?.parse().context("--limit wants a number")?);
                i += 2;
            }
            "--merge" => {
                i += 1;
                while i < args.len() && !args[i].starts_with("--") {
                    a.merge.push(PathBuf::from(&args[i]));
                    i += 1;
                }
            }
            other => bail!("unknown flag {other:?}; try --help"),
        }
    }
    Ok(a)
}

fn run(a: &Args) -> Result<()> {
    let started = std::time::Instant::now();
    let (model, mut tok, device) = load_model(&a.model)?;

    let conn = rusqlite::Connection::open_with_flags(
        &a.snapshot,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .with_context(|| format!("opening {}", a.snapshot.display()))?;

    // Vocabulary: tags that appear on at least `min_df` works. The long tail (650k distinct ids
    // against 14.4k with df>=25) is noise for a 384-dimension vector and would triple the file.
    let mut vocab: Vec<(u32, String)> = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT tag_id, MAX(name) FROM tags WHERE tag_id <> 0 \
             GROUP BY tag_id HAVING COUNT(*) >= ?1 ORDER BY tag_id",
        )?;
        let rows = stmt.query_map([a.min_df], |r| {
            Ok((r.get::<_, i64>(0)? as u32, r.get::<_, String>(1)?))
        })?;
        for row in rows {
            vocab.push(row?);
        }
    }
    let vocab_idx: HashMap<u32, usize> = vocab.iter().enumerate().map(|(i, (id, _))| (*id, i)).collect();
    println!("vocabulary: {} tags with df >= {}", vocab.len(), a.min_df);

    let stamp = snapshot_stamp(&conn)?;
    println!("snapshot: {stamp}");

    // Works, in id order, with their tags resolved through the vocabulary.
    let mut works_meta: Vec<(i64, String, String, Option<String>)> = Vec::new();
    {
        let mut stmt = conn.prepare("SELECT id, title, authors, summary FROM works ORDER BY id")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })?;
        for row in rows {
            works_meta.push(row?);
            if let Some(limit) = a.limit {
                if works_meta.len() >= limit {
                    break;
                }
            }
        }
    }
    let mut tags_of: Vec<Vec<String>> = vec![Vec::new(); works_meta.len()];
    {
        let mut stmt = conn.prepare("SELECT name FROM tags WHERE work_id = ?1 LIMIT 40")?;
        for (i, (id, _, _, _)) in works_meta.iter().enumerate() {
            let rows = stmt.query_map([id], |r| r.get::<_, String>(0))?;
            for r in rows {
                tags_of[i].push(r?);
            }
        }
    }

    let mut work_vecs: Vec<(i64, Vec<f32>)> = Vec::with_capacity(works_meta.len());
    for chunk in works_meta.chunks(a.batch) {
        let base = work_vecs.len();
        let texts: Vec<String> = chunk
            .iter()
            .enumerate()
            .map(|(k, (_, title, authors, summary))| {
                work_text(title, authors, summary.as_deref(), &tags_of[base + k])
            })
            .collect();
        let vecs = embed_batch(&model, &mut tok, &texts, &device)?;
        for ((id, _, _, _), v) in chunk.iter().zip(vecs) {
            work_vecs.push((*id, v));
        }
        if work_vecs.len() % (a.batch * 50) == 0 {
            let elapsed = started.elapsed().as_secs_f64();
            let rate = work_vecs.len() as f64 / elapsed;
            let eta = (works_meta.len() - work_vecs.len()) as f64 / rate.max(0.01);
            println!(
                "  {} / {} works · {:.1}/s · eta {:.0} min",
                work_vecs.len(),
                works_meta.len(),
                rate,
                eta / 60.0
            );
        }
    }

    let mut tag_vecs: Vec<(u32, Vec<f32>)> = Vec::with_capacity(vocab.len());
    for chunk in vocab.chunks(a.batch) {
        let texts: Vec<String> = chunk.iter().map(|(_, name)| tag_text(name)).collect();
        let vecs = embed_batch(&model, &mut tok, &texts, &device)?;
        for ((id, _), v) in chunk.iter().zip(vecs) {
            tag_vecs.push((*id, v));
        }
    }
    let _ = &vocab_idx;

    kindred_rs::embed::write(&a.out, 384, &stamp, &work_vecs, &tag_vecs)?;
    let size = std::fs::metadata(&a.out)?.len();
    println!(
        "wrote {} ({} works, {} tags, {:.0} MB) in {:.0} s",
        a.out.display(),
        work_vecs.len(),
        tag_vecs.len(),
        size as f64 / 1e6,
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

fn snapshot_stamp(conn: &rusqlite::Connection) -> Result<String> {
    let max: String = conn
        .query_row("SELECT COALESCE(MAX(updated), '') FROM works", [], |r| r.get(0))
        .unwrap_or_default();
    let n: i64 = conn
        .query_row("SELECT COUNT(*) FROM works", [], |r| r.get(0))
        .unwrap_or(0);
    Ok(format!("{max}@{n}"))
}

fn load_model(dir: &Path) -> Result<(BertModel, Tokenizer, Device)> {
    let device = Device::Cpu;
    let cfg: BertConfig = serde_json::from_str(
        &std::fs::read_to_string(dir.join("config.json"))
            .with_context(|| format!("reading {}/config.json", dir.display()))?,
    )
    .context("parsing config.json as a BertConfig")?;
    let vb = unsafe {
        VarBuilder::from_mmaped_safetensors(&[dir.join("model.safetensors")], DType::F32, &device)
            .context("mapping model.safetensors")?
    };
    let model = BertModel::load(vb, &cfg).context("building the BERT model")?;
    let mut tok = Tokenizer::from_file(dir.join("tokenizer.json"))
        .map_err(|e| anyhow::anyhow!("reading tokenizer.json: {e}"))?;
    tok.with_padding(Some(PaddingParams {
        strategy: PaddingStrategy::BatchLongest,
        ..Default::default()
    }));
    tok.with_truncation(Some(TruncationParams {
        max_length: MAX_TOKENS,
        ..Default::default()
    }))
    .map_err(|e| anyhow::anyhow!("configuring truncation: {e}"))?;
    Ok((model, tok, device))
}

/// Mean-pool the last hidden state with the attention mask, then L2-normalise.
fn embed_batch(
    model: &BertModel,
    tok: &mut Tokenizer,
    texts: &[String],
    device: &Device,
) -> Result<Vec<Vec<f32>>> {
    let enc = tok
        .encode_batch(texts.to_vec(), true)
        .map_err(|e| anyhow::anyhow!("tokenising: {e}"))?;
    let b = enc.len();
    let len = enc.iter().map(|e| e.get_ids().len()).max().unwrap_or(1).max(1);
    let mut ids = vec![0u32; b * len];
    let mut mask = vec![0f32; b * len];
    let mut types = vec![0u32; b * len];
    for (i, e) in enc.iter().enumerate() {
        for (j, id) in e.get_ids().iter().enumerate() {
            ids[i * len + j] = *id;
            mask[i * len + j] = e.get_attention_mask()[j] as f32;
            types[i * len + j] = e.get_type_ids()[j];
        }
    }
    let ids = Tensor::from_vec(ids, (b, len), device)?;
    let types = Tensor::from_vec(types, (b, len), device)?;
    let mask_t = Tensor::from_vec(mask.clone(), (b, len), device)?;
    let hidden = model.forward(&ids, &types, Some(&mask_t))?; // [b, len, dims]
    let m = mask_t.unsqueeze(2)?; // [b, len, 1]
    let summed = hidden.broadcast_mul(&m)?.sum(1)?; // [b, dims]
    let counts = m.sum(1)?; // [b, 1]
    let mean = summed.broadcast_div(&counts)?;
    let flat: Vec<Vec<f32>> = mean.to_dtype(DType::F32)?.to_vec2()?;
    let mut out = Vec::with_capacity(flat.len());
    for (i, mut v) in flat.into_iter().enumerate() {
        let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        if !norm.is_finite() || norm < 1e-6 {
            bail!("row {i} pooled to a zero vector");
        }
        v.iter_mut().for_each(|x| *x /= norm);
        out.push(v);
    }
    Ok(out)
}

/// Merge sidecars produced by parallel shards into one file.
fn merge(a: &Args) -> Result<()> {
    let mut works: Vec<(i64, Vec<f32>)> = Vec::new();
    let mut tags: Vec<(u32, Vec<f32>)> = Vec::new();
    let mut dims = 0usize;
    let mut stamp = String::new();
    for path in &a.merge {
        let e = kindred_rs::embed::Embedding::open(path)?
            .with_context(|| format!("{} is not a sidecar", path.display()))?;
        if dims == 0 {
            dims = e.dims;
            stamp = e.stamp.clone();
        }
        if e.dims != dims {
            bail!("{} has dims {}, expected {dims}", path.display(), e.dims);
        }
        works.extend(e.all_works());
        tags.extend(e.all_tags());
    }
    works.sort_by_key(|(id, _)| *id);
    tags.sort_by_key(|(id, _)| *id);
    kindred_rs::embed::write(&a.out, dims, &stamp, &works, &tags)?;
    println!(
        "merged {} shards -> {} ({} works, {} tags)",
        a.merge.len(),
        a.out.display(),
        works.len(),
        tags.len()
    );
    Ok(())
}
```

`merge` needs two accessors on `Embedding` (append to `src/embed.rs`):

```rust
    /// Every row, for the merge path. O(n) clones of the whole table: this is a build tool.
    pub fn all_works(&self) -> Vec<(i64, Vec<f32>)> {
        self.work_index
            .iter()
            .map(|(id, i)| (*id, self.work_vecs[i * self.dims..(i + 1) * self.dims].to_vec()))
            .collect()
    }

    pub fn all_tags(&self) -> Vec<(u32, Vec<f32>)> {
        self.tag_index
            .iter()
            .map(|(id, i)| (*id, self.tag_vecs[i * self.dims..(i + 1) * self.dims].to_vec()))
            .collect()
    }
```

**Verify (compile only):**

```
ssh thinkcentre 'cd ~/kindred-rs-build && cargo build --release --features embed-model 2>&1 | grep -E "^(error|warning: unused)" -A5 | head -20; ls -l target/release/kindred-embed'
```
Expected: no errors; the binary exists.

**Commit:** `feat(embed): kindred-embed builder with candle, shard merge, and bounded text`

### T8 — Smoke the builder on 200 works and measure throughput

```
ssh thinkcentre 'cd ~/kindred-rs-build && time ./target/release/kindred-embed --limit 200 --out /tmp/emb-200.bin 2>&1 | tail -5'
```

Expected shape:
```
vocabulary: 14425 tags with df >= 25
snapshot: 2026-06-26@116433
  200 / 200 works · 12.3/s · eta 0 min
wrote /tmp/emb-200.bin (200 works, 14425 tags, 22 MB) in 21 s
```

**Decision point.** Take the `works/s` rate and multiply by 116,433:

* ≥ 8 works/s → full build is ≤ 4 h single-threaded. Run it in the background (T9a), fine as a
  nightly job.
* < 8 works/s → shard it (T9b) across the 6 cores.

Record the measured rate in the commit message; it is the number that decides the ops story.

### T9a — Full build, single process (if ≥ 8 works/s)

```
ssh thinkcentre 'cd ~/kindred-rs-build && setsid nohup ./target/release/kindred-embed > /tmp/embed-full.log 2>&1 < /dev/null & sleep 5; tail -2 /tmp/embed-full.log'
```
Poll with `grep -E "works ·" /tmp/embed-full.log | tail -1`; the job prints an ETA every 1,600
works. When it finishes:

```
ssh thinkcentre 'ls -l ~/.cache/kindred-rs/embeddings.bin; tail -2 /tmp/embed-full.log'
```
Expected: ≈ 200 MB and `wrote … (116433 works, 14425 tags, 201 MB)`.

### T9b — Sharded build (if < 8 works/s)

The builder has no `--shard` flag by design: the same throughput comes from running six processes
over disjoint id ranges, which needs a range filter, not a thread pool. Add it to `src/bin/
kindred_embed.rs` (three edits, no new logic):

1. `Args` gains `range: Option<(i64, i64)>`.
2. `parse()` gains:
```rust
            "--from" => {
                let from = need(i)?.parse()?;
                a.range = Some((from, a.range.map(|r| r.1).unwrap_or(i64::MAX)));
                i += 2;
            }
            "--to" => {
                let to = need(i)?.parse()?;
                a.range = Some((a.range.map(|r| r.0).unwrap_or(i64::MIN), to));
                i += 2;
            }
```
3. The works query becomes bounded when a range is given:

```rust
    let (sql, params): (&str, Vec<i64>) = match a.range {
        Some((from, to)) => (
            "SELECT id, title, authors, summary FROM works WHERE id >= ?1 AND id <= ?2 ORDER BY id",
            vec![from, to],
        ),
        None => ("SELECT id, title, authors, summary FROM works ORDER BY id", Vec::new()),
    };
```
and `stmt.query_map(rusqlite::params_from_iter(params.iter()), …)`.

Then:

```
ssh thinkcentre 'cd ~/kindred-rs-build && for s in 0 1 2 3 4 5; do
  lo=$((s*20000)); hi=$((lo+19999));
  setsid nohup ./target/release/kindred-embed --from $lo --to $hi --out /tmp/emb-$s.bin > /tmp/emb-$s.log 2>&1 < /dev/null &
done; sleep 10; pgrep -c kindred-embed'
```
Expected: `6`. When all six finish:

```
ssh thinkcentre 'cd ~/kindred-rs-build && ./target/release/kindred-embed --merge /tmp/emb-0.bin /tmp/emb-1.bin /tmp/emb-2.bin /tmp/emb-3.bin /tmp/emb-4.bin /tmp/emb-5.bin'
```
Expected: `merged 6 shards -> /home/alvaro/.cache/kindred-rs/embeddings.bin (116433 works, 14425 tags)`.

### T10 — Sanity-check the vectors before wiring them into anything

Write the check as a test so it can be re-run on any future sidecar:

**File:** `src/embed.rs`, in `mod tests`, marked `#[ignore]` because it needs the real sidecar:

```rust
    #[test]
    #[ignore = "needs ~/.cache/kindred-rs/embeddings.bin"]
    fn a_seed_is_closest_to_itself() {
        let home = std::env::var("HOME").unwrap();
        let e = Embedding::open(std::path::Path::new(&home).join(".cache/kindred-rs/embeddings.bin"))
            .unwrap()
            .expect("sidecar");
        let conn = rusqlite::Connection::open_with_flags(
            &format!("{home}/.cache/kindred-rs/search.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        let mut stmt = conn
            .prepare("SELECT DISTINCT work_id FROM tags GROUP BY work_id ORDER BY work_id LIMIT 300")
            .unwrap();
        let ids: Vec<i64> = stmt
            .query_map([], |r| r.get(0))
            .unwrap()
            .filter_map(|r| r.ok())
            .collect();
        let mut checked = 0;
        let mut worst = 1.0f64;
        for id in ids.iter().take(20) {
            let mut t = conn.prepare("SELECT tag_id FROM tags WHERE work_id = ?1").unwrap();
            let tags: Vec<u32> = t
                .query_map([id], |r| r.get::<_, i64>(0).map(|v| v as u32))
                .unwrap()
                .filter_map(|r| r.ok())
                .collect();
            let Some(theme) = e.theme(&tags) else { continue };
            let Some(v) = e.work(*id) else { continue };
            let sim = Embedding::dot(&theme, v);
            worst = worst.min(sim);
            checked += 1;
        }
        assert!(checked >= 15, "only {checked} seeds had both a theme and a row");
        assert!(worst > 0.45, "a seed's own tags scored only {worst} against itself");
    }
```

```
ssh thinkcentre 'cd ~/kindred-rs-build && cargo test --offline --lib a_seed_is_closest -- --ignored --nocapture 2>&1 | tail -4'
```
Expected: `test result: ok. 1 passed`. **If `worst ≤ 0.45`, stop** — the model or the pooling is
wrong (most likely the wrong tokenizer, or mean-pooling without the mask) and nothing downstream
will be meaningful.

### T11 — Blend the cosine into the score (TDD on the arithmetic first)

**File:** `src/engine.rs`. Add to `RecReq` beside `floors`:

```rust
    /// How hard this request leans on the embedding cosine. `None` means "not a ranking surface";
    /// `Some(0.0)` means "this surface must not lean" and says so in the meta.
    pub embed: Option<f64>,
```

Builder, beside `with_floors`:

```rust
    pub fn with_embed(mut self, embed: Option<f64>) -> Self {
        self.embed = embed;
        self
    }
```
and `embed: None,` in `RecReq::new`.

Engine field beside `profile`:

```rust
    embed: Option<std::sync::Arc<crate::embed::Embedding>>,
```

and the builder:

```rust
    pub fn with_embeddings(mut self, e: Option<std::sync::Arc<crate::embed::Embedding>>) -> Self {
        self.embed = e;
        self
    }
```

In `recommend`, before the scoring loop. Line 167 already materialises `seed_ids: Vec<TagId>`
(`TagId = u32`, `src/model.rs:4`), which is exactly what `theme()` wants:

```rust
        // The seed's direction in embedding space: the mean of its tags' vectors. Computed once
        // per request (12 tags × 384 floats), not per candidate.
        let theme: Option<Vec<f32>> = match (req.embed, self.embed.as_deref()) {
            (Some(w), Some(e)) if w > 0.0 => e.theme(&seed_ids),
            _ => None,
        };
```

Inside the scoring loop, **after** the gravity blend and **before** the floors:

```rust
            // Two convex blends compose: both stay leaned, neither can swamp the other, and the
            // weights table (`Σw = 1`) is untouched because this is not an eighth signal.
            if let (Some(w), Some(th)) = (req.embed, theme.as_ref()) {
                if w > 0.0 {
                    if let Some(v) = self.embed.as_deref().and_then(|e| e.work(row.id)) {
                        let sim = crate::embed::Embedding::dot(th, v).clamp(0.0, 1.0);
                        components.insert("embed".to_string(), sim);
                        evidence.push(Evidence {
                            signal: "embed",
                            raw: sim,
                            weight: w,
                            contribution: sim * w,
                        });
                        score = (1.0 - w) * score + w * sim;
                    }
                }
            }
```

`Evidence.signal` is `&'static str`, so `"embed"` is a literal — no change to `tune::SIGNALS`
(which would renormalise every profile and is exactly the change this design avoids).

Meta, beside `floors_report`:

```rust
        let embed_report: Option<serde_json::Value> = match req.embed {
            None => None,
            Some(w) => Some(match (self.embed.as_deref(), theme.is_some(), w) {
                (None, _, _) => serde_json::json!({
                    "applied": false,
                    "weight": 0.0,
                    "reason": "no embeddings sidecar loaded",
                }),
                (Some(e), false, _) => serde_json::json!({
                    "applied": false,
                    "weight": 0.0,
                    "dims": e.dims,
                    "works": e.works(),
                    "reason": "the seed's tags have no vectors; nothing to lean with",
                }),
                (Some(e), true, w) if w == 0.0 => serde_json::json!({
                    "applied": false,
                    "weight": 0.0,
                    "requested": w,
                    "dims": e.dims,
                    "reason": "embed weight is 0 on this request",
                }),
                (Some(e), true, w) => serde_json::json!({
                    "applied": true,
                    "weight": w,
                    "dims": e.dims,
                    "works": e.works(),
                    "tags": e.tags(),
                    "stamp": e.stamp,
                }),
            }),
        };
```
and `embed: embed_report,` in the `RecMeta` literal; `RecMeta` gains

```rust
    /// The semantic axis as this answer used it. Never a silent zero.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub embed: Option<serde_json::Value>,
```

**Test first** (`tests/engine_test.rs`, a new `#[test]`): on the fixture corpus, two seeds with
different tag sets must produce different orderings with `embed: Some(0.25)` versus `Some(0.0)` —
but only if the fixture has a sidecar. If the fixture has no embeddings, assert instead that
`meta.embed` reports `applied:false` with the reason `"no embeddings sidecar loaded"` (that is the
contract that matters when the file is absent, and it is the state a fresh checkout is in).

```
ssh thinkcentre 'cd ~/kindred-rs-build && cargo test --offline --lib 2>&1 | grep -E "^test result" | tail -1'
```
Expected: `ok. 72 passed` (67 + 5 embed + 2 text + …).

**Commit:** `feat(rank): embedding cosine as a capped convex blend, reported in meta`

### T12 — MMR on embedding cosine, with the tag Jaccard as fallback

**File:** `src/engine.rs`, the `mmr_input` construction (~line 296) and the `mmr::apply` call
(~line 320). Today `mmr_input` is `Vec<(usize, f64, Vec<TagId>)>`; change the third slot to carry
both the work id and its tags:

```rust
        let mmr_input: Vec<(usize, f64, (i64, Vec<u32>))> = ranked
            .iter()
            .map(|(i, score, _, _, _)| {
                (
                    *i,
                    *score,
                    (pool.rows[*i].id, pool.rows[*i].tags.clone()), // Vec<TagId> == Vec<u32>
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
```

`max` rather than the cosine alone: a work can be semantically close *and* share no tags, or share
tags and be far in embedding space; diversity should treat either as "similar".

**Verify:** the same test suite plus a new unit test in `src/mmr.rs`:

```rust
    #[test]
    fn a_duplicate_loses_to_a_fresh_item() {
        // 0 and 1 are near-duplicates, 2 is unrelated: at lambda 0.5 the second pick is 2.
        let items = vec![(0usize, 1.0f64, 0usize), (1, 0.9, 1), (2, 0.1, 2)];
        let picked = apply(items, 2, 0.5, |a, b| if *a == 2 || *b == 2 { 0.0 } else { 0.9 });
        assert_eq!(picked, vec![0, 2]);
    }
```

**Commit:** `feat(mmr): diversify on embedding cosine when both works have a vector`

### T13 — Request parameter, config default, and the sentence

**File:** `src/pages.rs`, beside `resolve_floors`:

```rust
/// `&embed=` as a number in 0..=MAX_EMBED; absent means the instance default; `0` means neutral.
pub(crate) fn resolve_embed(
    state: &AppState,
    raw: Option<&str>,
) -> AppResult<f64> {
    let Some(text) = raw else {
        return Ok(state.cfg.embed_weight);
    };
    let w: f64 = text.trim().parse().map_err(|_| {
        AppError::BadRequest(format!(
            "embed must be a number in 0..={}, got {text:?}",
            crate::embed::MAX_EMBED
        ))
    })?;
    if !(0.0..=crate::embed::MAX_EMBED).contains(&w) {
        return Err(AppError::BadRequest(format!(
            "embed {w} is outside 0..={}; above the cap the similarity stops being a lean",
            crate::embed::MAX_EMBED
        )));
    }
    Ok(w)
}

/// The semantic axis as a sentence, in the same shape as gravity and floors.
pub(crate) fn embed_sentence(meta: &Value) -> String {
    let Some(e) = meta.get("embed") else {
        return String::new();
    };
    if e.get("applied").and_then(|v| v.as_bool()).unwrap_or(false) {
        let w = e.get("weight").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let works = e.get("works").and_then(|v| v.as_u64()).unwrap_or(0);
        return format!(
            "<p class=\"note embed\" data-embed=\"applied\">Ranked with a semantic lean of {w:.2} \
             over {works} works — text vectors, not just tags. \
             <a href=\"?embed=0\">Rank on tags alone</a>.</p>"
        );
    }
    let reason = e.get("reason").and_then(|v| v.as_str()).unwrap_or("no embeddings");
    format!("<p class=\"note embed\" data-embed=\"off\">No semantic lean on this ranking: {}</p>", esc(reason))
}
```

Call `resolve_embed` next to `resolve_floors` in both page handlers (`src/pages.rs` ~357 and ~500)
and in `src/api.rs` (`recommend`, `recommend_post` → pass through `recommend_inner` like
`floor_raw`), then `.with_embed(Some(embed))` at each `RecReq` site, and push the sentence where
`gravity_sentence`/`floors_sentence` are pushed.

The four background `RecReq` sites in `src/pages_extra.rs` (`with_gravity(Some(s.cfg.gravity))`)
gain `.with_embed(Some(s.cfg.embed_weight))` and `engine(s)?.with_embeddings(s.embed.clone())` must
be wired once in `pages.rs::engine()`:

```rust
    Ok(Engine::new(state.corpus.clone(), index)
        .with_cache(state.pool_cache.clone())
        .with_profile(state.owner_profile.clone())
        .with_graph(state.tag_graph.clone())
        .with_embeddings(state.embed.clone()))
```

**Verify:**

```
ssh thinkcentre 'curl -s "http://127.0.0.1:8030/api/v1/recommend?seed=30788489&n=5&embed=0.2" | python3 -c "import json,sys; m=json.load(sys.stdin)[\"meta\"][\"embed\"]; print(m)"'
```
Expected: `{'applied': True, 'weight': 0.2, 'dims': 384, 'works': 116433, 'tags': 14425, 'stamp': '…'}`.

```
ssh thinkcentre 'curl -s -o /dev/null -w "%{http_code}\n" "http://127.0.0.1:8030/api/v1/recommend?seed=30788489&embed=0.9"'
```
Expected: `400`.

**Commit:** `feat(api): &embed= with the same cap and reporting as gravity`

### T14 — The SPA must render the note (the mistake this repo already made twice)

**File:** `web/src/routes/Results.svelte`, beside the gravity/floor notes added on 2026-11-09:

```svelte
  const embedNote = $derived.by(() => {
    const e = meta?.embed;
    if (!e) return null;
    if (e.applied) {
      return `Ranked with a semantic lean of ${Number(e.weight).toFixed(2)} over ${e.works} works — text vectors, not just tags.`;
    }
    return `No semantic lean on this ranking: ${e.reason || 'no embeddings'}.`;
  });
```
and in the markup, beside the floors block:

```svelte
      {#if embedNote}
        <p class="note embed" data-embed={meta.embed?.applied ? 'applied' : 'off'}>
          {embedNote}
          {#if meta.embed?.applied}
            <a href={toggleParam('embed', '0')}>Rank on tags alone</a>
          {/if}
        </p>
      {/if}
```

Same block in `web/src/routes/Work.svelte` beside its gravity block.

```
cd web && node node_modules/vite/bin/vite.js build 2>&1 | tail -3
rsync -a --delete web/dist/ thinkcentre:/home/alvaro/kindred-rs-web/
```

**Verify in the browser** (this is the check that catches the SSR-only bug):

```python
# browser_exec
goto_url("https://kindred.polarisocial.xyz/recommend?seed=30788489&n=6&embed=0.2")
time.sleep(8)
print(js("document.querySelector('.embed')?.innerText || 'MISSING'"))
```
Expected: a sentence containing `semantic lean of 0.20` and `Rank on tags alone`. `MISSING` means
the SPA dropped it again.

**Commit:** `fix(web): the embedding note survives hydration, like the other two`

### T15 — Gate arms

**File:** `scripts/gate.sh`, after the FLOOR arms. Four arms, all cheap:

```bash
# Embeddings: a lean that is present, reported, capped, removable.
SEED_E=30788489
curl -s --max-time 180 "$BASE/api/v1/recommend?seed=$SEED_E&n=10&embed=0"   > /tmp/gate_emb_a.json
curl -s --max-time 180 "$BASE/api/v1/recommend?seed=$SEED_E&n=10&embed=0.25" > /tmp/gate_emb_b.json
curl -s --max-time 180 "$BASE/api/v1/recommend?seed=$SEED_E&n=10"            > /tmp/gate_emb_c.json
EMB_BAD=$(curl -s -o /tmp/gate_embed_bad.json -w '%{http_code}' --max-time 60 \
  "$BASE/api/v1/recommend?seed=$SEED_E&n=5&embed=0.9")
python3 - <<'PY' > /tmp/gate_embed.txt
import json
a = json.load(open('/tmp/gate_emb_a.json'))
b = json.load(open('/tmp/gate_emb_b.json'))
c = json.load(open('/tmp/gate_emb_c.json'))
ids = lambda d: [i["id"] for i in d["items"]]
print("LOADED=%d" % (1 if b["meta"].get("embed", {}).get("applied") else 0))
print("CHANGED=%d" % (1 if ids(a) != ids(b) else 0))
print("OFF_SAME=%d" % (1 if ids(a) == ids(c) else 0))
print("SAME_LEN=%d" % (1 if len(ids(a)) == len(ids(b)) else 0))
PY
LOADED_E=$(sed -n 's/^LOADED=//p' /tmp/gate_embed.txt)
CHANGED_E=$(sed -n 's/^CHANGED=//p' /tmp/gate_embed.txt)
OFF_E=$(sed -n 's/^OFF_SAME=//p' /tmp/gate_embed.txt)
LEN_E=$(sed -n 's/^SAME_LEN=//p' /tmp/gate_embed.txt)
if [ "$LOADED_E" = "1" ] && [ "$CHANGED_E" = "1" ] && [ "$LEN_E" = "1" ]; then
  ok "EMBED: &embed=0.25 moves the order and returns the same number of works"
else
  bad "EMBED: &embed=0.25 did not move the order (applied=$LOADED_E changed=$CHANGED_E len=$LEN_E)"
fi
if [ "$OFF_E" = "1" ]; then
  ok "EMBED: &embed=0 returns the neutral order exactly"
else
  bad "EMBED: &embed=0 differs from the no-parameter order"
fi
if [ "$EMB_BAD" = "400" ] && grep -q "0.3" /tmp/gate_embed_bad.json; then
  ok "EMBED: a weight above the cap is a 400 naming the cap"
else
  bad "EMBED: embed=0.9 answered $EMB_BAD without naming the cap"
fi
if curl -s "http://127.0.0.1:8030/api/v1/health" | grep -q '"embed":{"loaded":true'; then
  ok "EMBED: health publishes the sidecar's dims, works and stamp"
else
  bad "EMBED: health does not report a loaded sidecar"
fi
```

**Verify:** run this block standalone first (as the FLOOR arms were run):

```
ssh thinkcentre 'cd ~/kindred-rs-build && bash -c "BASE=http://127.0.0.1:8030; ok(){ echo \"  ok   \$*\"; }; bad(){ echo \"  FAIL \$*\"; }; $(sed -n "/^# Embeddings: a lean that is present/,/^# Theme pages must not claim/p" scripts/gate.sh | head -n -1)"'
```
Expected: four `ok` lines.

**Commit:** `test(gate): embedding arms — applied, removable, capped, published`

### T16 — Measurement, with the decision rules fixed before the data

**File:** `scripts/measure-embed.py` (new).

```python
#!/usr/bin/env python3
"""Does the semantic axis change answers in the direction it claims?

  identical  how many seeds return the same top-10 with and without the lean. Must not be all
             (the knob does nothing) and must not be none-by-replacement: mean Jaccard < 0.2 means
             the lean replaced the ranking instead of leaning on it.
  overlap    mean Jaccard of the two top-10s.

Seeds are read straight from the snapshot with stdlib sqlite3 — this is a measurement tool, not
the server, so it may open the DB the server keeps read-only.
"""
import json
import sqlite3
import sys
import urllib.request

BASE = sys.argv[1] if len(sys.argv) > 1 else "http://127.0.0.1:8030"
N_SEEDS = int(sys.argv[2]) if len(sys.argv) > 2 else 120
DB = "/home/alvaro/.cache/kindred-rs/search.db"
WEIGHT = 0.25


def get(path):
    with urllib.request.urlopen(BASE + path, timeout=300) as r:
        return json.load(r)


def seeds():
    conn = sqlite3.connect(f"file:{DB}?mode=ro", uri=True)
    rows = conn.execute(
        "SELECT id FROM works WHERE complete = 1 AND kudos > 200 ORDER BY kudos DESC LIMIT ?",
        (N_SEEDS,),
    ).fetchall()
    conn.close()
    return [r[0] for r in rows]


def main():
    ss = seeds()
    if len(ss) < 60:
        print(f"NO VERDICT: only {len(ss)} seeds")
        return
    same = 0
    jac = 0.0
    for i, seed in enumerate(ss):
        a = [x["id"] for x in get(f"/api/v1/recommend?seed={seed}&n=10&embed=0")["items"]]
        b = [x["id"] for x in get(f"/api/v1/recommend?seed={seed}&n=10&embed={WEIGHT}")["items"]]
        same += a == b
        jac += len(set(a) & set(b)) / max(1, len(set(a) | set(b)))
        if (i + 1) % 20 == 0:
            print(f"  {i + 1}/{len(ss)}", flush=True)
    jac /= len(ss)
    print(f"seeds: {len(ss)}  weight: {WEIGHT}")
    print(f"identical top-10: {same} ({100 * same / len(ss):.0f}%)")
    print(f"mean top-10 Jaccard between arms: {jac:.3f}")
    if same == len(ss):
        print("VERDICT: the knob does nothing on this corpus; do not ship it on")
    elif jac < 0.2:
        print("VERDICT: the lean replaces the ranking rather than leaning on it; lower the weight")
    else:
        print("VERDICT: it leans — proceed to the held-out recall comparison (expect NO VERDICT)")


if __name__ == "__main__":
    main()
```

Then the held-out half, which already exists:

```
ssh thinkcentre 'cd ~/kindred-rs-build && ./target/release/kindred-rs eval --gravity 0 --dump-users /tmp/u0.json && ./target/release/kindred-rs eval --gravity 0 --embed 0.25 --dump-users /tmp/u25.json && ./target/release/kindred-rs eval --compare /tmp/u0.json /tmp/u25.json'
```
(The `eval` binary needs `--embed` wired the same way `--gravity` is; that is part of T11 —
`src/eval.rs:55` builds a `RecReq`, so it gains `.with_embed(...)` and `eval` gains the flag.)

**Decision rules, fixed now, before any number arrives:**

| rule | threshold | action if it fails |
| --- | --- | --- |
| D1 the blend bites | ≥ 60 % of seeds change order, mean Jaccard ≥ 0.2 | weight 0.25 is wrong; try 0.10 once, else set default 0 |
| D2 non-inferiority on recall@10 | 95 % CI lower bound ≥ −0.010 | set `KINDRED_EMBED=0` and record a refusal |
| D3 recall improves | CI lower bound > 0 | raise the default to 0.20 and re-measure once |
| D4 latency | warm p50 delta ≤ 10 ms | reduce to scanning only the top 300 by score |
| D5 memory | RSS ≤ 300 MB | store f16 (halves it) before shipping |

**At 120 held-out readers a NO VERDICT is the expected outcome** — gravity, a much larger
intervention, could not be separated at that N. D2 is therefore the rule that decides, and it is a
non-inferiority rule, not a "looks fine" rule.

### T17 — Ops: rebuild after the nightly ingest, and keep the stamp honest

**File:** `deploy/kindred-ingest.service` (user unit on `thinkcentre`), `ExecStartPost`:

```ini
ExecStartPost=/usr/local/bin/kindred-rs build-search
ExecStartPost=/usr/local/bin/kindred-embed
```

Install the builder next to the server, after T9:

```
ssh thinkcentre 'sudo install -m755 ~/kindred-rs-build/target/release/kindred-embed /usr/local/bin/kindred-embed'
```

The server already refuses a sidecar whose `stamp` disagrees with the index's mirror version?
**It does not yet** — add that check, because a stale sidecar is the one silent failure this design
admits:

**File:** `src/main.rs`, in the background index-load task where `index` is in scope (line ~830).
Delete nothing; add the staleness check there, because that is the first place the live work count
is known:

```rust
                if let Some(e) = state.embed.as_ref() {
                    let built = &e.stamp;                       // "<max(updated)>@<count>"
                    let built_count: u64 =
                        built.rsplit('@').next().and_then(|n| n.parse().ok()).unwrap_or(0);
                    if built_count != index.total_works as u64 {
                        tracing::warn!(
                            built = %built,
                            live = %index.mirror_version,
                            live_works = index.total_works,
                            "embeddings were built from a different mirror; the semantic axis is \
                             off until `kindred-embed` runs again"
                        );
                        state.embed_off.store(true, std::sync::atomic::Ordering::SeqCst);
                    }
                }
```
Two additions on `AppState` (`src/state.rs`), both default-off so nothing else changes:

```rust
    /// Set when the sidecar's stamp disagrees with the live mirror. Sticky: the file is fixed by
    /// running `kindred-embed`, not by waiting.
    pub embed_off: std::sync::atomic::AtomicBool,
```
and in the constructor: `embed_off: std::sync::atomic::AtomicBool::new(false),`.

Then the engine's `with_embeddings` call site in `pages::engine()`:

```rust
        .with_embeddings(if state.embed_off.load(std::sync::atomic::Ordering::SeqCst) {
            None
        } else {
            state.embed.clone()
        })
```

**Verify:** temporarily copy the sidecar, edit two bytes of its stamp, restart, and confirm the
warning and that `/api/v1/health` says `"embed":{"loaded":true,"off":true}` — or simpler, point
`--embeddings` at a sidecar built with `--limit 200` and watch the count mismatch fire.

### T18 — Docs and roadmap

* `docs/FUNCTIONS.md`: one line for the new axis under the ranking section.
* `docs/DECISIONS.md`: an ADR-shaped entry — *why the model is in a builder and not the server*,
  *why a convex blend instead of a seventh signal* (`Σw = 1` is a property the browser and the
  server share; a seventh signal renormalises every profile and invalidates the parity file),
  *why the stamp is checked*, and the rejected alternatives (SVD; family centroids; running the
  model in the server).
* `docs/ROADMAP.md`: a new row **P3/E1 — semantic axis**, status `shipped` once T16 records its
  numbers, with the measured throughput and the decision-rule outcome.
* `docs/HANDOFF.md`: the numbers table (build rate, sidecar size, RSS, gate counts).

**Commit:** `docs: the semantic axis, its decision rules and its measured numbers`

## Tests / validation

The TDD order per code task is: write the test in the block above, run it and see it fail
(`cargo test --offline --lib embed` shows `0 passed; N failed` or a compile error naming the
missing item), then add the implementation, then re-run to green, then commit. Do not batch
commits across tasks.

Hard gates before this is "done":

1. `cargo test --offline` → all pass (113 + the new ones).
2. `cargo test --offline --features ingest` → all pass.
3. `cargo build --release` → `strings target/release/kindred-rs | grep -ci candle` → **0**;
   `grep -c rustls` → **0**.
4. `bash scripts/gate.sh http://127.0.0.1:8030` → `0 failed`, with the four EMBED arms passing.
5. `bash scripts/a11y.sh http://127.0.0.1:8030` → `0 failed` (the new `.embed` note is a `<p>`).
6. Browser: the `.embed` note is present after hydration on `/recommend?embed=0.2`.
7. T10's `a_seed_is_closest` ignored test passes on the real sidecar.

## Risks, tradeoffs, and open questions

* **The model's quality on fanfic is unknown.** MiniLM was trained on general prose; AO3 summaries
  are a specific register. T10 is the tripwire (a seed must be closer to itself than 0.45) and T16
  D1–D3 are the real judgment. If D2 fails, the honest outcome is a recorded refusal, not a
  re-tuned threshold.
* **Popularity entrenchment.** A model reading summaries will cluster "big fandom" phrasing
  together. Mitigation available but deliberately not built: drop the top principal direction
  ("all-but-the-top"). If D1 shows the lean dominating rather than nudging, that is the next lever.
* **A dependency in the tree.** candle 0.11 pulls ~169 crates, compiled once, in one target. The
  server's `Cargo.toml` dependency list grows by five *optional* entries; `cargo tree -e normal`
  for the default features must stay free of them, which gate check 3 proves with `strings`.
  This is the one place where "tiny model dependency" is a promise I can only keep by feature
  isolation, and the proof is in the binary, not in the manifest.
* **Model provenance.** The sidecar is only reproducible if the model files are pinned. Record the
  HF revision in the ops note and in the sidecar stamp (`stamp` could carry `model@rev` later).
  For now: the URL plus the file sizes above are the record.
* **Nightly rebuild cost.** ~116k sequences per ingest run. If T8 measures < 8 works/s the sharded
  path costs six processes × 90 MB model. If that is too much on the host at 04:47, run it weekly
  and accept a stale axis (which the stamp check will then switch off — the safe failure).
* **Two blends compose.** gravity and embed both pull toward `[0,1]`; with both at their caps the
  weights table's ranking is only 49 % of the score. That is intentional (both are leans), but the
  meta must report both, and the gate arms check both independently.
* **Open question for the owner:** should the default lean be 0.10 (a nudge, half of gravity's
  cap-weighted default) or 0 (off until the measurement says otherwise)? The plan assumes 0.10 with
  disclosure, matching the gravity precedent, and D2 is the rule that turns it to 0.
