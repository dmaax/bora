//! Meta file loading (`meta/BaseEntity.cpp`, `BaseEntityLoadTask::executeTask`).
//!
//! Files live in `<data>/meta/<relative path>`, are cached under the `meta`
//! metacache base and are verified with the SHA-256 published one level up
//! (`index.json` → `<uid>/index.json` → `<uid>/<version>.json`; the top index has
//! no checksum and is refetched once per session when online).

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use bora_net::checksum::{digest_hex, Algorithm};
use bora_net::{Download, DownloadOutcome, MetaCache, NetJob, Sink};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

pub const DEFAULT_META_URL: &str = "https://meta.prismlauncher.org/v1/";

#[derive(Debug, thiserror::Error)]
pub enum MetaError {
    #[error("{0}: not available offline")]
    NotAvailableOffline(String),
    #[error("{0}: download failed: {1}")]
    Download(String, String),
    #[error("{0}: not a JSON object")]
    Invalid(String),
    #[error("{0}: not listed in its index")]
    NotListed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetMode {
    Online,
    Offline,
}

pub struct MetaFiles {
    pub base_url: String,
    pub meta_dir: PathBuf,
    pub job: Arc<NetJob>,
    pub cache: Arc<Mutex<MetaCache>>,
    loaded_remote: Mutex<HashSet<String>>,
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn is_json_object(b: &[u8]) -> bool {
    matches!(serde_json::from_slice::<serde_json::Value>(b), Ok(serde_json::Value::Object(_)))
}

impl MetaFiles {
    pub fn new(base_url: &str, meta_dir: PathBuf, job: Arc<NetJob>, cache: Arc<Mutex<MetaCache>>) -> Self {
        let base_url = if base_url.ends_with('/') { base_url.to_owned() } else { format!("{base_url}/") };
        MetaFiles { base_url, meta_dir, job, cache, loaded_remote: Mutex::new(HashSet::new()) }
    }

    /// Load one meta file. `expected_sha256` empty = unknown (top-level index).
    pub async fn load(&self, rel: &str, expected_sha256: &str, mode: NetMode, force: bool) -> Result<Vec<u8>, MetaError> {
        let path = self.meta_dir.join(rel);
        let mut local: Option<Vec<u8>> = None;
        let mut hash_matches = false;
        if let Ok(bytes) = std::fs::read(&path) {
            let actual = digest_hex(Algorithm::Sha256, &bytes);
            hash_matches = !expected_sha256.is_empty() && actual == expected_sha256.to_ascii_lowercase();
            let bad_hash = mode == NetMode::Online && !expected_sha256.is_empty() && !hash_matches;
            if bad_hash || !is_json_object(&bytes) {
                let _ = std::fs::remove_file(&path);
            } else {
                local = Some(bytes);
            }
        }
        if mode == NetMode::Offline {
            return local.ok_or_else(|| MetaError::NotAvailableOffline(rel.to_owned()));
        }
        let was_loaded_remote = if expected_sha256.is_empty() { self.loaded_remote.lock().await.contains(rel) } else { hash_matches };
        if was_loaded_remote && !force && let Some(b) = local {
            return Ok(b);
        }
        let mut entry = self.cache.lock().await.resolve_entry("meta", rel, "", now());
        if force {
            entry.etag.clear();
            entry.remote_changed_timestamp.clear();
        }
        entry.stale = true;
        let mut d = Download::new(format!("{}{rel}", self.base_url), Sink::Cache { entry, eternal: false });
        if !expected_sha256.is_empty() {
            d = d.checksum(Algorithm::Sha256, expected_sha256);
        }
        let r = self.job.run(vec![d], None, CancellationToken::new()).await.remove(0);
        match r {
            Ok(DownloadOutcome::Written { .. } | DownloadOutcome::NotModified { .. } | DownloadOutcome::CacheHit { .. }) => {}
            Ok(other) => return Err(MetaError::Download(rel.to_owned(), format!("unexpected outcome {other:?}"))),
            Err(e) => return Err(MetaError::Download(rel.to_owned(), e.to_string())),
        }
        let bytes = std::fs::read(&path).map_err(|e| MetaError::Download(rel.to_owned(), e.to_string()))?;
        if !is_json_object(&bytes) {
            // ParsingValidator: an unparsable file is not kept.
            let _ = std::fs::remove_file(&path);
            return Err(MetaError::Invalid(rel.to_owned()));
        }
        self.loaded_remote.lock().await.insert(rel.to_owned());
        Ok(bytes)
    }

    /// Load `index.json` and `<uid>/index.json`, verified against it.
    pub async fn load_list(&self, uid: &str, mode: NetMode) -> Result<bora_meta::index::VersionList, MetaError> {
        let index = self.load("index.json", "", mode, false).await?;
        let index = bora_meta::index::MetaIndex::parse(&index).map_err(|_| MetaError::Invalid("index.json".into()))?;
        let pkg = index.get(uid).ok_or_else(|| MetaError::NotListed(uid.to_owned()))?;
        let list_rel = format!("{uid}/index.json");
        let list = self.load(&list_rel, &pkg.sha256, mode, false).await?;
        bora_meta::index::VersionList::parse(&list).map_err(|_| MetaError::Invalid(list_rel))
    }

    /// `load_list`, then `<uid>/<version>.json`, verified against the list.
    /// Returns the version file bytes.
    pub async fn load_version(&self, uid: &str, version: &str, mode: NetMode) -> Result<Vec<u8>, MetaError> {
        let list = self.load_list(uid, mode).await?;
        let entry = list.get(version).ok_or_else(|| MetaError::NotListed(format!("{uid} {version}")))?;
        self.load(&format!("{uid}/{version}.json"), &entry.sha256, mode, false).await
    }
}
