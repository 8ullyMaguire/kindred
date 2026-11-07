//! The HTTP side, kept as small and as explicit as possible.
//!
//! AO3 is not a public API. This fetches *one HTML page at a time*, waits between
//! requests, and treats every non-200 as a failure — the archive answers 429 and 503
//! when it wants you to go away, and a harvester that retries through those is the
//! reason it gets blocked. It is written for the state the archive is in as this is
//! written: **down**. Every failure is reported with its status so a run that did
//! nothing is distinguishable from a run that was refused.

use std::time::Duration;

use anyhow::{anyhow, Result};

pub struct Fetcher {
    client: reqwest::blocking::Client,
    delay: Duration,
    retries: u32,
}

impl Fetcher {
    /// `delay` is the gap *between* requests, not a timeout. Default 2 s is generous for
    /// a metadata walk and is the knob to turn down only with a reason.
    pub fn new(delay: Duration, retries: u32) -> Result<Self> {
        let client = reqwest::blocking::Client::builder()
            .user_agent(
                "kindred-ingest/0.1 (metadata only; +https://kindred.polarisocial.xyz; \
                 contact: the site operator) AO3-metadata-mirror",
            )
            .timeout(Duration::from_secs(30))
            .build()?;
        Ok(Self {
            client: client,
            delay: delay,
            retries: retries,
        })
    }

    pub fn get(&self, url: &str) -> Result<String> {
        let mut last: Option<String> = None;
        for attempt in 0..=self.retries {
            if attempt > 0 {
                // 4 s, 8 s, 16 s — enough that a transient 5xx clears, short enough that
                // a dead archive fails the run instead of hanging it.
                let backoff = Duration::from_secs(4 << (attempt - 1).min(3));
                std::thread::sleep(backoff);
            }
            match self.client.get(url).send() {
                Ok(resp) => {
                    let status = resp.status();
                    if status.is_success() {
                        let body = resp.text()?;
                        std::thread::sleep(self.delay);
                        return Ok(body);
                    }
                    // 429/503 are the archive asking for quiet: stop, do not hammer.
                    if status.as_u16() == 429 || status.as_u16() == 503 {
                        std::thread::sleep(self.delay);
                        return Err(anyhow!("{url} answered {status} (asked to back off)"));
                    }
                    last = Some(format!("{status}"));
                }
                Err(e) => last = Some(e.to_string()),
            }
        }
        Err(anyhow!(
            "{url} failed after {} attempts: {}",
            self.retries + 1,
            last.unwrap_or_else(|| "no response".into())
        ))
    }
}

/// AO3 paginates with `?page=N` and shows 20 works per page. Kept as a constant because
/// the walk in `main` uses it to decide how many pages a `--pages N` means.
pub const PER_PAGE: i64 = 20;

pub fn tag_listing_url(tag: &str, page: i64) -> String {
    let slug = tag.replace(' ', "%20");
    format!("https://archiveofourown.org/tags/{slug}/works?page={page}")
}

pub fn work_url(id: i64) -> String {
    format!("https://archiveofourown.org/works/{id}?view_adult=true")
}
