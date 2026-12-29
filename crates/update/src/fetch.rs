//! The release list and asset downloads, through `bora-net`.
//!
//! Port of `PrismUpdaterApp::downloadReleasePage` (pages of 30 until a short
//! one, GitHub's `Accept` / `X-GitHub-Api-Version` headers) and
//! `downloadAsset` (`updater/prismupdater/PrismUpdater.cpp`).

use std::path::{Path, PathBuf};

use bora_net::job::{Proxy, build_client};
use bora_net::{Download, DownloadOutcome, JobConfig, NetJob, Sink};
use tokio_util::sync::CancellationToken;

use crate::Error;
use crate::release::{Asset, Release, parse_page};
use crate::source::{PER_PAGE, ReleaseSource, check_transport};

/// At most this many pages are read (3000 releases), so a broken server
/// cannot keep the updater busy for ever.
const MAX_PAGES: usize = 100;

/// The HTTP side of the updater.
pub struct Fetcher {
    job: NetJob,
}

impl Fetcher {
    /// With the system proxy (Prism: `QNetworkProxy::applicationProxy()`).
    pub fn new() -> Result<Self, Error> {
        let client = build_client(&Proxy::System).map_err(|e| Error::Network(e.to_string()))?;
        let config = JobConfig { user_agent: format!("Bora/{}", env!("CARGO_PKG_VERSION")), ..JobConfig::default() };
        Ok(Fetcher { job: NetJob::new(client, config, None) })
    }

    async fn one(&self, d: Download) -> Result<DownloadOutcome, Error> {
        let url = d.url.clone();
        self.job.run(vec![d], None, CancellationToken::new()).await.pop().expect("one result").map_err(|e| Error::Network(format!("{url}: {e}")))
    }

    async fn bytes(&self, url: &str, headers: Vec<(String, String)>) -> Result<Vec<u8>, Error> {
        check_transport(url)?;
        let mut d = Download::new(url, Sink::Memory);
        d.headers = headers;
        match self.one(d).await? {
            DownloadOutcome::Memory(b) => Ok(b),
            other => Err(Error::Network(format!("unexpected download outcome {other:?}"))),
        }
    }

    /// Every release (`loadReleaseList` → `downloadReleasePage`).
    pub async fn releases(&self, source: &ReleaseSource) -> Result<Vec<Release>, Error> {
        let headers = || {
            if source.github {
                vec![("Accept".into(), "application/vnd.github+json".into()), ("X-GitHub-Api-Version".into(), "2022-11-28".into())]
            } else {
                vec![("Accept".into(), "application/json".into())]
            }
        };
        let mut all = Vec::new();
        for page in 1..=MAX_PAGES {
            let body = self.bytes(&source.page_url(page), headers()).await?;
            let found = parse_page(&body).map_err(|e| Error::Format(format!("Failed to parse releases: {e}")))?;
            let n = found.len();
            all.extend(found);
            if n < PER_PAGE {
                break;
            }
        }
        Ok(all)
    }

    /// The text of a small file (a signature).
    pub async fn text(&self, url: &str) -> Result<String, Error> {
        let b = self.bytes(url, Vec::new()).await?;
        String::from_utf8(b).map_err(|_| Error::Format(format!("{url} is not text")))
    }

    /// `downloadAsset`: into `dir`, named after the URL's last segment. The
    /// size must be the one the release lists.
    pub async fn asset(&self, asset: &Asset, dir: &Path) -> Result<PathBuf, Error> {
        let url = check_transport(&asset.browser_download_url)?;
        let name = url.path_segments().and_then(|mut s| s.next_back()).filter(|n| !n.is_empty() && *n != "." && *n != "..").unwrap_or("update.bin");
        // percent-decoding could yield a separator; keep the raw segment
        let name = if name.contains(['/', '\\']) { "update.bin" } else { name };
        std::fs::create_dir_all(dir)?;
        let path = dir.join(name);
        self.one(Download::new(url.as_str(), Sink::File(path.clone()))).await?;
        let got = std::fs::metadata(&path)?.len();
        if asset.size >= 0 && got != asset.size as u64 {
            return Err(Error::Network(format!("{} has {got} bytes, the release lists {}", asset.name, asset.size)));
        }
        Ok(path)
    }
}
