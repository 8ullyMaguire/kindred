//! `kindred-embed` — the only binary that links a model.
//!
//! Reads the search snapshot, writes one vector per work and one per tag into the sidecar that
//! the server reads (`src/embed.rs`). Runs on the build host, once per corpus version, never in a
//! request and never in the server binary: `cargo build --release` produces a `kindred-rs` with
//! no candle in it, which `strings target/release/kindred-rs | grep -ci candle` proves with a 0.
//!
//! Sharding is by id range rather than threads, so six processes share the work with no
//! concurrency code: `--from 0 --to 19999 --out /tmp/e0.bin` … then `--merge`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use candle_core::{DType, Device, Tensor};
use candle_nn::VarBuilder;
use candle_transformers::models::bert::{BertModel, Config as BertConfig};
use tokenizers::{PaddingParams, PaddingStrategy, Tokenizer, TruncationParams};

use kindred_rs::embed::{tag_text, work_text};

const MAX_TOKENS: usize = 192;

struct Args {
    snapshot: PathBuf,
    model: PathBuf,
    out: PathBuf,
    batch: usize,
    min_df: u32,
    limit: Option<usize>,
    range: Option<(i64, i64)>,
    no_tags: bool,
    with_tags: bool,
    merge: Vec<PathBuf>,
}

fn home() -> String {
    std::env::var("HOME").unwrap_or_else(|_| ".".into())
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
        snapshot: PathBuf::from(format!("{}/.cache/kindred-rs/search.db", home())),
        model: PathBuf::from(format!("{}/.cache/kindred-rs/model/minilm", home())),
        out: PathBuf::from(format!("{}/.cache/kindred-rs/embeddings.bin", home())),
        batch: 32,
        min_df: 25,
        limit: None,
        range: None,
        no_tags: false,
        with_tags: false,
        merge: Vec::new(),
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|x| x == "--help" || x == "-h") {
        println!(
            "kindred-embed [--snapshot PATH] [--model DIR] [--out PATH] [--batch N] \
             [--min-df N] [--limit N] [--from ID] [--to ID] [--merge FILE ...]"
        );
        std::process::exit(0);
    }
    let mut i = 0;
    while i < args.len() {
        let need = |i: usize| -> Result<&String> { args.get(i + 1).context("that flag needs a value") };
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
            "--from" => {
                let from: i64 = need(i)?.parse().context("--from wants an id")?;
                a.range = Some((from, a.range.map(|r| r.1).unwrap_or(i64::MAX)));
                i += 2;
            }
            "--to" => {
                let to: i64 = need(i)?.parse().context("--to wants an id")?;
                a.range = Some((a.range.map(|r| r.0).unwrap_or(i64::MIN), to));
                i += 2;
            }
            "--merge" => {
                i += 1;
                while i < args.len() && !args[i].starts_with("--") {
                    a.merge.push(PathBuf::from(&args[i]));
                    i += 1;
                }
            }
            "--no-tags" => {
                a.no_tags = true;
                i += 1;
            }
            "--with-tags" => {
                a.with_tags = true;
                i += 1;
            }
            other => bail!("unknown flag {other:?}; try --help"),
        }
    }
    Ok(a)
}

fn run(a: &Args) -> Result<()> {
    let started = std::time::Instant::now();
    let (model, tok, device) = load_model(&a.model)?;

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
    println!("vocabulary: {} tags with df >= {}", vocab.len(), a.min_df);

    let stamp = snapshot_stamp(&conn)?;
    println!("snapshot: {stamp}");

    // Works, in id order. A range bounds the pass; the tags are fetched per work with one
    // prepared statement, which is 116k lookups of one indexed row each (~5 s in total).
    let mut works_meta: Vec<(i64, String, String, Option<String>)> = Vec::new();
    {
        let (sql, params): (&str, Vec<i64>) = match a.range {
            Some((from, to)) => (
                "SELECT id, title, authors, summary FROM works WHERE id >= ?1 AND id <= ?2 ORDER BY id",
                vec![from, to],
            ),
            None => ("SELECT id, title, authors, summary FROM works ORDER BY id", Vec::new()),
        };
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(params.iter()), |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2).unwrap_or_default(),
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
    println!("works: {}", works_meta.len());
    let t_works = std::time::Instant::now();

    let mut work_vecs: Vec<(i64, Vec<f32>)> = Vec::with_capacity(works_meta.len());
    {
        let mut stmt = conn.prepare("SELECT name FROM tags WHERE work_id = ?1 LIMIT 40")?;
        let chunk_owned: Vec<(i64, String, String, Option<String>)> = works_meta.clone();
        for chunk in chunk_owned.chunks(a.batch) {
            let mut texts = Vec::with_capacity(chunk.len());
            for (id, title, authors, summary) in chunk {
                let mut tags: Vec<String> = Vec::new();
                let rows = stmt.query_map([id], |r| r.get::<_, String>(0))?;
                for r in rows {
                    tags.push(r?);
                }
                texts.push(work_text(title, authors, summary.as_deref(), &tags));
            }
            let vecs = embed_batch(&model, &tok, &texts, &device)?;
            for ((id, _, _, _), v) in chunk.iter().zip(vecs) {
                work_vecs.push((*id, v));
            }
            if work_vecs.len() % (a.batch * 50) == 0 {
                let elapsed = started.elapsed().as_secs_f64();
                let rate = work_vecs.len() as f64 / elapsed.max(0.001);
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
    }

    eprintln!(
        "  works: {} in {:.0} s ({:.1}/s)",
        work_vecs.len(),
        t_works.elapsed().as_secs_f64(),
        work_vecs.len() as f64 / t_works.elapsed().as_secs_f64().max(0.001)
    );

    // Tag vectors only in the full pass: a shard that also wrote tags would make the merge
    // pick duplicates, and tags are cheap enough (14k texts) to embed once in the merge owner.
    let mut tag_vecs: Vec<(u32, Vec<f32>)> = Vec::new();
    if !a.no_tags && (a.range.is_none() || a.with_tags) {
        let t_tags = std::time::Instant::now();
        for chunk in vocab.chunks(a.batch) {
            let texts: Vec<String> = chunk.iter().map(|(_, name)| tag_text(name)).collect();
            let vecs = embed_batch(&model, &tok, &texts, &device)?;
            for ((id, _), v) in chunk.iter().zip(vecs) {
                tag_vecs.push((*id, v));
            }
        }
        eprintln!(
            "  tags: {} in {:.0} s",
            tag_vecs.len(),
            t_tags.elapsed().as_secs_f64()
        );
    }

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
    tok: &Tokenizer,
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
    let mask_t = Tensor::from_vec(mask, (b, len), device)?;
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

/// Merge sidecars produced by parallel shards into one file, tagging once.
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
    works.dedup_by_key(|(id, _)| *id);
    tags.sort_by_key(|(id, _)| *id);
    tags.dedup_by_key(|(id, _)| *id);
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
