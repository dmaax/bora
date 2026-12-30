//! CurseForge against the mock API (`tests/fixtures/curseforge`, hand-written
//! in the shapes Prism 12.0.0 parses): the requests Prism's `FlameAPI.cpp`
//! makes, `FileResolvingTask`, `FlameCreationTask` (new instance and update),
//! blocked files with the Modrinth fallback, `FlameCheckUpdate`,
//! `EnsureMetadataTask`'s fingerprints and `FlamePackExportTask`.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bora_engine::flame::{Answers, Client, Request};
use bora_mock_curseforge::{Mock, start};
use bora_modplatform::flame::Flame;
use bora_modplatform::{Kind, Provider, Target};
use bora_net::{JobConfig, NetJob};

const KEY: &str = "mock-key";

fn job() -> Arc<NetJob> {
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    Arc::new(NetJob::new(client, JobConfig { retry_limit: 0, ..JobConfig::default() }, None))
}

/// A data folder whose settings hold `settings` lines.
fn data(settings: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("prismlauncher.cfg"), format!("[General]\nConfigVersion=1.3\nNetworkRetryLimit=0\n{settings}")).unwrap();
    dir
}

fn client(dir: &Path, mock: &Mock) -> Client {
    Client::open(Some(dir)).unwrap().with_base(&mock.api()).with_modrinth_base(&mock.modrinth())
}

fn read(path: impl AsRef<Path>) -> String {
    std::fs::read_to_string(path.as_ref()).unwrap_or_else(|e| panic!("{}: {e}", path.as_ref().display()))
}

#[tokio::test]
async fn without_a_key_nothing_is_asked() {
    let mock = start(KEY).await;
    let api = Flame::new(job(), &mock.api(), "");
    let error = api.search(Kind::Modpack, "", "", &[], 0, 1).await.unwrap_err();
    assert!(error.to_string().contains("no CurseForge API key"), "{error}");
    assert!(mock.requests().is_empty());
    let dir = data("");
    assert!(!bora_engine::flame::available(Some(dir.path())), "no built-in key, no override");
    // Prism's old name of the setting is read too.
    let dir = data("CFKeyOverride=mock-key\n");
    assert!(bora_engine::flame::available(Some(dir.path())));
    // A wrong key is refused by the server.
    let api = Flame::new(job(), &mock.api(), "wrong");
    assert!(api.project("1001").await.is_err());
}

#[tokio::test]
async fn requests_are_prisms() {
    let mock = start(KEY).await;
    let api = Flame::new(job(), &mock.api(), KEY);
    let packs = api.search(Kind::Modpack, "example", "", &[], 0, 1).await.unwrap();
    assert_eq!(packs.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Example Pack"]);
    assert_eq!((packs[0].provider, packs[0].author.as_str(), packs[0].downloads), (Provider::Flame, "Alice", 31337));
    let mods = api.search(Kind::Mod, "", "1.20.1", &["forge"], 25, 2).await.unwrap();
    assert!(mods.is_empty());
    let versions = api.versions(Kind::Mod, "1001", "1.20.1", &["forge"]).await.unwrap();
    assert_eq!(versions.iter().map(|v| v.id.as_str()).collect::<Vec<_>>(), ["2002", "2001"]);
    let both = api.versions(Kind::Mod, "1001", "1.20.1", &["quilt", "fabric"]).await.unwrap();
    assert_eq!(both.iter().map(|v| v.id.as_str()).collect::<Vec<_>>(), ["2003"], "several loaders are filtered here");
    let categories = api.categories(Kind::Modpack).await.unwrap();
    assert_eq!(categories, [("4475".to_owned(), "Adventure and RPG".to_owned())]);
    assert_eq!(api.changelog("1001", "2002").await, "<ul><li>Changes of file 2002</li></ul>");
    let requests = mock.requests();
    assert_eq!(requests[0], "GET /v1/mods/search?gameId=432&classId=4471&index=0&pageSize=25&searchFilter=example&sortField=1&sortOrder=desc");
    assert_eq!(requests[1], "GET /v1/mods/search?gameId=432&classId=6&index=25&pageSize=25&sortField=2&sortOrder=desc&modLoaderTypes=%5B1%5D&gameVersion=1.20.1");
    assert_eq!(requests[2], "GET /v1/mods/1001/files?pageSize=10000&gameVersion=1.20.1&modLoaderType=1");
    assert_eq!(requests[3], "GET /v1/mods/1001/files?pageSize=10000&gameVersion=1.20.1");
    assert_eq!(requests[4], "GET /v1/categories?gameId=432&classId=4471");
    assert!(mock.log.lock().unwrap().iter().all(|s| s.key == KEY));
}

fn instance(dir: &Path, id: &str) -> PathBuf {
    dir.join("instances").join(id)
}

#[tokio::test]
async fn packs_install_and_update() {
    let mock = start(KEY).await;
    let dir = data("FlameKeyOverride=mock-key\nDownloadsDir=downloads\n");
    let c = client(dir.path(), &mock);
    let pack = c.api().project("3001").await.unwrap();
    let versions = c.pack_versions("3001").await.unwrap();
    assert_eq!(versions.iter().map(|v| v.name.as_str()).collect::<Vec<_>>(), ["Example Pack 1.1.0", "Example Pack 1.0.0"]);

    // 1.0.0: no blocked file, one optional resource pack.
    let plan = c.prepare(&pack, &versions[1]).await.unwrap();
    assert_eq!(plan.optional(), ["resourcepacks/pretty-textures-1.20.zip"]);
    assert!(plan.blocked_mods(&[]).is_empty() && plan.untrusted.is_empty());
    assert_eq!(plan.loader, Some(("net.minecraftforge".into(), "47.2.0".into())));
    let answers = Answers { metadata: true, ..Answers::default() };
    let created = c.install(plan, &Request::default(), &answers, &|_, _| {}).await.unwrap();
    assert_eq!((created.id.as_str(), created.name.as_str(), created.optional), ("Example Pack", "Example Pack", 1));
    let root = instance(dir.path(), &created.id);
    let game = root.join("minecraft");
    assert!(game.join("mods/example-mod-1.0.0.jar").is_file() && game.join("mods/library-mod-3.0.jar").is_file());
    assert!(game.join("resourcepacks/pretty-textures-1.20.zip.disabled").is_file());
    assert_eq!(read(game.join("config/example.cfg")), "pack=1.0.0\n");
    assert_eq!(read(root.join("flame/overrides.txt")), "config/example.cfg\n");
    assert!(read(root.join("flame/manifest.json")).contains("\"version\": \"1.0.0\""));
    let cfg = read(root.join("instance.cfg"));
    for line in ["ManagedPack=true", "ManagedPackType=flame", "ManagedPackID=3001", "ManagedPackVersionID=4001", "ManagedPackVersionName=1.0.0", "ManagedPackName=Example Pack", "iconKey=flame", "OverrideMemory=true"] {
        assert!(cfg.contains(line), "{line} in {cfg}");
    }
    assert!(cfg.contains("MaxMemAlloc="));
    let mmc = read(root.join("mmc-pack.json"));
    assert!(mmc.contains("\"uid\": \"net.minecraftforge\"") && mmc.contains("\"version\": \"47.2.0\"") && mmc.contains("\"version\": \"1.20.1\""), "{mmc}");
    // Prism's metadata for CurseForge mods, locked to the pack.
    let meta = read(game.join("mods/.index/example-mod.pw.toml"));
    for line in ["mode = \"metadata:curseforge\"", "file-id = 2001", "project-id = 1001", "x-prismlauncher-lock-update = true", "hash-format = \"sha1\"", "[update.curseforge]"] {
        assert!(meta.contains(line), "{line} in {meta}");
    }

    // The instance's page: its pack and versions.
    let (project, list, current) = c.managed_pack(&created.id).await.unwrap();
    assert_eq!((project.id.as_str(), list.len(), current.as_str()), ("3001", 2, "4001"));

    // 1.1.0: a blocked file (in the downloads folder), one Modrinth has, a new mod version.
    let plan = c.prepare(&pack, &versions[0]).await.unwrap();
    let blocked = plan.blocked_mods(&[]);
    assert_eq!(blocked.len(), 1, "the fallback file came from Modrinth");
    assert_eq!(blocked[0].name, "blocked-mod-2.0.jar");
    assert_eq!(blocked[0].website_url, "https://www.curseforge.com/minecraft/mc-mods/blocked-mod/download/2101");
    assert_eq!(blocked[0].target_folder, "mods");
    let downloads = dir.path().join("downloads");
    std::fs::create_dir_all(&downloads).unwrap();
    let local = downloads.join("blocked-mod-2.0.jar");
    std::fs::write(&local, "the blocked mod's bytes\n").unwrap();
    let mut session = bora_engine::blocked::Session::new(blocked, bora_engine::blocked::HashType::Sha1, bora_engine::blocked::settings(Some(dir.path())).unwrap());
    session.start();
    assert!(session.all_matched(), "found by its sha1: {:?}", session.mods);
    let answers = Answers { selected: vec!["resourcepacks/pretty-textures-1.20.zip".into()], blocked: session.mods, metadata: true };
    std::fs::write(game.join("config/example.cfg"), "edited").unwrap();
    c.update(&created.id, plan, &answers, &|_, _| {}).await.unwrap();
    assert!(!game.join("mods/example-mod-1.0.0.jar").exists());
    // What can be downloaded again is not kept (as for Modrinth packs).
    assert!(!root.join("flame/previous/minecraft/mods/example-mod-1.0.0.jar").exists());
    assert_eq!(read(root.join("flame/previous/minecraft/config/example.cfg")), "edited");
    for file in ["mods/example-mod-1.1.0.jar", "mods/library-mod-3.0.jar", "mods/blocked-mod-2.0.jar", "mods/fallback-mod-1.0.jar", "mods/bundled.jar"] {
        assert!(game.join(file).is_file(), "{file}");
    }
    // An unchanged file is not touched, even if now selected (Prism skips its download).
    assert!(game.join("resourcepacks/pretty-textures-1.20.zip.disabled").is_file());
    assert_eq!(read(game.join("mods/fallback-mod-1.0.jar")), "the fallback mod's bytes\n");
    assert_eq!(read(game.join("config/example.cfg")), "pack=1.1.0\n");
    let cfg = read(root.join("instance.cfg"));
    assert!(cfg.contains("ManagedPackVersionID=4002") && cfg.contains("ManagedPackVersionName=1.1.0"), "{cfg}");
    assert!(read(root.join("mmc-pack.json")).contains("47.2.20"));
    let requests = mock.requests();
    assert_eq!(requests.iter().filter(|r| r.starts_with("GET /download/2201")).count(), 1, "unchanged files are kept");
    assert!(requests.iter().any(|r| r.starts_with("POST /modrinth/version_files") && r.contains(r#""algorithm":"sha1""#)), "{requests:?}");
    assert!(requests.iter().any(|r| r.starts_with("POST /v1/mods/files") && r.contains("\"fileIds\"")));
    assert!(requests.iter().any(|r| r.starts_with("POST /v1/mods ") && r.contains("\"modIds\"")));

    // Back to 1.0.0: the blocked file cannot be downloaded again, so it is kept aside.
    let plan = c.prepare(&pack, &versions[1]).await.unwrap();
    c.update(&created.id, plan, &Answers::default(), &|_, _| {}).await.unwrap();
    assert!(!game.join("mods/blocked-mod-2.0.jar").exists() && game.join("mods/example-mod-1.0.0.jar").is_file());
    assert!(root.join("flame/previous/minecraft/mods/blocked-mod-2.0.jar").is_file());
    assert!(!root.join("flame/previous/minecraft/mods/example-mod-1.1.0.jar").exists());
    assert!(read(root.join("instance.cfg")).contains("ManagedPackVersionID=4001"));

    // A pack only its website gives out.
    let locked = c.api().project("3002").await.unwrap();
    let file = c.pack_versions("3002").await.unwrap().remove(0);
    let error = c.prepare(&locked, &file).await.unwrap_err().to_string();
    assert!(error.contains("https://www.curseforge.com/minecraft/modpacks/locked-pack/download/4101"), "{error}");
}

fn zip(path: &Path, entries: &[(&str, &str)]) {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    for (name, data) in entries {
        zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(data.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

#[tokio::test]
async fn zips_with_only_overrides_need_no_key() {
    let dir = data("");
    let archive = dir.path().join("Overrides Pack.zip");
    let manifest = r#"{"manifestType":"minecraftModpack","manifestVersion":1,"name":"Overrides Pack","version":"2","author":"Me",
        "minecraft":{"version":"1.20.1","modLoaders":[{"id":"fabric-0.15.0","primary":true}]},"files":[],"overrides":"overrides"}"#;
    zip(&archive, &[("manifest.json", manifest), ("overrides/options.txt", "o"), ("overrides/mods/own.jar", "j"), ("modlist.html", "<ul></ul>")]);
    let api = bora_modplatform::Modrinth { job: job(), base: "http://127.0.0.1:9".into(), token: String::new() };
    let mut request = bora_engine::import::Request { source: archive.to_string_lossy().into_owned(), ..Default::default() };
    // `promptForUntrustedMods`: the pack's own mods need the user's agreement.
    let found = bora_engine::import::import(&api, dir.path(), true, &request, &|_, _| {}).await.unwrap();
    assert_eq!(found, bora_engine::resources::Imported::Untrusted(vec!["mods/own.jar".into()]));
    request.approved = vec!["mods/own.jar".into()];
    let bora_engine::resources::Imported::CurseForge(plan) = bora_engine::import::import(&api, dir.path(), true, &request, &|_, _| {}).await.unwrap() else { panic!() };
    let catalog = bora_engine::resources::Catalog::open(Some(dir.path()), "", &Kind::Modpack.into()).unwrap();
    let request = Request { name: "Overrides Pack".into(), ..Request::default() };
    let created = catalog.finish_flame(*plan, &request, Answers::default(), &|_, _| {}).await.unwrap();
    let root = instance(dir.path(), &created.id);
    assert!(root.join("minecraft/options.txt").is_file() && root.join("minecraft/mods/own.jar").is_file());
    assert!(!root.join("modlist.html").exists(), "only the overrides are used (D-049b)");
    let cfg = read(root.join("instance.cfg"));
    assert!(cfg.contains("ManagedPackType=flame") && cfg.contains("ManagedPackID=\n") && cfg.contains("ManagedPackName=Overrides Pack"), "{cfg}");
    assert!(!cfg.contains("OverrideMemory"), "no recommendedRam");
    assert!(read(root.join("mmc-pack.json")).contains("net.fabricmc.fabric-loader"));
    // With files and no key, the API is not asked and says why.
    let archive = dir.path().join("with-files.zip");
    zip(&archive, &[("manifest.json", &manifest.replace(r#""files":[]"#, r#""files":[{"projectID":1001,"fileID":2001}]"#))]);
    let request = bora_engine::import::Request { source: archive.to_string_lossy().into_owned(), ..Default::default() };
    let error = bora_engine::import::import(&api, dir.path(), true, &request, &|_, _| {}).await.unwrap_err();
    assert!(format!("{error:#}").contains("no CurseForge API key"), "{error:#}");
}

#[tokio::test]
async fn mods_from_curseforge() {
    let mock = start(KEY).await;
    let api = Flame::new(job(), &mock.api(), KEY);
    let folder = tempfile::tempdir().unwrap();
    let target = Target { kind: Kind::Mod, folder: folder.path().to_owned(), minecraft: "1.20.1".into(), loaders: vec!["forge"] };
    // Dependencies: Library Mod is required, Pretty Textures only optional.
    let project = api.project("1001").await.unwrap();
    let version = api.versions(Kind::Mod, "1001", "1.20.1", &["forge"]).await.unwrap().remove(0);
    let plan = target.plan(&api, project, version, true).await.unwrap();
    assert_eq!(plan.items.iter().map(|i| i.project.name.as_str()).collect::<Vec<_>>(), ["Example Mod", "Library Mod"]);
    let done = target.install(&api.job, &plan.items, true).await;
    assert_eq!((done.names.len(), done.failed.len()), (2, 0), "{:?}", done.failed);
    // A file only the website gives out is refused, pointing there.
    let blocked = bora_modplatform::Item { project: api.project("1002").await.unwrap(), version: api.versions(Kind::Mod, "1002", "1.20.1", &["forge"]).await.unwrap().remove(0) };
    let done = target.install(&api.job, &[blocked], true).await;
    assert!(done.failed[0].1.to_string().contains("blocked-mod/download/2101"), "{:?}", done.failed);

    // An older file with metadata and one without: the update check (Modrinth knows nothing here).
    std::fs::remove_file(folder.path().join("example-mod-1.1.0.jar")).unwrap();
    std::fs::remove_dir_all(folder.path().join(".index")).unwrap();
    let old = reqwest::get(format!("{}/download/2001", mock.base)).await.unwrap().bytes().await.unwrap();
    std::fs::write(folder.path().join("example-mod-1.0.0.jar"), &old).unwrap();
    let modrinth = bora_modplatform::Modrinth { job: job(), base: format!("{}/modrinth-none", mock.base), token: String::new() };
    // Modrinth's lookups fail (404): only CurseForge answers; that is an error for the check.
    assert!(target.check_with(&modrinth, Some(&api), &[]).await.is_err());
    let modrinth = bora_modplatform::Modrinth { job: job(), base: mock.modrinth(), token: String::new() };
    let check = target.check_with(&modrinth, Some(&api), &[]).await.unwrap();
    let names: Vec<(&str, &str, &str)> = check.updates.iter().map(|u| (u.item.project.name.as_str(), u.old.as_str(), u.item.version.id.as_str())).collect();
    assert_eq!(names, [("Example Mod", "Example Mod 1.0.0", "2002")], "skipped: {:?}", check.skipped);
    assert_eq!(check.updates[0].item.version.changelog, "<ul><li>Changes of file 2002</li></ul>");
    assert!(check.updates[0].item.project.provider == Provider::Flame);
    // The fingerprint found the files' metadata.
    let meta = read(folder.path().join(".index/example-mod.pw.toml"));
    assert!(meta.contains("file-id = 2001"), "{meta}");
    assert!(mock.requests().iter().any(|r| r.starts_with("POST /v1/fingerprints")));
}

#[tokio::test]
async fn export_finds_files_by_fingerprint() {
    let mock = start(KEY).await;
    let api = Flame::new(job(), &mock.api(), KEY);
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("inst");
    let game = root.join("minecraft");
    std::fs::create_dir_all(game.join("mods")).unwrap();
    std::fs::create_dir_all(game.join("resourcepacks")).unwrap();
    std::fs::create_dir_all(game.join("config")).unwrap();
    let get = |id: &'static str| {
        let base = mock.base.clone();
        async move { reqwest::get(format!("{base}/download/{id}")).await.unwrap().bytes().await.unwrap() }
    };
    std::fs::write(game.join("mods/library.jar.disabled"), get("2201").await).unwrap();
    std::fs::write(game.join("resourcepacks/pretty.zip"), get("2301").await).unwrap();
    std::fs::write(game.join("mods/unknown.jar"), "nobody knows").unwrap();
    std::fs::write(game.join("config/a.cfg"), "a").unwrap();
    let pack = bora_instance::pack::PackProfileFile::parse(br#"{"components":[{"uid":"net.minecraft","version":"1.20.1"},{"uid":"net.minecraftforge","version":"47.2.0"}],"formatVersion":1}"#).unwrap();
    let filter = bora_modplatform::packexport::filter(&root, &game, &[]);
    let options = bora_modplatform::flame::export::Options { name: "P".into(), version: "1".into(), author: "Me".into(), optional_files: true, recommended_ram: 2048 };
    let output = dir.path().join("p.zip");
    bora_modplatform::flame::export::export(&api, &options, &game, &pack, &filter, true, &output, &mut |_, _| {}).await.unwrap();
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&output).unwrap()).unwrap();
    let mut names: Vec<String> = zip.file_names().map(str::to_owned).collect();
    names.sort();
    assert_eq!(names, ["manifest.json", "modlist.html", "overrides/config/a.cfg", "overrides/mods/unknown.jar"]);
    let mut manifest = String::new();
    zip.by_name("manifest.json").unwrap().read_to_string(&mut manifest).unwrap();
    assert_eq!(
        manifest,
        r#"{"author":"Me","files":[{"fileID":2201,"projectID":1003,"required":false},{"fileID":2301,"projectID":1004,"required":true}],"manifestType":"minecraftModpack","manifestVersion":1,"minecraft":{"modLoaders":[{"id":"forge-47.2.0","primary":true}],"recommendedRam":2048,"version":"1.20.1"},"name":"P","overrides":"overrides","version":"1"}"#
    );
    let mut html = String::new();
    zip.by_name("modlist.html").unwrap().read_to_string(&mut html).unwrap();
    assert_eq!(
        html,
        "<ul><li><a href=\"https://www.curseforge.com/projects/1003\">Library Mod (by Alice)</a></li>\n<li><a href=\"https://www.curseforge.com/projects/1004\">Pretty Textures (by Dave)</a></li>\n</ul>"
    );
}
