//! Full-mirror tag association: the head, and the pair counts over it.
//!
//! The stored `cooccurrence_edges` table cannot answer "does this pair appear
//! more or less often than chance": it was built over 20,262 works (17% of the
//! mirror) and it stores each pair in ONE direction. Both facts are invisible
//! from a page that prints a number.
//!
//! This module computes the real thing over the whole mirror, restricted to the
//! head (tags with ≥200 works: 2,232 of 650,003), which is the only tag set for
//! which "expected co-occurrence" is above 1 for a typical seed. The matrix is
//! 10 MB of u32 — small enough to keep resident, and a binary sidecar so a
//! restart does not pay for it.
//!
//! Building is a single sequential pass over `work_tags` (~30 s idle, minutes on
//! a loaded host), so it happens lazily on the first request that needs it,
//! never during startup: a batch job must not be able to hold the site at 503.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::corpus::Corpus;
use crate::error::AppResult;
use crate::model::TagId;

const HEAD_MAGIC: &[u8; 8] = b"KHEAD001";
/// Tags with fewer works than this never enter the head: with under one expected
/// shared work, a ratio is noise dressed as a finding.
pub const HEAD_MIN_SUPPORT: u32 = 200;
/// Cap so the dense triangle stays ~10 MB (3,000² × 4 B / 2 ≈ 18 MB worst case).
pub const HEAD_MAX: usize = 3000;

/// Index of (i, j) in the dense upper triangle of an n×n matrix, i ≤ j.
fn tri(i: u32, j: u32, n: usize) -> usize {
    let n = n as u64;
    let i = i as u64;
    let j = j as u64;
    (i * n - i * i.saturating_sub(1) / 2 + (j - i)) as usize
}

#[derive(Debug)]
pub struct HeadMatrix {
    /// (tag id, works carrying it), biggest first. Index positions are the
    /// matrix coordinates.
    pub head: Vec<(TagId, u32)>,
    pos: HashMap<TagId, u32>,
    co: Vec<u32>,
    /// When it was built, for the page's provenance line.
    pub built_at: String,
    pub pairs: usize,
}

impl HeadMatrix {
    pub fn new(head: Vec<(TagId, u32)>, co: Vec<u32>, pairs: usize) -> Self {
        let pos = head
            .iter()
            .enumerate()
            .map(|(i, (id, _))| (*id, i as u32))
            .collect();
        Self {
            head,
            pos,
            co,
            built_at: chrono_like_now(),
            pairs,
        }
    }

    pub fn contains(&self, id: TagId) -> bool {
        self.pos.contains_key(&id)
    }

    /// Full-mirror co-occurrence count (0 when either tag is out of the head).
    pub fn co(&self, a: TagId, b: TagId) -> u32 {
        let (Some(i), Some(j)) = (self.pos.get(&a).copied(), self.pos.get(&b).copied()) else {
            return 0;
        };
        let (i, j) = if i <= j { (i, j) } else { (j, i) };
        self.co.get(tri(i, j, self.head.len())).copied().unwrap_or(0)
    }

    /// observed / expected, `expected = a·b/N`.
    pub fn lift(&self, a: TagId, b: TagId, n_works: f64) -> Option<(f64, f64, u32)> {
        let (Some(ai), Some(bi)) = (self.pos.get(&a).copied(), self.pos.get(&b).copied()) else {
            return None;
        };
        let sa = self.head[ai as usize].1 as f64;
        let sb = self.head[bi as usize].1 as f64;
        let expected = sa * sb / n_works;
        if expected < 1.0 {
            return None;
        }
        let co = self.co(a, b);
        Some((co as f64 / expected, expected, co))
    }
}

fn chrono_like_now() -> String {
    // Seconds since the epoch, formatted as a date without pulling in chrono.
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = secs / 86_400;
    // Civil-from-days (Howard Hinnant's algorithm), enough for a provenance line.
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

pub fn sidecar_path(cache_file: &Path) -> PathBuf {
    let mut p = cache_file.to_path_buf();
    let name = p
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "index".into());
    p.set_file_name(format!("{name}.head.bin"));
    p
}

/// Load the sidecar if it matches the head and the corpus fingerprint.
pub fn load(
    cache_file: &Path,
    head: &[(TagId, u32)],
    corpus_len: u64,
    corpus_works: u64,
    corpus_max_id: i64,
) -> AppResult<Option<HeadMatrix>> {
    let n = head.len();
    if n == 0 {
        return Ok(None);
    }
    let Ok(bytes) = std::fs::read(sidecar_path(cache_file)) else {
        return Ok(None);
    };
    let ok_header = bytes.len() >= 36
        && &bytes[0..8] == HEAD_MAGIC
        && u64::from_le_bytes(bytes[8..16].try_into().unwrap()) == corpus_len
        && u64::from_le_bytes(bytes[16..24].try_into().unwrap()) == corpus_works
        && i64::from_le_bytes(bytes[24..32].try_into().unwrap()) == corpus_max_id
        && u32::from_le_bytes(bytes[32..36].try_into().unwrap()) as usize == n;
    if !ok_header {
        return Ok(None);
    }
    let body = 36 + n * 8;
    if bytes.len() < body {
        return Ok(None);
    }
    let ids_match = (0..n).all(|i| {
        let off = 36 + i * 8;
        u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap()) == head[i].0
            && u32::from_le_bytes(bytes[off + 4..off + 8].try_into().unwrap()) == head[i].1
    });
    if !ids_match {
        return Ok(None);
    }
    let cells = tri((n as u32).saturating_sub(1), (n as u32).saturating_sub(1), n) + 1;
    if bytes.len() < body + cells * 4 {
        return Ok(None);
    }
    let mut co = Vec::with_capacity(cells);
    for k in 0..cells {
        let off = body + k * 4;
        co.push(u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap()));
    }
    Ok(Some(HeadMatrix::new(head.to_vec(), co, 0)))
}

/// Build the matrix from scratch and write the sidecar. Slow (a full pass over
/// `work_tags`); callers run it on a background thread.
pub fn build(
    corpus: &Corpus,
    cache_file: &Path,
    head: Vec<(TagId, u32)>,
    corpus_len: u64,
    corpus_works: u64,
    corpus_max_id: i64,
) -> AppResult<HeadMatrix> {
    let n = head.len();
    let ids: Vec<u32> = head.iter().map(|(id, _)| *id).collect();
    let started = std::time::Instant::now();
    let pairs = corpus.head_cooccurrence(&ids)?;
    let cells = tri((n as u32).saturating_sub(1), (n as u32).saturating_sub(1), n) + 1;
    let mut co = vec![0u32; cells];
    for (i, j, c) in &pairs {
        if let Some(slot) = co.get_mut(tri(*i, *j, n)) {
            *slot = *c;
        }
    }
    tracing::info!(
        tags = n,
        pairs = pairs.len(),
        secs = started.elapsed().as_secs_f64(),
        "head co-occurrence built"
    );

    let mut bytes = Vec::with_capacity(36 + n * 8 + co.len() * 4);
    bytes.extend_from_slice(HEAD_MAGIC);
    bytes.extend_from_slice(&corpus_len.to_le_bytes());
    bytes.extend_from_slice(&corpus_works.to_le_bytes());
    bytes.extend_from_slice(&corpus_max_id.to_le_bytes());
    bytes.extend_from_slice(&(n as u32).to_le_bytes());
    for (id, support) in &head {
        bytes.extend_from_slice(&id.to_le_bytes());
        bytes.extend_from_slice(&support.to_le_bytes());
    }
    for c in &co {
        bytes.extend_from_slice(&c.to_le_bytes());
    }
    let path = sidecar_path(cache_file);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(&path, &bytes) {
        tracing::warn!(error = %e, path = %path.display(), "could not write head sidecar");
    }
    Ok(HeadMatrix::new(head, co, pairs.len()))
}

#[cfg(test)]
mod tests {
    use super::{sidecar_path, tri};

    /// Every (i ≤ j) pair must map to a distinct slot in range: an off-by-one
    /// here shifts every lift on the site, and nothing would look broken.
    #[test]
    fn triangle_indices_are_dense_and_unique() {
        for n in 1..40usize {
            let mut seen = std::collections::HashSet::new();
            for i in 0..n as u32 {
                for j in i..n as u32 {
                    let k = tri(i, j, n);
                    assert!(k < n * (n + 1) / 2, "n={n} ({i},{j}) -> {k}");
                    assert!(seen.insert(k), "n={n} ({i},{j}) collides at {k}");
                }
            }
            assert_eq!(seen.len(), n * (n + 1) / 2, "n={n} did not fill the triangle");
        }
    }

    #[test]
    fn sidecar_sits_beside_the_cache() {
        assert_eq!(
            sidecar_path(std::path::Path::new("/tmp/kindred/index-v1.json"))
                .to_str()
                .unwrap(),
            "/tmp/kindred/index-v1.json.head.bin"
        );
    }
}
