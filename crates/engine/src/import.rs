//! Importing an instance or a modpack from a file, a folder or a URL: port of
//! Prism 12.0.0's `InstanceImportTask.cpp` (`executeTask`, `downloadFromUrl`,
//! the routing in `extractFinished`) and the input handling of
//! `ui/pages/modplatform/ImportPage.cpp` (`updateState`).
//!
//! Prism/MultiMC instances are imported here (`bora_instance::import`);
//! Modrinth packs go to `bora_modplatform::mrpack`, Technic packs to
//! `bora_modplatform::technic` (`processTechnic`), CurseForge packs to
//! `bora_modplatform::flame::pack` (`processFlame`), which needs an API key
//! (D-049): without one they are refused, saying so.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use bora_instance::create::Staging;
use bora_instance::import::{PackType, Source as Local, detect_archive, detect_folder, import_multimc};
use bora_modplatform::Modrinth;
use bora_modplatform::mrpack::{Created, Import, Imported};
use bora_net::{Download, Sink};
use tokio_util::sync::CancellationToken;

/// What the import dialog asks for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Request {
    /// A file, a folder or a URL.
    pub source: String,
    /// Empty = the source's name.
    pub name: String,
    pub group: Option<String>,
    /// Files from unknown sources the user agreed to (Modrinth packs).
    pub approved: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Archive(PathBuf),
    Folder(PathBuf),
    Url(url::Url),
    /// `curseforge://install?addonId=…&fileId=…`
    CurseForge { project: String, file: String },
}

/// `Application::normalizeImportUrl` and `ImportPage::updateState`: an
/// existing path, a `file:` URL, or a web address.
pub fn source(input: &str) -> Result<Source> {
    let input = input.trim();
    if input.is_empty() {
        bail!("Choose a file, a folder or a URL to import");
    }
    let local = |path: PathBuf| if path.is_dir() { Source::Folder(path) } else { Source::Archive(path) };
    if Path::new(input).exists() {
        return Ok(local(PathBuf::from(input)));
    }
    let Ok(url) = url::Url::parse(input) else { bail!("{input} does not exist") };
    match url.scheme() {
        "file" => Ok(local(url.to_file_path().map_err(|()| anyhow!("{input} is not a local file"))?)),
        "http" | "https" => {
            // A MediaFire-style page link (`?client=y`) points at the file this way.
            match input.strip_suffix("?client=y") {
                Some(page) => Ok(Source::Url(url::Url::parse(&format!("{page}/file"))?)),
                None => Ok(Source::Url(url)),
            }
        }
        "curseforge" => {
            // format of url curseforge://install?addonId=IDHERE&fileId=IDHERE
            let value = |key: &str| url.query_pairs().find(|(k, _)| k == key).map(|(_, v)| v.into_owned()).filter(|v| !v.is_empty());
            match (value("addonId"), value("fileId")) {
                (Some(project), Some(file)) => Ok(Source::CurseForge { project, file }),
                _ => bail!("Invalid curseforge link: {input}"),
            }
        }
        other => bail!("{other}: links are not supported"),
    }
}

/// `QUrl::fromPercentEncoding`
fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%'
            && let (Some(Some(h)), Some(Some(l))) = (bytes.get(i + 1).map(|b| hex(*b)), bytes.get(i + 2).map(|b| hex(*b)))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `QFileInfo::completeBaseName`
fn base_name(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((base, _)) if !base.is_empty() => base.to_owned(),
        _ => name.to_owned(),
    }
}

/// `setSuggestedPack(fi.completeBaseName(), …)`: the name a new instance gets
/// unless the user types one. Folders keep their whole name.
pub fn suggested_name(source: &Source) -> String {
    let file = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match source {
        Source::Archive(path) => base_name(&file(path)),
        Source::Folder(path) => file(path),
        Source::Url(url) => base_name(&decode(url.path_segments().and_then(|mut s| s.next_back()).unwrap_or_default())),
        Source::CurseForge { .. } => String::new(),
    }
}

/// `downloadFromUrl`, into `staging` (Prism keeps it in the metacache; D-034).
async fn download(api: &Modrinth, url: &url::Url, staging: &Staging) -> Result<PathBuf> {
    let archive = staging.path().join("download");
    let result = api.job.run(vec![Download::new(url.as_str(), Sink::File(archive.clone()))], None, CancellationToken::new()).await;
    result.into_iter().next().context("nothing was downloaded")?.map_err(|e| anyhow!("Downloading {url} failed: {e}"))?;
    Ok(archive)
}

/// `InstanceImportTask`: creates an instance from what `request` points at.
/// `progress` gets steps done and their total (0 when it is not known).
pub async fn import(api: &Modrinth, dir: &Path, metadata: bool, request: &Request, progress: &dyn Fn(usize, usize)) -> Result<Imported> {
    let data = crate::open_data(Some(dir))?;
    let source = source(&request.source)?;
    let name = match request.name.trim() {
        "" => suggested_name(&source),
        name => name.to_owned(),
    };
    // Holds the download until the import is done.
    let mut _downloaded = None;
    let local = match source {
        Source::CurseForge { project, file } => return curseforge_link(&data.path, &project, &file).await,
        Source::Archive(path) => Local::Archive(path),
        Source::Folder(path) => Local::Folder(path),
        Source::Url(url) => {
            let staging = Staging::new(&data.path)?;
            let archive = download(api, &url, &staging).await?;
            _downloaded = Some(staging);
            Local::Archive(archive)
        }
    };
    let kind = match &local {
        Local::Archive(path) => detect_archive(path),
        Local::Folder(path) => detect_folder(path),
    };
    let group = request.group.as_deref().map(str::trim).filter(|g| !g.is_empty());
    match kind? {
        PackType::MultiMc { root } => {
            let icons = data.path.join(data.global.get("IconsDir")?.to_qstring());
            let done = import_multimc(&data.path, &local, &root, &name, group, &icons, &mut |done, total| progress(done, total))?;
            Ok(Imported::Created(Created { id: done.id, name, optional: 0 }))
        }
        PackType::Modrinth => {
            let Local::Archive(archive) = local else { bail!("A Modrinth modpack is imported from its .mrpack file, not from a folder") };
            let request = Import { archive, name, group: group.map(str::to_owned), approved: request.approved.clone() };
            Ok(bora_modplatform::mrpack::import(api, &data.path, &request, metadata, progress).await?)
        }
        PackType::Flame => {
            let Local::Archive(archive) = local else { bail!("A CurseForge modpack is imported from its .zip file, not from a folder") };
            let client = crate::flame::Client::open(Some(&data.path))?;
            let plan = client.prepare_file(&archive).await?;
            // `promptForUntrustedMods`
            if plan.untrusted.iter().any(|f| !request.approved.contains(f)) {
                return Ok(Imported::Untrusted(plan.untrusted.clone()));
            }
            Ok(Imported::CurseForge(Box::new(plan)))
        }
        PackType::Technic => {
            // `processTechnic`: the icon chosen in the dialog, `default` here.
            let request = bora_modplatform::technic::Request { name, icon: "default".into(), group: group.map(str::to_owned) };
            let created = bora_modplatform::technic::import(&data.path, &local, &request, &mut |done, total| progress(done, total))?;
            Ok(Imported::Created(created))
        }
    }
}

/// `ImportPage::updateState` for a `curseforge://` link: the file must be a
/// modpack (`.zip`) that third-party launchers may download.
async fn curseforge_link(data: &Path, project: &str, file: &str) -> Result<Imported> {
    let client = crate::flame::Client::open(Some(data))?;
    let version = client.api().file(project, file).await?;
    if !version.file_name.ends_with(".zip") {
        bail!("{} is not a modpack", version.file_name);
    }
    if version.url.is_empty() {
        bail!("The modpack {} is blocked for third-parties! Please download it manually.", version.file_name);
    }
    let project = client.api().project(project).await?;
    Ok(Imported::CurseForge(Box::new(client.prepare(&project, &version).await?)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn sources_and_names() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("My Pack.v2.zip");
        std::fs::write(&file, "").unwrap();
        let s = source(file.to_str().unwrap()).unwrap();
        assert_eq!(s, Source::Archive(file.clone()));
        assert_eq!(suggested_name(&s), "My Pack.v2");
        let s = source(url::Url::from_file_path(dir.path()).unwrap().as_str()).unwrap();
        assert_eq!(s, Source::Folder(dir.path().to_owned()));
        let s = source(" https://example.invalid/files/Some%20Pack.mrpack ").unwrap();
        assert_eq!(suggested_name(&s), "Some Pack");
        let Source::Url(url) = source("https://www.mediafire.com/file/abc/pack.zip?client=y").unwrap() else { panic!() };
        assert_eq!(url.as_str(), "https://www.mediafire.com/file/abc/pack.zip/file");
        assert!(source("").is_err());
        assert!(source("/does/not/exist.zip").is_err());
        assert_eq!(source("curseforge://install?addonId=1&fileId=2").unwrap(), Source::CurseForge { project: "1".into(), file: "2".into() });
        assert!(source("curseforge://install?addonId=1").is_err());
    }

    fn zip(path: &Path, entries: &[(&str, &str)]) {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (name, data) in entries {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(data.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }

    /// Serves `body` for every request; returns the base URL.
    async fn serve(body: Vec<u8>) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buf = [0; 4096];
                let _ = socket.read(&mut buf).await;
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(&body).await;
            }
        });
        base
    }

    fn catalog(dir: &Path) -> crate::resources::Catalog {
        crate::resources::Catalog::open(Some(dir), "", &bora_modplatform::Kind::Modpack.into()).unwrap()
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir.join("instances")).unwrap().filter_map(Result::ok).filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }

    #[tokio::test]
    async fn exported_instances_come_back() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let root = crate::create::create(Some(&data), "Original", "", "1.21.4", None).unwrap();
        std::fs::create_dir_all(root.join("minecraft/config")).unwrap();
        std::fs::write(root.join("minecraft/config/a.txt"), "a").unwrap();
        std::fs::write(root.join("minecraft/options.txt"), "o").unwrap();
        let zip_path = tmp.path().join("Original.zip");
        crate::export::instance_zip(Some(&data), "Original", &zip_path, &mut |_, _| {}).unwrap();
        let c = catalog(&data);
        let request = |source: String, name: &str| Request { source, name: name.into(), group: Some("Imported".into()), approved: Vec::new() };

        // A file: the name is the file's.
        let done = c.import(&request(zip_path.display().to_string(), ""), &|_, _| {}).await.unwrap();
        let Imported::Created(created) = done else { panic!() };
        assert_eq!((created.id.as_str(), created.name.as_str()), ("Original(1)", "Original"));
        let copy = data.join("instances/Original(1)");
        assert_eq!(std::fs::read_to_string(copy.join("minecraft/config/a.txt")).unwrap(), "a");
        assert_eq!(std::fs::read(copy.join("mmc-pack.json")).unwrap(), std::fs::read(root.join("mmc-pack.json")).unwrap());
        let uuid = |p: &Path| bora_config::IniFile::load_file(&p.join("instance.cfg"), bora_config::Flavor::native()).unwrap().get("uuid").map(|v| v.to_qstring());
        assert_ne!(uuid(&copy), uuid(&root));

        // A folder, under another name.
        c.import(&request(root.display().to_string(), "From folder"), &|_, _| {}).await.unwrap();
        // A URL, served locally.
        let base = serve(std::fs::read(&zip_path).unwrap()).await;
        let done = c.import(&request(format!("{base}/packs/Served%20Pack.zip"), ""), &|_, _| {}).await.unwrap();
        assert!(matches!(&done, Imported::Created(c) if c.name == "Served Pack"));
        assert_eq!(names(&data), ["From folder", "Original", "Original(1)", "Served Pack"]);
        let (groups, _) = bora_instance::groups::GroupList::load(&data, &data.join("instances")).unwrap();
        assert_eq!(groups.groups["Imported"].instances.len(), 3);
        assert_eq!(std::fs::read_dir(data.join(".staging")).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn other_packs_are_routed_or_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let c = catalog(&data);
        let run = |source: &Path| {
            let request = Request { source: source.display().to_string(), ..Default::default() };
            let c = &c;
            async move { c.import(&request, &|_, _| {}).await }
        };
        let flame = tmp.path().join("cf.zip");
        zip(&flame, &[("manifest.json", "{}"), ("overrides/options.txt", "")]);
        // CurseForge packs go to `processFlame`, which reads the manifest.
        assert!(run(&flame).await.unwrap_err().to_string().contains("Could not understand pack manifest"));
        // A Technic pack whose Minecraft version only the platform knows.
        let technic = tmp.path().join("t.zip");
        zip(&technic, &[("bin/modpack.jar", "")]);
        assert!(run(&technic).await.unwrap_err().to_string().contains("modpack.jar"));
        let unknown = tmp.path().join("u.zip");
        zip(&unknown, &[("readme.txt", "")]);
        assert!(run(&unknown).await.unwrap_err().to_string().contains("recognized"));

        // Modrinth packs go to the .mrpack import, whatever the file is called.
        let index = r#"{"formatVersion":1,"game":"minecraft","name":"P","versionId":"1","dependencies":{"minecraft":"1.21.4"},"files":[]}"#;
        let pack = tmp.path().join("pack.zip");
        zip(&pack, &[("modrinth.index.json", index), ("overrides/options.txt", "o")]);
        let Imported::Created(created) = run(&pack).await.unwrap() else { panic!() };
        assert_eq!(created.name, "pack");
        assert_eq!(std::fs::read_to_string(data.join("instances/pack/minecraft/options.txt")).unwrap(), "o");
        assert!(names(&data) == ["pack"]);
    }

    #[tokio::test]
    async fn technic_packs_are_imported() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let c = catalog(&data);
        let version = r#"{"inheritsFrom":"1.12.2","libraries":[{"name":"net.minecraftforge:forge:1.12.2-14.23.5.2860"}]}"#;
        let pack = tmp.path().join("Tekkit Legends.zip");
        zip(&pack, &[("bin/version.json", version), ("mods/a.jar", "a"), ("config/b.cfg", "b")]);
        let request = Request { source: pack.display().to_string(), group: Some("Technic".into()), ..Default::default() };
        let Imported::Created(created) = c.import(&request, &|_, _| {}).await.unwrap() else { panic!() };
        assert_eq!((created.id.as_str(), created.name.as_str()), ("Tekkit Legends", "Tekkit Legends"));
        let root = data.join("instances/Tekkit Legends");
        // Everything goes into the game folder.
        assert_eq!(std::fs::read_to_string(root.join("minecraft/mods/a.jar")).unwrap(), "a");
        assert!(root.join("minecraft/bin/version.json").is_file());
        let pack = bora_instance::pack::PackProfileFile::parse(&std::fs::read(root.join("mmc-pack.json")).unwrap()).unwrap();
        let found: Vec<(&str, &str)> = pack.components.iter().map(|c| (c.uid.as_str(), c.version.as_str())).collect();
        assert_eq!(found, [("net.minecraft", "1.12.2"), ("net.minecraftforge", "14.23.5.2860")]);
        let (groups, _) = bora_instance::groups::GroupList::load(&data, &data.join("instances")).unwrap();
        assert!(groups.groups["Technic"].instances.contains("Tekkit Legends"));
        // The same from a folder.
        let folder = tmp.path().join("Unpacked");
        std::fs::create_dir_all(folder.join("bin")).unwrap();
        std::fs::write(folder.join("bin/version.json"), version).unwrap();
        c.import(&Request { source: folder.display().to_string(), ..Default::default() }, &|_, _| {}).await.unwrap();
        assert!(data.join("instances/Unpacked/minecraft/bin/version.json").is_file());
        assert_eq!(std::fs::read_dir(data.join(".staging")).unwrap().count(), 0);
    }
}
