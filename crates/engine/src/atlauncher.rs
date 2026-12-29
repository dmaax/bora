//! The ATLauncher page of the new-instance dialog over
//! `bora_modplatform::atlauncher`: port of `ui/pages/modplatform/atlauncher/AtlPage.cpp`
//! (the pack list, logos, the suggested name and icon), of the metadata
//! side of `AtlUserInteractionSupportImpl.cpp` (the loader versions to
//! choose from) and of `NewInstanceDialog::importIconNow` for the logo.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use bora_gamefiles::meta_files::{MetaFiles, NetMode};
use bora_meta::index::VersionList;
use bora_meta::version_file::VersionFile;
use bora_modplatform::atlauncher::Atl;
use bora_modplatform::atlauncher::install::{Meta, Request};
use bora_modplatform::mrpack::Created;

pub use bora_modplatform::atlauncher::install::{Choices, InstallMode, blocked_answer, blocked_list, blocked_mods, choosable, loader_choice, message, suggested};
pub use bora_modplatform::atlauncher::optional::OptionalMods;
pub use bora_modplatform::atlauncher::{IndexedPack, PackVersion, ShareCode, Sorting, VersionMod, filter, tooltip};

pub struct Client {
    data: PathBuf,
    icons: PathBuf,
    api: Atl,
    meta: MetaFiles,
}

/// Prism's metadata index: what is on the server, else what was saved.
struct Index<'a>(&'a MetaFiles);

impl Meta for Index<'_> {
    async fn list(&self, uid: &str) -> Option<VersionList> {
        match self.0.load_list(uid, NetMode::Online).await {
            Ok(list) => Some(list),
            Err(_) => self.0.load_list(uid, NetMode::Offline).await.ok(),
        }
    }

    async fn version(&self, uid: &str, version: &str) -> Option<VersionFile> {
        let data = match self.0.load_version(uid, version, NetMode::Online).await {
            Ok(data) => data,
            Err(_) => self.0.load_version(uid, version, NetMode::Offline).await.ok()?,
        };
        VersionFile::parse(&data, &format!("{uid}/{version}.json"), false).ok()
    }
}

/// `InstanceTask::name`: the name typed, else `<pack> <version>`.
pub fn instance_name(typed: &str, pack: &str, version: &str) -> String {
    match typed.trim() {
        "" => format!("{} {version}", pack.trim()),
        name => name.to_owned(),
    }
}

impl Client {
    pub async fn open(dir: Option<&Path>) -> Result<Client> {
        let data = crate::open_data(dir)?;
        let http = bora_net::job::build_client(&crate::proxy_from(&data.global)).map_err(|e| anyhow::anyhow!("{e}"))?;
        let job = Arc::new(bora_net::NetJob::new(http, crate::job_config(&data.global)?, None));
        let icons = data.path.join(data.global.get("IconsDir")?.to_qstring());
        let meta = crate::create::meta_files(&data).await?;
        Ok(Client { api: Atl::new(job), icons, meta, data: data.path })
    }

    /// For tests: other CDN and API servers.
    pub fn with_bases(mut self, download: &str, api: &str) -> Client {
        (self.api.download, self.api.api) = (download.to_owned(), api.to_owned());
        self
    }

    pub async fn packs(&self) -> Result<Vec<IndexedPack>> {
        Ok(self.api.packs().await?)
    }

    /// The logo in Prism's `cache/ATLauncherPacks/logos`, downloaded if needed.
    pub async fn logo(&self, pack: &IndexedPack) -> Option<PathBuf> {
        self.api.logo(pack, &self.data.join("cache/ATLauncherPacks/logos")).await
    }

    /// The version's `Configs.json`.
    pub async fn manifest(&self, pack: &IndexedPack, version: &str) -> Result<PackVersion> {
        Ok(self.api.manifest(&pack.name, version).await?)
    }

    pub async fn share_code(&self, code: &str) -> Result<ShareCode> {
        Ok(self.api.share_code(code).await?)
    }

    /// The versions of a loader component, for [`loader_choice`].
    pub async fn loader_versions(&self, uid: &str) -> Result<VersionList> {
        Index(&self.meta).list(uid).await.ok_or_else(|| anyhow::anyhow!("Couldn't load or download the version lists!"))
    }

    /// Installs the version; `name` empty = `<pack> <version>`. The logo
    /// becomes the icon `atl_<safe name>` (`setSuggestedIconFromFile` +
    /// `importIconNow`).
    #[allow(clippy::too_many_arguments)]
    pub async fn install(
        &self,
        pack: &IndexedPack,
        version: &str,
        manifest: &PackVersion,
        choices: &Choices,
        name: &str,
        group: Option<&str>,
        progress: &dyn Fn(usize, usize),
    ) -> Result<Created> {
        let mut icon = "default".to_owned();
        if let Some(logo) = self.logo(pack).await {
            let file = format!("atl_{}", pack.safe_name);
            std::fs::create_dir_all(&self.icons)?;
            std::fs::copy(&logo, self.icons.join(&file))?;
            icon = file.rsplit_once('.').map_or(file.as_str(), |(base, _)| base).to_owned();
        }
        let request = Request { name: instance_name(name, &pack.name, version), icon, group: group.map(str::trim).filter(|g| !g.is_empty()).map(str::to_owned) };
        Ok(self.api.install(&self.data, &pack.name, version, manifest, choices, &Index(&self.meta), &request, InstallMode::Install, progress).await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    /// Serves the pack list, a version's manifest and the logo.
    async fn serve() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            loop {
                let (socket, _) = listener.accept().await.unwrap();
                let mut socket = BufReader::new(socket);
                let mut line = String::new();
                socket.read_line(&mut line).await.unwrap();
                let target = line.split(' ').nth(1).unwrap().to_owned();
                let mut header = String::new();
                while socket.read_line(&mut header).await.unwrap() > 2 {
                    header.clear();
                }
                let body: &[u8] = match target.as_str() {
                    "/launcher/json/packsnew.json" => br#"[{"id":1,"position":1,"name":"Little Pack","type":"public","versions":[{"version":"2.0","minecraft":"1.21.1"}]}]"#,
                    "/packs/LittlePack/versions/2.0/Configs.json" => br#"{"version":"2.0","minecraft":"1.21.1","noConfigs":true,"loader":{"type":"fabric","metadata":{"loader":"0.16.5"}}}"#,
                    "/launcher/images/littlepack.png" => b"png",
                    _ => b"",
                };
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = socket.write_all(&[head.as_bytes(), body].concat()).await;
            }
        });
        base
    }

    #[test]
    fn names() {
        assert_eq!(instance_name("  ", "Pack", "1.0"), "Pack 1.0");
        assert_eq!(instance_name(" Mine ", "Pack", "1.0"), "Mine");
    }

    #[tokio::test]
    async fn installs_with_the_logo_as_icon() {
        let tmp = tempfile::tempdir().unwrap();
        // No meta server: lookups fail, which a fixed loader version does not need.
        std::fs::write(tmp.path().join("prismlauncher.cfg"), "[General]\nConfigVersion=1.3\nMetaURLOverride=http://127.0.0.1:9/\nNetworkRetryLimit=0\n").unwrap();
        let base = serve().await;
        let client = Client::open(Some(tmp.path())).await.unwrap().with_bases(&format!("{base}/"), &format!("{base}/api/"));
        let pack = client.packs().await.unwrap().remove(0);
        let manifest = client.manifest(&pack, "2.0").await.unwrap();
        assert_eq!(loader_choice(&manifest), None);
        let created = client.install(&pack, "2.0", &manifest, &Choices::default(), "", Some("Packs"), &|_, _| {}).await.unwrap();
        assert_eq!(created.name, "Little Pack 2.0");
        let root = tmp.path().join("instances").join(&created.id);
        let cfg = std::fs::read_to_string(root.join("instance.cfg")).unwrap();
        assert!(cfg.contains("iconKey=atl_littlepack\n") && cfg.contains("ManagedPackType=atlauncher\n"), "{cfg}");
        assert_eq!(std::fs::read(tmp.path().join("icons/atl_littlepack.png")).unwrap(), b"png");
        let pack_file = std::fs::read_to_string(root.join("mmc-pack.json")).unwrap();
        assert!(pack_file.contains("\"net.fabricmc.fabric-loader\"") && pack_file.contains("\"0.16.5\""), "{pack_file}");
    }
}
