//! The FTB pages of the new-instance dialog over `rl_modplatform::ftb`:
//! port of `ui/pages/modplatform/ftb/FtbPage.cpp` (the pack list, the
//! suggested icon `ftb_<safeName>`), of `ui/dialogs/BlockedModsDialog.cpp`'s
//! folders (the downloads folder and the central mods folder), of
//! `ui/pages/modplatform/import_ftb/*` (the FTB App's instances,
//! `FTBAppInstancesPath`, the icon `ftb_<name>_<id>`) and of
//! `NewInstanceDialog::importIconNow`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use rl_modplatform::ftb::app::{self, AppPack, Icon};
use rl_modplatform::ftb::{API, Ftb, Request};
use rl_modplatform::mrpack::Created;
pub use rl_modplatform::ftb::app::{AppPack as AppInstance, Sorting as AppSorting, sort as sort_app};
pub use rl_modplatform::ftb::{Blocked, Modpack, Plan, Sorting, matches, sort};

pub struct Client {
    data: PathBuf,
    icons: PathBuf,
    home: PathBuf,
    /// The folders blocked files are looked for in, and whether their
    /// subfolders count (`BlockedModsDialog::setupWatch`).
    watched: Vec<(PathBuf, bool)>,
    app_path: String,
    api: Ftb,
}

fn group(group: Option<&str>) -> Option<String> {
    group.map(str::trim).filter(|g| !g.is_empty()).map(str::to_owned)
}

impl Client {
    pub fn open(dir: Option<&Path>) -> Result<Client> {
        let data = crate::open_data(dir)?;
        let http = rl_net::job::build_client(&crate::proxy_from(&data.global)).map_err(|e| anyhow::anyhow!("{e}"))?;
        let job = Arc::new(rl_net::NetJob::new(http, crate::job_config(&data.global)?, None));
        let setting = |id: &str| data.global.get(id).map(|v| v.to_qstring());
        let icons = data.path.join(setting("IconsDir")?);
        let watched = vec![
            (data.path.join(setting("DownloadsDir")?), data.global.get("DownloadsDirWatchRecursive")?.to_bool()),
            (data.path.join(setting("CentralModsDir")?), true),
        ];
        let app_path = setting("FTBAppInstancesPath")?;
        let home = PathBuf::from(std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).unwrap_or_default());
        Ok(Client { api: Ftb { job, base: API.into() }, icons, home, watched, app_path, data: data.path })
    }

    /// For tests: another API server.
    pub fn with_base(mut self, base: &str) -> Client {
        self.api.base = base.to_owned();
        self
    }

    /// For tests: another home folder (where the FTB App keeps its settings).
    pub fn with_home(mut self, home: &Path) -> Client {
        self.home = home.to_owned();
        self
    }

    /// The ids of all packs.
    pub async fn list(&self) -> Result<Vec<i64>> {
        Ok(self.api.list().await?)
    }

    /// One pack; `None` if it has no versions.
    pub async fn pack(&self, id: i64) -> Result<Option<Modpack>> {
        Ok(self.api.pack(id).await?)
    }

    /// The logo in Prism's `cache/FTBPacks/logos`, downloaded if needed.
    pub async fn logo(&self, pack: &Modpack) -> Option<PathBuf> {
        self.api.logo(pack, &self.data.join("cache/FTBPacks/logos")).await
    }

    /// The version's manifest; blocked files already in the downloads or
    /// central mods folder are found.
    pub async fn prepare(&self, pack: &Modpack, version: &str) -> Result<Plan> {
        let mut plan = self.api.prepare(pack, version).await?;
        rl_modplatform::ftb::find_blocked(&mut plan.blocked, &self.watched);
        Ok(plan)
    }

    /// Looks again, and in `folder` too ("Add folder" of the dialog).
    pub fn rescan(&self, plan: &mut Plan, folder: Option<&Path>) {
        let mut folders = self.watched.clone();
        folders.extend(folder.map(|f| (f.to_owned(), false)));
        for b in &mut plan.blocked {
            b.local = b.local.take().filter(|p| p.is_file());
        }
        rl_modplatform::ftb::find_blocked(&mut plan.blocked, &folders);
    }

    /// Installs the plan; `name` empty = the pack's. The logo becomes the
    /// icon `ftb_<safeName>`.
    pub async fn install(&self, plan: &Plan, name: &str, group_name: Option<&str>, progress: &dyn Fn(usize, usize)) -> Result<Created> {
        let mut icon = "default".to_owned();
        if let Some(logo) = self.logo(&plan.pack).await {
            let file = format!("ftb_{}", plan.pack.safe_name);
            std::fs::create_dir_all(&self.icons)?;
            std::fs::copy(&logo, self.icons.join(&file))?;
            icon = file.trim_end_matches(".png").to_owned();
        }
        let name = match name.trim() {
            "" => plan.pack.name.clone(),
            name => name.to_owned(),
        };
        let request = Request { name, icon, group: group(group_name) };
        Ok(self.api.install(&self.data, plan, &request, progress).await?)
    }

    /// `ListModel::getUserPath`: the chosen folder, else the FTB App's.
    pub fn app_path(&self) -> String {
        if self.app_path.is_empty() { app::dynamic_path(&self.home) } else { self.app_path.clone() }
    }

    /// `ListModel::setPath`: remembers the folder in `FTBAppInstancesPath`.
    pub fn set_app_path(&mut self, path: &Path) -> Result<()> {
        let path = path.display().to_string();
        crate::open_data(Some(&self.data))?.global.set("FTBAppInstancesPath", path.as_str())?;
        self.app_path = path;
        Ok(())
    }

    /// `ListModel::update`
    pub fn app_instances(&self) -> Vec<AppPack> {
        app::scan(&[self.app_path.as_str(), app::dynamic_path(&self.home).as_str()])
    }

    /// The instance's picture as a PNG, for the list.
    pub fn app_icon(pack: &AppPack) -> Option<Vec<u8>> {
        match &pack.icon {
            Icon::None => None,
            Icon::File(path) => {
                let picture = image::load_from_memory(&std::fs::read(path).ok()?).ok()?;
                let mut out = std::io::Cursor::new(Vec::new());
                picture.write_to(&mut out, image::ImageFormat::Png).ok()?;
                Some(out.into_inner())
            }
            Icon::Logo { .. } => png(&pack.icon),
        }
    }

    /// Copies the FTB App instance; its picture becomes the icon
    /// `ftb_<name>_<id>` (`suggestCurrent` + `importIconNow`).
    pub fn import_app(&self, pack: &AppPack, name: &str, group_name: Option<&str>, progress: &mut dyn FnMut(usize)) -> Result<Created> {
        let file = app::icon_file(pack);
        let data = match &pack.icon {
            Icon::None => None,
            Icon::File(path) => std::fs::read(path).ok(),
            // `saveIconToTempFile`: a PNG, under the `.jpg` name.
            Icon::Logo { .. } => png(&pack.icon),
        };
        let icon = match data {
            Some(bytes) => {
                std::fs::create_dir_all(&self.icons)?;
                std::fs::write(self.icons.join(&file), bytes)?;
                file.trim_end_matches(".jpg").to_owned()
            }
            None => "default".to_owned(),
        };
        let name = match name.trim() {
            "" => pack.name.clone(),
            name => name.to_owned(),
        };
        let request = app::Request { name, icon, group: group(group_name) };
        Ok(app::import(&self.data, pack, &request, progress)?)
    }
}

/// `loadFTBIcon` + `QPixmap::save(…, "PNG")`; `None` if it is no image.
fn png(icon: &Icon) -> Option<Vec<u8>> {
    let Icon::Logo { format, data } = icon else { return None };
    let format = match *format {
        "png" => image::ImageFormat::Png,
        "jpg" => image::ImageFormat::Jpeg,
        "gif" => image::ImageFormat::Gif,
        _ => image::ImageFormat::WebP,
    };
    let picture = image::load_from_memory_with_format(data, format).ok()?;
    let mut out = std::io::Cursor::new(Vec::new());
    picture.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    fn png_bytes() -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(2, 2).write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    /// Serves the pack, its manifest, a file and its logo.
    async fn serve() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let own = base.clone();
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
                    "/api/modpack/all" => br#"{"packs":[7]}"#.to_vec(),
                    "/api/modpack/7" => format!(
                        r#"{{"id":7,"name":"FTB Skies 2","synopsis":"s","description":"d","type":"modpack","featured":false,"installs":1,"plays":1,"updated":1,"authors":[],"tags":[],
                        "art":[{{"id":1,"url":"{own}/logo","type":"square","width":1,"height":1,"compressed":false,"sha1":"","updated":1}}],
                        "versions":[{{"id":70,"name":"1.0","type":"release","updated":1,"specs":{{"id":1,"minimum":1,"recommended":1}}}}]}}"#
                    )
                    .into_bytes(),
                    "/api/modpack/7/70" => format!(
                        r#"{{"id":70,"parent":7,"name":"1.0","type":"release","installs":1,"plays":1,"updated":1,"specs":{{"id":1,"minimum":1,"recommended":1}},
                        "targets":[{{"id":1,"type":"game","name":"minecraft","version":"1.21.1","updated":1}},{{"id":2,"type":"modloader","name":"neoforge","version":"21.1.77","updated":1}}],
                        "files":[{{"id":1,"type":"mod","path":"mods","name":"a.jar","version":"1","url":"{own}/a.jar","sha1":"","clientonly":false,"serveronly":false,"optional":false,"updated":1}},
                                 {{"id":2,"type":"mod","path":"mods","name":"cf.jar","version":"1","sha1":"{}","clientonly":false,"serveronly":false,"optional":false,"updated":1,"curseforge":{{"project":5,"file":6}}}}]}}"#,
                        rl_net::checksum::digest_hex(rl_net::Algorithm::Sha1, b"cf")
                    )
                    .into_bytes(),
                    "/a.jar" => b"a".to_vec(),
                    "/logo" => b"png".to_vec(),
                    _ => Vec::new(),
                };
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = socket.write_all(&[head.as_bytes(), &body].concat()).await;
            }
        });
        base
    }

    #[tokio::test]
    async fn installs_with_the_logo_and_the_downloaded_file() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        // Not the real downloads folder.
        std::fs::write(tmp.path().join("prismlauncher.cfg"), format!("DownloadsDir={}\n", home.path().display())).unwrap();
        let base = serve().await;
        let client = Client::open(Some(tmp.path())).unwrap().with_base(&format!("{base}/api")).with_home(home.path());
        let ids = client.list().await.unwrap();
        let pack = client.pack(ids[0]).await.unwrap().unwrap();
        let mut plan = client.prepare(&pack, "1.0").await.unwrap();
        assert_eq!(plan.blocked[0].local, None);
        // The user downloads it into a folder of their own.
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("cf.jar"), b"cf").unwrap();
        client.rescan(&mut plan, Some(folder.path()));
        assert!(plan.blocked[0].local.is_some());
        let created = client.install(&plan, " ", Some(" FTB "), &|_, _| {}).await.unwrap();
        assert_eq!(created.name, "FTB Skies 2");
        let root = tmp.path().join("instances").join(&created.id);
        let cfg = std::fs::read_to_string(root.join("instance.cfg")).unwrap();
        assert!(cfg.contains("iconKey=ftb_ftbskies2\n"), "{cfg}");
        assert_eq!(std::fs::read(tmp.path().join("icons/ftb_ftbskies2.png")).unwrap(), b"png");
        assert_eq!(std::fs::read(root.join(".minecraft/mods/cf.jar")).unwrap(), b"cf");
        assert!(tmp.path().join("cache/FTBPacks/logos/ftbskies2.png").is_file());
    }

    #[test]
    fn imports_ftb_app_instances_with_their_logo() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        // The FTB App's own folder, from its settings.
        let instances = home.path().join("ftb-instances");
        let ftba = app::ftb_root(home.path());
        std::fs::create_dir_all(ftba.join("storage")).unwrap();
        std::fs::write(ftba.join("storage/settings.json"), format!(r#"{{"instanceLocation":{:?}}}"#, instances.display().to_string())).unwrap();
        let folder = instances.join("abc");
        std::fs::create_dir_all(folder.join(".ftbapp")).unwrap();
        std::fs::write(
            folder.join("instance.json"),
            r#"{"uuid":"abc","id":95,"versionId":1,"name":"Evo","version":"1","mcVersion":"1.20.1","totalPlayTime":0,"modLoader":"fabric-0.16.5"}"#,
        )
        .unwrap();
        std::fs::write(folder.join(".ftbapp/logo"), [&[0u8][..], &png_bytes()].concat()).unwrap();
        let mut client = Client::open(Some(tmp.path())).unwrap().with_home(home.path());
        assert_eq!(client.app_path(), instances.display().to_string());
        let found = client.app_instances();
        assert_eq!(found.len(), 1);
        assert!(Client::app_icon(&found[0]).is_some());
        let created = client.import_app(&found[0], "", None, &mut |_| {}).unwrap();
        let cfg = std::fs::read_to_string(tmp.path().join("instances").join(&created.id).join("instance.cfg")).unwrap();
        assert!(cfg.contains("iconKey=ftb_Evo_95\n"), "{cfg}");
        let icon = std::fs::read(tmp.path().join("icons/ftb_Evo_95.jpg")).unwrap();
        assert!(icon.starts_with(b"\x89PNG"));

        // A chosen folder is remembered and scanned first.
        let other = tempfile::tempdir().unwrap();
        client.set_app_path(other.path()).unwrap();
        assert_eq!(client.app_path(), other.path().display().to_string());
        let reopened = Client::open(Some(tmp.path())).unwrap().with_home(home.path());
        assert_eq!(reopened.app_path(), other.path().display().to_string());
        assert_eq!(reopened.app_instances().len(), 1);
    }
}
