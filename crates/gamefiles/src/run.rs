//! Executing a game update with `bora-net` (FoldersTask → LibrariesTask →
//! LegacyFMLLibrariesTask → AssetUpdateTask).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use bora_net::checksum::Algorithm;
use bora_net::{Download, MetaCache, NetJob, Sink};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::assets;
use crate::fmllibs::FmlLib;
use crate::plan::{AssetIndexDownload, LibraryPlan};

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("Failed to create folder for Minecraft binaries: {0}")]
    Folders(String),
    #[error("Some artifacts marked as 'local' are missing their files:\n{0}")]
    MissingLocal(String),
    #[error("Game update failed: it was impossible to fetch the required libraries.\n{0}")]
    Libraries(String),
    #[error("Failed to download FML libraries: {0}")]
    FmlLibs(String),
    #[error("Failed to download the assets index: {0}")]
    AssetIndex(String),
    #[error("Failed to read the assets index!")]
    AssetIndexInvalid,
    #[error("Failed to download assets: {0}")]
    Assets(String),
}

pub struct Updater {
    pub job: Arc<NetJob>,
    pub cache: Arc<Mutex<MetaCache>>,
    pub cancel: CancellationToken,
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn errors(results: Vec<Result<bora_net::DownloadOutcome, bora_net::DownloadError>>, urls: &[String]) -> Option<String> {
    let failed: Vec<String> = results.iter().zip(urls).filter_map(|(r, u)| r.as_ref().err().map(|e| format!("{u}: {e}"))).collect();
    (!failed.is_empty()).then(|| failed.join("\n"))
}

impl Updater {
    /// `FoldersTask`
    pub fn ensure_folders(game_root: &Path) -> Result<(), UpdateError> {
        std::fs::create_dir_all(game_root).map_err(|e| UpdateError::Folders(e.to_string()))
    }

    /// `LibrariesTask`: eternal cache entries in the `libraries` base, SHA-1 checked.
    pub async fn libraries(&self, plan: &LibraryPlan) -> Result<(), UpdateError> {
        if !plan.missing_local.is_empty() {
            return Err(UpdateError::MissingLocal(plan.missing_local.join("\n")));
        }
        let mut downloads = Vec::new();
        let mut urls = Vec::new();
        {
            let mut cache = self.cache.lock().await;
            for l in &plan.downloads {
                let mut entry = cache.resolve_entry("libraries", &l.storage, "", now());
                if l.always_stale {
                    entry.stale = true;
                }
                if !entry.stale {
                    continue;
                }
                let mut d = Download::new(&l.url, Sink::Cache { entry, eternal: true });
                if !l.sha1.is_empty() {
                    d = d.checksum(Algorithm::Sha1, &l.sha1);
                }
                d.accept_local_files = l.always_stale;
                d.resumable = true;
                urls.push(l.url.clone());
                downloads.push(d);
            }
        }
        let results = self.job.run(downloads, None, self.cancel.clone()).await;
        match errors(results, &urls) {
            Some(e) => Err(UpdateError::Libraries(e)),
            None => Ok(()),
        }
    }

    /// `LegacyFMLLibrariesTask`: fetch into the `fmllibs` base, copy into `<game>/lib`.
    pub async fn fml_libs(&self, libs: &[FmlLib], base_url: &str, game_root: &Path) -> Result<(), UpdateError> {
        if libs.is_empty() {
            return Ok(());
        }
        let mut downloads = Vec::new();
        let mut urls = Vec::new();
        let mut paths: Vec<PathBuf> = Vec::new();
        {
            let mut cache = self.cache.lock().await;
            for l in libs {
                let entry = cache.resolve_entry("fmllibs", l.filename, "", now());
                paths.push(entry.full_path());
                let url = format!("{base_url}{}", l.filename);
                urls.push(url.clone());
                downloads.push(Download::new(url, Sink::Cache { entry, eternal: true }).checksum(Algorithm::Sha1, l.sha1));
            }
        }
        let results = self.job.run(downloads, None, self.cancel.clone()).await;
        if let Some(e) = errors(results, &urls) {
            return Err(UpdateError::FmlLibs(e));
        }
        let lib_dir = game_root.join("lib");
        std::fs::create_dir_all(&lib_dir).map_err(|e| UpdateError::FmlLibs(e.to_string()))?;
        for (l, src) in libs.iter().zip(paths) {
            std::fs::copy(&src, lib_dir.join(l.filename)).map_err(|e| UpdateError::FmlLibs(format!("Failed copying Forge/FML library: {}: {e}", l.filename)))?;
        }
        Ok(())
    }

    /// `AssetUpdateTask`: index (forced stale, SHA-1) then missing objects.
    pub async fn assets(&self, index: &AssetIndexDownload, data_root: &Path, resource_base: &str) -> Result<(), UpdateError> {
        let mut entry = self.cache.lock().await.resolve_entry("asset_indexes", &format!("{}.json", index.id), "", now());
        entry.stale = true;
        let d = Download::new(&index.url, Sink::Cache { entry, eternal: false }).checksum(Algorithm::Sha1, &index.sha1);
        let r = self.job.run(vec![d], None, self.cancel.clone()).await;
        if let Some(e) = errors(r, std::slice::from_ref(&index.url)) {
            return Err(UpdateError::AssetIndex(e));
        }
        let bytes = std::fs::read(&index.path).map_err(|_| UpdateError::AssetIndexInvalid)?;
        let Some(parsed) = assets::parse_index(&index.id, &bytes) else {
            return Err(UpdateError::AssetIndexInvalid);
        };
        let objects = assets::plan_objects(&parsed, data_root, resource_base, |p| std::fs::metadata(p).ok().map(|m| m.len()));
        let urls: Vec<String> = objects.iter().map(|o| o.url.clone()).collect();
        let downloads = objects.into_iter().map(|o| Download::new(o.url, Sink::File(o.path)).checksum(Algorithm::Sha1, &o.sha1)).collect();
        let results = self.job.run(downloads, None, self.cancel.clone()).await;
        match errors(results, &urls) {
            Some(e) => Err(UpdateError::Assets(e)),
            None => Ok(()),
        }
    }
}
