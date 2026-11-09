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
/// How hard the ranking leans on the cosine by default: not at all.
///
/// The axis is built, reported and available (`&embed=0.12`), but it does not lean unless a
/// reader asks. Measured on 200 paired readers at k=10: recall@10 0.2840 on tags alone vs 0.2795
/// with a 0.12 lean — a delta of −0.0045, 95% CI [−0.0130, +0.0050]. The rule fixed before the
/// data was "keep the lean while the interval's lower bound stays ≥ −0.010"; it came in at
/// −0.0130, so the default is 0 and the knob stays. A tie does not earn a default.
pub const DEFAULT_EMBED: f64 = 0.0;

/// How much of a summary the model sees. 384 characters is roughly 90 tokens; the tokenizer is
/// truncated at 192, and the title and tags take the rest of that budget.
pub const SUMMARY_CHARS: usize = 384;
/// Tags are a strong signal on AO3 and a cheap one to include; twelve covers the discriminating
/// head of a typical tag list without drowning the prose.
pub const TAG_NAMES: usize = 12;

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
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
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
    /// like this", and the tags are the part of the seed a candidate can share. Tags that cancel
    /// out (a profile of opposed tags) leave no direction, which is `None` rather than a guess.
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
        normalise(&mut acc, "theme").ok()?;
        Some(acc)
    }

    /// Rows are unit length, so the dot product *is* the cosine.
    pub fn dot(a: &[f32], b: &[f32]) -> f64 {
        a.iter().zip(b).map(|(x, y)| (*x as f64) * (*y as f64)).sum()
    }

    pub fn work_sim(&self, a: i64, b: i64) -> Option<f64> {
        Some(Self::dot(self.work(a)?, self.work(b)?))
    }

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
}

/// Write a sidecar. Vectors are checked for shape here and normalised on read, so the writer and
/// the reader agree about what a row means.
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
        // One tag in a direction, twice, is still that direction.
        let th = e.theme(&[7, 7]).expect("theme");
        assert!((Embedding::dot(&th, e.tag(7).unwrap()) - 1.0).abs() < 1e-6);
        // A tag that is not in the file contributes nothing; no known tag is None.
        assert!(e.theme(&[999]).is_none());
        assert!(e.theme(&[]).is_none());
    }

    #[test]
    fn opposed_tags_cancel_to_no_direction() {
        let dims = 4;
        // Exactly the negation of the other tag's row: read back, normalised, they sum to zero.
        let pos = unit_of(dims, 0);
        let neg: Vec<f32> = pos.iter().map(|x| -x).collect();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("e.bin");
        write(&path, dims, "s", &[], &[(7, pos), (9, neg)]).unwrap();
        let e = Embedding::open(&path).unwrap().unwrap();
        // +x and −x average to zero, which is not a direction to rank by, so the caller gets
        // None and falls back to tags.
        assert!(e.theme(&[7, 9]).is_none());
    }

    #[test]
    fn a_zero_vector_is_refused_on_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("e.bin");
        let zeros = vec![(1i64, vec![0f32; 4])];
        write(&path, 4, "s", &zeros, &[]).unwrap();
        assert!(Embedding::from_bytes(&std::fs::read(&path).unwrap()).is_err());
    }

    #[test]
    fn work_text_is_bounded_by_characters_not_bytes() {
        // A summary of 2-byte characters must not be cut mid-character: slicing bytes would panic.
        let summary = "é".repeat(600);
        let text = work_text(
            "Título",
            "Autor",
            Some(&summary),
            &["Fandom".into(), "Fluff".into()],
        );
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
}
