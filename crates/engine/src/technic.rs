//! The Technic page of the new-instance dialog over
//! `bora_modplatform::technic`: port of `ui/pages/modplatform/technic/TechnicPage.cpp`
//! (search, metadata, versions, the suggested icon) and of
//! `NewInstanceDialog::importIconNow` for the pack's logo.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use bora_modplatform::mrpack::Created;
use bora_modplatform::technic::{API, Request, Technic};
pub use bora_modplatform::technic::{Details, Modpack, Versions};

pub struct Client {
    data: PathBuf,
    icons: PathBuf,
    api: Technic,
}

impl Client {
    pub fn open(dir: Option<&Path>) -> Result<Client> {
        let data = crate::open_data(dir)?;
        let http = bora_net::job::build_client(&crate::proxy_from(&data.global)).map_err(|e| anyhow::anyhow!("{e}"))?;
        let job = Arc::new(bora_net::NetJob::new(http, crate::job_config(&data.global)?, None));
        let client_id = data.global.get("TechnicClientID")?.to_qstring();
        let icons = data.path.join(data.global.get("IconsDir")?.to_qstring());
        Ok(Client { api: Technic { job, base: API.into(), client_id }, icons, data: data.path })
    }

    /// For tests: another API server.
    pub fn with_base(mut self, base: &str) -> Client {
        self.api.base = base.to_owned();
        self
    }

    pub async fn search(&self, term: &str) -> Result<Vec<Modpack>> {
        Ok(self.api.search(term.trim()).await?)
    }

    pub async fn details(&self, slug: &str) -> Result<Details> {
        Ok(self.api.details(slug).await?)
    }

    pub async fn versions(&self, slug: &str, details: &Details) -> Versions {
        self.api.versions(slug, details).await
    }

    /// The logo in Prism's `cache/TechnicPacks/logos`, downloaded if needed.
    pub async fn logo(&self, pack: &Modpack) -> Option<PathBuf> {
        self.api.logo(pack, &self.data.join("cache/TechnicPacks/logos")).await
    }

    /// Installs `version`; `name` empty = the pack's. The logo becomes the
    /// icon `technic_<slug>` (`setSuggestedIconFromFile` + `importIconNow`).
    pub async fn install(&self, pack: &Modpack, details: &Details, version: &str, name: &str, group: Option<&str>, progress: &dyn Fn(usize, usize)) -> Result<Created> {
        let mut icon = "default".to_owned();
        if let Some(logo) = self.logo(pack).await {
            let file = format!("technic_{}", pack.logo_name);
            let suffix = file.rsplit_once('.').map(|(_, s)| s.to_lowercase()).unwrap_or_default();
            // `IconList::installIcon` copies only icon files; the key is set anyway.
            if bora_instance::import::ICON_SUFFIXES.contains(&suffix.as_str()) {
                std::fs::create_dir_all(&self.icons)?;
                std::fs::copy(&logo, self.icons.join(&file))?;
            }
            icon = file.rsplit_once('.').map_or(file.as_str(), |(base, _)| base).to_owned();
        }
        let name = match name.trim() {
            "" => pack.name.clone(),
            name => name.to_owned(),
        };
        let request = Request { name, icon, group: group.map(str::trim).filter(|g| !g.is_empty()).map(str::to_owned) };
        Ok(self.api.install(&self.data, &pack.slug, details, version, &request, progress).await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    /// A failed search reads "network error: …" once, not twice (`{:#}` also
    /// printed the error's source, which was the same error).
    #[test]
    fn network_errors_are_shown_once() {
        let e = anyhow::Error::from(bora_modplatform::Error::Network(bora_net::DownloadError::Network("refused".into())));
        assert_eq!(format!("{e:#}"), "network error: refused");
    }

    /// Serves the pack's API answers, its zip and its logo.
    async fn serve() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let own = base.clone();
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file("bin/version.json", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(br#"{"inheritsFrom":"1.21.1","libraries":[{"name":"net.fabricmc:fabric-loader:0.16.5"}]}"#).unwrap();
        let zip = zip.finish().unwrap().into_inner();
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
                let body = match target.as_str() {
                    "/search?build=multimc&q=fab" => format!(r#"{{"modpacks":[{{"name":"Fab Pack","slug":"fab","iconUrl":"{own}/logo.png"}}]}}"#).into_bytes(),
                    "/modpack/fab?build=multimc" => format!(r#"{{"url":"{own}/fab.zip","solder":null,"minecraft":"1.21.1","version":"2"}}"#).into_bytes(),
                    "/fab.zip" => zip.clone(),
                    "/logo.png" => b"png".to_vec(),
                    _ => Vec::new(),
                };
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = socket.write_all(&[head.as_bytes(), &body].concat()).await;
            }
        });
        base
    }

    #[tokio::test]
    async fn installs_with_the_logo_as_icon() {
        let tmp = tempfile::tempdir().unwrap();
        let base = serve().await;
        let client = Client::open(Some(tmp.path())).unwrap().with_base(&format!("{base}/"));
        let pack = client.search(" fab ").await.unwrap().remove(0);
        let details = client.details(&pack.slug).await.unwrap();
        let versions = client.versions(&pack.slug, &details).await;
        assert_eq!(versions.list, ["2"]);
        let created = client.install(&pack, &details, &versions.selected, "", Some("Packs"), &|_, _| {}).await.unwrap();
        assert_eq!((created.id.as_str(), created.name.as_str()), ("Fab Pack", "Fab Pack"));
        let root = tmp.path().join("instances/Fab Pack");
        let cfg = std::fs::read_to_string(root.join("instance.cfg")).unwrap();
        assert!(cfg.contains("iconKey=technic_fab\n"), "{cfg}");
        assert_eq!(std::fs::read(tmp.path().join("icons/technic_fab.png")).unwrap(), b"png");
        assert!(tmp.path().join("cache/TechnicPacks/logos/fab.png").is_file());
        let pack_file = std::fs::read_to_string(root.join("mmc-pack.json")).unwrap();
        assert!(pack_file.contains("\"net.fabricmc.fabric-loader\"") && pack_file.contains("\"0.16.5\""), "{pack_file}");
    }
}
