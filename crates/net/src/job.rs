//! `NetJob` / `Net::Request` equivalent.
//!
//! Semantics kept from Prism 12.0.0:
//! * concurrency limited by `NumberOfConcurrentDownloads`;
//! * transfer timeout = *inactivity* timeout (`QNetworkRequest::setTransferTimeout`,
//!   `RequestTimeout` seconds);
//! * job-level retries of failed requests (`NetworkRetryLimit`);
//! * optional 429 auto-retry: delay `10·2^n` s or `Retry-After` (seconds or HTTP
//!   date), giving up when the delay exceeds 60 s or after 4 retries;
//! * cache sinks: a fresh entry is a cache hit (no request); a stale entry with a
//!   local file sends `If-None-Match` / `If-Modified-Since`; 304 keeps the file;
//! * files are written atomically and only after every checksum matched;
//! * `AcceptLocalFiles`: when the request fails but the file exists, accept it.
//!
//! Beyond Prism (GOAL §3.9): resumable downloads via HTTP `Range` from a
//! `<target>.bora-part` file, and cancellation through a `CancellationToken`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::StreamExt;
use tokio::io::AsyncWriteExt;
use tokio::sync::{mpsc, Mutex, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::cache::{CacheHeaders, MetaCache, MetaEntry};
use crate::checksum::{Algorithm, Checksum, Hasher};

#[derive(Debug, Clone)]
pub enum Sink {
    /// Write to this path atomically.
    File(PathBuf),
    /// Keep the body in memory.
    Memory,
    /// Write to the cache entry's file and record it in the metacache.
    Cache { entry: MetaEntry, eternal: bool },
}

#[derive(Debug, Clone)]
pub struct Download {
    pub url: String,
    pub sink: Sink,
    pub checksums: Vec<Checksum>,
    pub headers: Vec<(String, String)>,
    /// What to POST (JSON unless `headers` has a `Content-Type`); `None` = GET.
    pub body: Option<Vec<u8>>,
    pub auto_retry_429: bool,
    pub accept_local_files: bool,
    pub resumable: bool,
}

impl Download {
    pub fn new(url: impl Into<String>, sink: Sink) -> Self {
        Download { url: url.into(), sink, checksums: Vec::new(), headers: Vec::new(), body: None, auto_retry_429: false, accept_local_files: false, resumable: false }
    }
    pub fn checksum(mut self, a: Algorithm, hex: &str) -> Self {
        self.checksums.push(Checksum::new(a, hex));
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadOutcome {
    Written { path: PathBuf, bytes: u64, resumed_from: u64 },
    NotModified { path: PathBuf },
    CacheHit { path: PathBuf },
    AcceptedLocal { path: PathBuf },
    Memory(Vec<u8>),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DownloadError {
    #[error("HTTP status {0}")]
    Status(u16),
    #[error("timed out after {0:?} without data")]
    Timeout(Duration),
    #[error("checksum mismatch ({algorithm:?}): expected {expected}, got {actual}")]
    Checksum { algorithm: Algorithm, expected: String, actual: String },
    #[error("rate limited; retry after {0} s")]
    RateLimited(u64),
    /// HTTP 429 as seen by a single attempt (the delay depends on the retry count).
    #[error("too many requests")]
    TooManyRequests { retry_after: Option<String> },
    #[error("network error: {0}")]
    Network(String),
    #[error("I/O error: {0}")]
    Io(String),
    #[error("cancelled")]
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobEvent {
    Progress { index: usize, downloaded: u64, total: Option<u64> },
    Finished { index: usize, result: Result<DownloadOutcome, DownloadError> },
}

#[derive(Debug, Clone)]
pub struct JobConfig {
    pub concurrency: usize,
    pub retry_limit: usize,
    pub transfer_timeout: Duration,
    pub user_agent: String,
}

impl Default for JobConfig {
    fn default() -> Self {
        // NumberOfConcurrentDownloads=6, NetworkRetryLimit=2, RequestTimeout=15
        JobConfig { concurrency: 6, retry_limit: 2, transfer_timeout: Duration::from_secs(15), user_agent: "bora/0".into() }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Proxy {
    /// `ProxyType=None`
    None,
    /// `ProxyType=Default`: system configuration (environment variables).
    System,
    Socks5 { host: String, port: u16, user: String, pass: String },
    Http { host: String, port: u16, user: String, pass: String },
}

pub fn build_client(proxy: &Proxy) -> Result<reqwest::Client, DownloadError> {
    let mut b = reqwest::Client::builder().redirect(reqwest::redirect::Policy::limited(10)).https_only(false);
    b = match proxy {
        Proxy::None => b.no_proxy(),
        Proxy::System => b,
        Proxy::Socks5 { host, port, user, pass } | Proxy::Http { host, port, user, pass } => {
            let scheme = if matches!(proxy, Proxy::Socks5 { .. }) { "socks5h" } else { "http" };
            let mut p = reqwest::Proxy::all(format!("{scheme}://{host}:{port}")).map_err(|e| DownloadError::Network(e.to_string()))?;
            if !user.is_empty() {
                p = p.basic_auth(user, pass);
            }
            b.proxy(p)
        }
    };
    b.build().map_err(|e| DownloadError::Network(e.to_string()))
}

fn now_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn mtime_ms(p: &Path) -> i64 {
    std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// `Request::downloadFinished` 429 handling: delay for the given retry count.
pub fn rate_limit_delay(retry_count: u32, retry_after: Option<&str>, now: SystemTime) -> u64 {
    let mut delay = 10u64.saturating_mul(2u64.saturating_pow(retry_count));
    if let Some(ra) = retry_after.map(str::trim) {
        if ra.ends_with("GMT") {
            if let Ok(t) = httpdate::parse_http_date(ra) {
                delay = t.duration_since(now).map(|d| d.as_secs()).unwrap_or(0);
            }
        } else if let Ok(s) = ra.parse::<u64>() {
            delay = s;
        }
    }
    delay
}

pub struct NetJob {
    client: reqwest::Client,
    config: JobConfig,
    cache: Option<Arc<Mutex<MetaCache>>>,
}

struct Ctx<'a> {
    index: usize,
    events: Option<&'a mpsc::UnboundedSender<JobEvent>>,
    cancel: &'a CancellationToken,
}

fn part_path(target: &Path) -> PathBuf {
    let mut name = target.file_name().unwrap_or_default().to_os_string();
    name.push(".bora-part");
    target.with_file_name(name)
}

impl NetJob {
    pub fn new(client: reqwest::Client, config: JobConfig, cache: Option<Arc<Mutex<MetaCache>>>) -> Self {
        NetJob { client, config, cache }
    }

    /// Run all downloads; results are in input order.
    pub async fn run(&self, downloads: Vec<Download>, events: Option<mpsc::UnboundedSender<JobEvent>>, cancel: CancellationToken) -> Vec<Result<DownloadOutcome, DownloadError>> {
        let mut results: Vec<Option<Result<DownloadOutcome, DownloadError>>> = vec![None; downloads.len()];
        let mut pending: Vec<usize> = (0..downloads.len()).collect();
        let sem = Arc::new(Semaphore::new(self.config.concurrency.max(1)));
        for attempt in 0..=self.config.retry_limit {
            let futs = pending.iter().map(|&i| {
                let sem = sem.clone();
                let d = &downloads[i];
                let events = events.as_ref();
                let cancel = &cancel;
                async move {
                    let _permit = sem.acquire().await.expect("semaphore");
                    let ctx = Ctx { index: i, events, cancel };
                    (i, self.one(d, &ctx).await)
                }
            });
            let done = futures_util::future::join_all(futs).await;
            pending.clear();
            for (i, r) in done {
                let retryable = matches!(&r, Err(e) if !matches!(e, DownloadError::Cancelled | DownloadError::RateLimited(_)));
                if retryable && attempt < self.config.retry_limit && !cancel.is_cancelled() {
                    pending.push(i);
                } else {
                    if let Some(tx) = &events {
                        let _ = tx.send(JobEvent::Finished { index: i, result: r.clone() });
                    }
                    results[i] = Some(r);
                }
            }
            if pending.is_empty() {
                break;
            }
        }
        results.into_iter().map(|r| r.unwrap_or(Err(DownloadError::Cancelled))).collect()
    }

    async fn one(&self, d: &Download, ctx: &Ctx<'_>) -> Result<DownloadOutcome, DownloadError> {
        let mut rate_retries = 0u32;
        loop {
            match self.attempt(d, ctx).await {
                Err(DownloadError::TooManyRequests { retry_after }) => {
                    let delay = rate_limit_delay(rate_retries, retry_after.as_deref(), SystemTime::now());
                    rate_retries += 1;
                    if !d.auto_retry_429 || delay > 60 || rate_retries > 4 {
                        return Err(DownloadError::RateLimited(delay));
                    }
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(delay)) => {}
                        _ = ctx.cancel.cancelled() => return Err(DownloadError::Cancelled),
                    }
                }
                Err(e) => {
                    if d.accept_local_files {
                        let path = match &d.sink {
                            Sink::File(p) => Some(p.clone()),
                            Sink::Cache { entry, .. } => Some(entry.full_path()),
                            Sink::Memory => None,
                        };
                        if let Some(p) = path.filter(|p| p.is_file()) {
                            return Ok(DownloadOutcome::AcceptedLocal { path: p });
                        }
                    }
                    return Err(e);
                }
                ok => return ok,
            }
        }
    }

    async fn attempt(&self, d: &Download, ctx: &Ctx<'_>) -> Result<DownloadOutcome, DownloadError> {
        if ctx.cancel.is_cancelled() {
            return Err(DownloadError::Cancelled);
        }
        let timeout = self.config.transfer_timeout;
        let target: Option<PathBuf> = match &d.sink {
            Sink::File(p) => Some(p.clone()),
            Sink::Cache { entry, .. } => Some(entry.full_path()),
            Sink::Memory => None,
        };
        let req = match &d.body {
            // JSON unless the request says otherwise.
            Some(body) if d.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type")) => self.client.post(&d.url).body(body.clone()),
            Some(body) => self.client.post(&d.url).header(reqwest::header::CONTENT_TYPE, "application/json").body(body.clone()),
            None => self.client.get(&d.url),
        };
        let mut req = req.header(reqwest::header::USER_AGENT, &self.config.user_agent);
        for (k, v) in &d.headers {
            req = req.header(k, v);
        }

        // Cache: fresh entry = hit; stale entry with a local file = conditional request.
        if let Sink::Cache { entry, .. } = &d.sink {
            if !entry.stale {
                return Ok(DownloadOutcome::CacheHit { path: entry.full_path() });
            }
            let p = entry.full_path();
            if std::fs::metadata(&p).map(|m| m.len() > 0).unwrap_or(false) {
                if !entry.remote_changed_timestamp.is_empty() {
                    req = req.header(reqwest::header::IF_MODIFIED_SINCE, &entry.remote_changed_timestamp);
                }
                if !entry.etag.is_empty() {
                    req = req.header(reqwest::header::IF_NONE_MATCH, &entry.etag);
                }
            }
        }

        // Resume from a partial file.
        let part = target.as_deref().map(part_path);
        let mut resume_from = 0u64;
        if d.resumable
            && let Some(pp) = &part
            && let Ok(m) = std::fs::metadata(pp)
            && m.len() > 0
        {
            resume_from = m.len();
            req = req.header(reqwest::header::RANGE, format!("bytes={resume_from}-"));
        }

        let resp = tokio::select! {
            r = tokio::time::timeout(timeout, req.send()) => match r {
                Err(_) => return Err(DownloadError::Timeout(timeout)),
                Ok(Err(e)) => return Err(DownloadError::Network(e.to_string())),
                Ok(Ok(r)) => r,
            },
            _ = ctx.cancel.cancelled() => return Err(DownloadError::Cancelled),
        };
        let status = resp.status().as_u16();
        let header = |n: reqwest::header::HeaderName| resp.headers().get(n).and_then(|v| v.to_str().ok()).map(str::to_owned);
        let cache_headers = CacheHeaders {
            etag: header(reqwest::header::ETAG),
            last_modified: header(reqwest::header::LAST_MODIFIED),
            cache_control: header(reqwest::header::CACHE_CONTROL),
            expires: header(reqwest::header::EXPIRES),
            age: header(reqwest::header::AGE),
        };

        if status == 429 {
            return Err(DownloadError::TooManyRequests { retry_after: header(reqwest::header::RETRY_AFTER) });
        }
        if status == 304 {
            if let Sink::Cache { entry, eternal } = &d.sink {
                let mut e = entry.clone();
                e.local_changed_timestamp = mtime_ms(&e.full_path());
                e.apply_response_headers(&cache_headers, *eternal, now_secs());
                if let Some(c) = &self.cache {
                    c.lock().await.update_entry(e.clone());
                }
                return Ok(DownloadOutcome::NotModified { path: e.full_path() });
            }
            return Err(DownloadError::Status(304));
        }
        if !(200..300).contains(&status) {
            return Err(DownloadError::Status(status));
        }
        let resumed = status == 206 && resume_from > 0;
        if !resumed {
            resume_from = 0;
        }
        let total = resp.content_length().map(|l| l + resume_from);

        // Hashers: requested checksums + md5 for the cache entry.
        let mut hashers: Vec<(Option<&Checksum>, Hasher)> = d.checksums.iter().map(|c| (Some(c), Hasher::new(c.algorithm))).collect();
        let want_md5 = matches!(d.sink, Sink::Cache { .. });
        if want_md5 {
            hashers.push((None, Hasher::new(Algorithm::Md5)));
        }
        let mut memory = Vec::new();
        let mut file = None;
        if let Some(pp) = &part {
            if let Some(parent) = pp.parent() {
                tokio::fs::create_dir_all(parent).await.map_err(|e| DownloadError::Io(e.to_string()))?;
            }
            if resumed {
                let existing = tokio::fs::read(pp).await.map_err(|e| DownloadError::Io(e.to_string()))?;
                for (_, h) in &mut hashers {
                    h.update(&existing);
                }
                file = Some(tokio::fs::OpenOptions::new().append(true).open(pp).await.map_err(|e| DownloadError::Io(e.to_string()))?);
            } else {
                file = Some(tokio::fs::File::create(pp).await.map_err(|e| DownloadError::Io(e.to_string()))?);
            }
        }

        let mut downloaded = resume_from;
        let mut stream = resp.bytes_stream();
        loop {
            let next = tokio::select! {
                n = tokio::time::timeout(timeout, stream.next()) => match n {
                    Err(_) => return Err(DownloadError::Timeout(timeout)),
                    Ok(n) => n,
                },
                _ = ctx.cancel.cancelled() => return Err(DownloadError::Cancelled),
            };
            let Some(chunk) = next else { break };
            let chunk = chunk.map_err(|e| DownloadError::Network(e.to_string()))?;
            for (_, h) in &mut hashers {
                h.update(&chunk);
            }
            match &mut file {
                Some(f) => f.write_all(&chunk).await.map_err(|e| DownloadError::Io(e.to_string()))?,
                None => memory.extend_from_slice(&chunk),
            }
            downloaded += chunk.len() as u64;
            if let Some(tx) = ctx.events {
                let _ = tx.send(JobEvent::Progress { index: ctx.index, downloaded, total });
            }
        }
        if let Some(f) = &mut file {
            f.flush().await.map_err(|e| DownloadError::Io(e.to_string()))?;
            f.sync_all().await.map_err(|e| DownloadError::Io(e.to_string()))?;
        }

        let mut md5 = String::new();
        for (c, h) in hashers {
            let actual = h.finish_hex();
            match c {
                Some(c) if c.hex != actual => {
                    if let Some(pp) = &part {
                        let _ = tokio::fs::remove_file(pp).await;
                    }
                    return Err(DownloadError::Checksum { algorithm: c.algorithm, expected: c.hex.clone(), actual });
                }
                Some(_) => {}
                None => md5 = actual,
            }
        }

        match (&d.sink, target, part) {
            (Sink::Memory, _, _) => Ok(DownloadOutcome::Memory(memory)),
            (sink, Some(target), Some(pp)) => {
                tokio::fs::rename(&pp, &target).await.map_err(|e| DownloadError::Io(e.to_string()))?;
                if let Sink::Cache { entry, eternal } = sink {
                    let mut e = entry.clone();
                    e.md5sum = md5;
                    e.local_changed_timestamp = mtime_ms(&target);
                    e.apply_response_headers(&cache_headers, *eternal, now_secs());
                    if let Some(c) = &self.cache {
                        c.lock().await.update_entry(e);
                    }
                }
                Ok(DownloadOutcome::Written { path: target, bytes: downloaded, resumed_from: resume_from })
            }
            _ => Err(DownloadError::Io("no target".into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limit_delays() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        assert_eq!(rate_limit_delay(0, None, now), 10);
        assert_eq!(rate_limit_delay(2, None, now), 40);
        assert_eq!(rate_limit_delay(0, Some("7"), now), 7);
        assert_eq!(rate_limit_delay(0, Some("Thu, 01 Jan 1970 00:16:50 GMT"), now), 10);
    }
}
