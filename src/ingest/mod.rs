//! Ingest — the writer half of the port, and the replacement for kindling.
//!
//! ## Why this is a separate binary and a feature
//!
//! `kindling` (Python/Flask, unit `kindling.service`) was archived on 2026-11-07. It had
//! been the only writer of `ao3_metadata.db` for the mirror's whole life, while the Rust
//! port served the file read-only and never noticed a change. With kindling gone, the
//! corpus needs a writer or it stops growing — so this module is that writer, and it is
//! the *only* one: the server binary cannot fetch anything, because it does not link an
//! HTTP client at all (see `Cargo.toml`'s `ingest` feature).
//!
//! ## The rules it keeps
//!
//! - **One writer.** The mirror is a single SQLite file in WAL mode. The server opens it
//!   read-only; this process owns every write. Two writers on one file is a way to lose
//!   data, not a way to go faster.
//! - **A zero is not an update.** AO3 renders a blurb without kudos when the work has
//!   none, and renders a *different* page shape when it is throttling or partially
//!   broken. An ingest that writes `kudos = 0` over `kudos = 42` loses data and calls it
//!   a refresh, so a parsed zero never overwrites a stored non-zero; the skip is counted
//!   and logged instead.
//! - **Tags are replaced, not merged.** An author editing tags is a real event, and
//!   `work_tags` rows are derived facts — the work's tag set is deleted and re-inserted
//!   in one transaction.
//! - **`first_seen` is ours, `last_updated` is the mirror's clock.** A re-ingest must not
//!   rewrite when we first saw a work; that is the only column that answers "how long
//!   have we known about this?".
//!
//! ## What it deliberately does not do
//!
//! It does not crawl users, series, collections or author pages; it does not fetch work
//! text; it does not touch `kindred.db`. Those were kindling's extra surface and none of
//! them is needed for a recommender over metadata.

pub mod fetch;
pub mod parse;
pub mod state;
pub mod store;

pub use fetch::Fetcher;
pub use parse::WorkMeta;
pub use state::IngestState;
pub use store::Mirror;
