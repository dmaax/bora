//! Networking for the launcher, ported from Prism Launcher 12.0.0 `launcher/net/*`:
//!
//! * [`cache`] — `HttpMetaCache` (`<data>/metacache`): same JSON format, same
//!   staleness rules, so a data dir shared with Prism keeps a valid cache.
//! * [`checksum`] — `ChecksumValidator` algorithms.
//! * [`job`] — `NetJob`/`Request`: concurrent async downloads with Prism's limits,
//!   inactivity timeout, job-level retries, 429 auto-retry, conditional requests,
//!   atomic writes, cancellation, progress, plus resumable downloads (GOAL §3.9).

pub mod cache;
pub mod checksum;
pub mod job;

pub use cache::{CacheHeaders, MetaCache, MetaEntry};
pub use checksum::{Algorithm, Checksum};
pub use job::{Download, DownloadError, DownloadOutcome, JobConfig, JobEvent, NetJob, Sink};
