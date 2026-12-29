//! Against responses recorded from api.modrinth.com (2026-12-03,
//! `tests/fixtures/modrinth`) and Prism's own packwiz test data.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use bora_instance::create::Staging;
use bora_modplatform::{Item, Kind, Modrinth, Project, Target, Version, packwiz};
use bora_net::{Algorithm, JobConfig, NetJob};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

const MOD_MENU: &str = "mOgUt4GM";
const FABRIC_API: &str = "P7dR8mSH";
const JAR: &[u8] = b"not really a jar";

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures")
}

/// Serves the recordings; returns the client and the requested paths.
async fn server() -> (Modrinth, Arc<Mutex<Vec<String>>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let log = Arc::new(Mutex::new(Vec::new()));
    let seen = log.clone();
    tokio::spawn(async move {
        loop {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = BufReader::new(socket);
            let mut line = String::new();
            socket.read_line(&mut line).await.unwrap();
            let target = line.split(' ').nth(1).unwrap().to_owned();
            let (mut header, mut length) = (String::new(), 0);
            while socket.read_line(&mut header).await.unwrap() > 2 {
                if let Some(n) = header.to_lowercase().strip_prefix("content-length:") {
                    length = n.trim().parse().unwrap();
                }
                header.clear();
            }
            let mut request = vec![0; length];
            socket.read_exact(&mut request).await.unwrap();
            let request = String::from_utf8(request).unwrap();
            let parts: Vec<&str> = target.split('?').next().unwrap().split('/').skip(1).collect();
            let file = match parts[..] {
                ["search"] => "search.json".to_owned(),
                ["project", id] => format!("project-{id}.json"),
                ["project", id, "version"] => format!("versions-{id}.json"),
                _ => String::new(),
            };
            let body = match parts[..] {
                ["jar"] => Ok(JAR.to_vec()),
                ["jar", other] => Ok(other.as_bytes().to_vec()),
                // Quilted Fabric API has no version for this game version.
                ["project", "qvIfYCYJ", "version"] => Ok(b"[]".to_vec()),
                // Recorded for Mod Menu 13.0.3, whose file is JAR here.
                ["version_files", ..] if request.contains(r#""1.0""#) => Ok(b"{}".to_vec()),
                ["version_files", ..] => {
                    let text = std::fs::read_to_string(fixtures().join("modrinth").join(parts.join("-") + ".json")).unwrap();
                    let old: serde_json::Value = serde_json::from_str(&text).unwrap();
                    let old = old.as_object().unwrap().keys().next().unwrap();
                    Ok(text.replace(old, &bora_net::checksum::digest_hex(Algorithm::Sha512, JAR)).into_bytes())
                }
                ["projects"] => std::fs::read_to_string(fixtures().join("modrinth/project-mOgUt4GM.json")).map(|p| format!("[{p}]").into_bytes()),
                _ => std::fs::read(fixtures().join("modrinth").join(file)),
            };
            seen.lock().unwrap().push(target + &request);
            let (status, body) = body.map_or(("404 Not Found", Vec::new()), |b| ("200 OK", b));
            let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = socket.write_all(&[head.as_bytes(), &body].concat()).await;
        }
    });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let job = Arc::new(NetJob::new(client, JobConfig { retry_limit: 0, ..JobConfig::default() }, None));
    (Modrinth { job, base, token: String::new() }, log)
}

fn target(folder: &Path) -> Target {
    Target { kind: Kind::Mod, folder: folder.to_owned(), minecraft: "1.21.4".into(), loaders: vec!["fabric"] }
}

#[tokio::test]
async fn search_sends_prisms_facets() {
    let (api, log) = server().await;
    let hits = api.search(Kind::Mod, "mod menu", "1.21.4", &["fabric"], 0).await.unwrap();
    assert_eq!((hits[0].name.as_str(), hits[0].id.as_str(), hits[0].slug.as_str()), ("Mod Menu", MOD_MENU, "modmenu"));
    assert!(hits[0].downloads > 0 && !hits[0].author.is_empty());
    let url = log.lock().unwrap()[0].replace("%22", "\"").replace("%5B", "[").replace("%5D", "]").replace("%3A", ":").replace("%2C", ",");
    assert!(url.ends_with(r#"facets=[["categories:fabric"],["versions:1.21.4"],["project_type:mod"]]"#), "{url}");
}

async fn plan(api: &Modrinth, t: &Target) -> bora_modplatform::Plan {
    let version = api.versions(t.kind, MOD_MENU, &t.minecraft, &t.loaders).await.unwrap().remove(0);
    t.plan(api, api.project(MOD_MENU).await.unwrap(), version, true).await.unwrap()
}

#[tokio::test]
async fn dependencies_are_installed_once() {
    let (api, _) = server().await;
    let dir = tempfile::tempdir().unwrap();
    let t = target(dir.path());
    let mut p = plan(&api, &t).await;
    let names: Vec<&str> = p.items.iter().map(|i| i.project.name.as_str()).collect();
    assert_eq!((names, p.missing.len()), (vec!["Mod Menu", "Text Placeholder API", "Fabric API"], 0));

    // The recorded hashes belong to the real jars: a different file is rejected.
    for i in &mut p.items {
        i.version.url = format!("{}/jar", api.base);
    }
    let bad = t.install(&api.job, &p.items[..1], true).await;
    assert_eq!((bad.names.len(), bad.failed.len()), (0, 1));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);

    for i in &mut p.items {
        i.version.hash = bora_net::checksum::digest_hex(Algorithm::Sha512, JAR);
    }
    let done = t.install(&api.job, &p.items, true).await;
    assert!(done.failed.is_empty(), "{:?}", done.failed);
    assert!(dir.path().join("modmenu-13.0.4.jar").is_file());
    assert_eq!(plan(&api, &t).await.items.len(), 1, "installed dependencies are skipped");

    // Updating replaces the old file, even a disabled one, and the metadata.
    std::fs::rename(dir.path().join("modmenu-13.0.4.jar"), dir.path().join("modmenu-13.0.4.jar.disabled")).unwrap();
    let mut new: Item = p.items[0].clone();
    new.version.file_name = "modmenu-14.jar".into();
    assert!(t.install(&api.job, &[new], true).await.failed.is_empty());
    assert!(dir.path().join("modmenu-14.jar").is_file() && !dir.path().join("modmenu-13.0.4.jar.disabled").exists());
    assert_eq!(packwiz::read(&dir.path().join(".index/modmenu.pw.toml")).unwrap().file_name, "modmenu-14.jar");
}

#[tokio::test]
async fn quilt_falls_back_to_fabric_api() {
    let (api, log) = server().await;
    let dir = tempfile::tempdir().unwrap();
    let t = Target { loaders: vec!["quilt", "fabric"], ..target(dir.path()) };
    let mut p = plan(&api, &t).await;
    assert!(log.lock().unwrap().iter().any(|u| u.starts_with("/project/qvIfYCYJ/version")));
    assert!(p.missing.is_empty() && p.items.iter().any(|i| i.project.id == FABRIC_API));

    // A dependency that is gone from Modrinth is reported; the rest still installs.
    let mut item = p.items.remove(0);
    item.version.dependencies[0].project_id = "gone".into();
    let p = t.plan(&api, item.project, item.version, true).await.unwrap();
    assert_eq!((p.missing, p.items.len()), (vec!["gone".to_owned()], 2));
}

#[tokio::test]
async fn updates_are_found_for_files_without_metadata() {
    let (api, log) = server().await;
    let dir = tempfile::tempdir().unwrap();
    let mut t = target(dir.path());
    std::fs::write(dir.path().join("renamed.jar.disabled"), JAR).unwrap();
    std::fs::write(dir.path().join("other.jar"), b"unknown").unwrap();
    let check = t.check(&api, &["release".into()]).await.unwrap();
    assert_eq!(check.skipped, [("other.jar".to_owned(), "not found on Modrinth")]);
    let u = &check.updates[0];
    assert_eq!((check.updates.len(), u.old.as_str(), u.item.version.number.as_str(), u.enabled), (1, "13.0.3", "13.0.4", false));
    assert!(!u.item.version.changelog.is_empty());
    let meta = dir.path().join(".index/modmenu.pw.toml");
    assert_eq!(packwiz::read(&meta).unwrap().file_name, "renamed.jar");
    let last = || log.lock().unwrap().last().unwrap().clone();
    assert!(last().contains(r#""version_types":["release"]"#), "{}", last());

    // Installing replaces a disabled file of the same name.
    let mut item = u.item.clone();
    item.version.file_name = "renamed.jar".into();
    item.version.url = format!("{}/jar", api.base);
    item.version.hash = bora_net::checksum::digest_hex(Algorithm::Sha512, JAR);
    assert!(t.install(&api.job, &[item], true).await.failed.is_empty());
    assert!(dir.path().join("renamed.jar").exists() && !dir.path().join("renamed.jar.disabled").exists());

    // D-019: another loader's build is only offered for mods that never
    // supported the instance's loader.
    let edit = |from: &str, to: &str| std::fs::write(&meta, std::fs::read_to_string(&meta).unwrap().replace(from, to)).unwrap();
    let asked = |log: &[String]| log.iter().filter(|r| r.starts_with("/version_files/update")).map(|r| r.contains("forge")).collect::<Vec<_>>();
    t.minecraft = "1.0".into();
    edit(r#"["quilt", "fabric"]"#, r#"["forge", "fabric"]"#);
    log.lock().unwrap().clear();
    let check = t.check(&api, &[]).await.unwrap();
    assert!(check.skipped.contains(&("renamed.jar".to_owned(), "no version for this game version and loader")));
    assert_eq!(asked(&log.lock().unwrap()), [false]);
    edit(r#"["forge", "fabric"]"#, r#"["forge"]"#);
    log.lock().unwrap().clear();
    t.check(&api, &[]).await.unwrap();
    assert_eq!(asked(&log.lock().unwrap()), [true]);

    edit("lock-update = false", "lock-update = true");
    let check = t.check(&api, &[]).await.unwrap();
    assert_eq!(check.updates.len(), 0);
    assert!(check.skipped.contains(&("renamed.jar".to_owned(), "locked to the installed version")));
}

fn mrpack(path: &Path, index: serde_json::Value, files: &[&str]) {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    let options = zip::write::SimpleFileOptions::default();
    zip.start_file("modrinth.index.json", options).unwrap();
    std::io::Write::write_all(&mut zip, index.to_string().as_bytes()).unwrap();
    for name in files {
        zip.start_file(*name, options).unwrap();
        std::io::Write::write_all(&mut zip, name.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

#[tokio::test]
async fn modpacks_become_instances() {
    let (api, _) = server().await;
    let data = tempfile::tempdir().unwrap();
    let file = |path: &str, client: &str, sha512: &str| {
        serde_json::json!({ "path": path, "hashes": { "sha512": sha512 }, "env": { "client": client, "server": "required" },
            "downloads": [format!("{}/gone", api.base), format!("{}/jar", api.base)] })
    };
    let hash = bora_net::checksum::digest_hex(Algorithm::Sha512, JAR);
    let index = |files: Vec<serde_json::Value>| {
        serde_json::json!({ "formatVersion": 1, "game": "minecraft", "versionId": "1", "name": "My Pack", "files": files,
            "dependencies": { "minecraft": "1.21.4", "fabric-loader": "0.16.10" } })
    };
    let project = Project { id: "PACK".into(), name: "My: Pack".into(), ..Project::default() };
    let version = Version { id: "VER".into(), name: "v1".into(), ..Version::default() };
    let install = async |index: serde_json::Value, files: &[&str]| {
        let archive = data.path().join("pack.mrpack");
        mrpack(&archive, index, files);
        bora_modplatform::mrpack::create(&api, Staging::new(data.path()).unwrap(), &archive, &project, &version, true, &|_, _| {}).await
    };
    let files = vec![file("mods/modmenu.jar", "required", &hash), file("resourcepacks/extra.zip", "optional", &hash), file("mods/server.jar", "unsupported", &hash)];
    let extra = ["overrides/config/a.txt", "client-overrides/options.txt", "server-overrides/b.txt", "instance.cfg"];
    let created = install(index(files.clone()), &extra).await.unwrap();
    assert_eq!((created.id.as_str(), created.name.as_str(), created.optional), ("My- Pack", "My: Pack v1", 1));

    let root = data.path().join("instances/My- Pack");
    let exists = |p: &str| root.join(p).exists();
    assert!(exists("minecraft/mods/modmenu.jar") && exists("minecraft/resourcepacks/extra.zip.disabled"));
    assert!(exists("minecraft/config/a.txt") && exists("minecraft/options.txt") && exists("mrpack/modrinth.index.json"));
    assert!(!exists("minecraft/mods/server.jar") && !exists("server-overrides") && !exists("pack.mrpack"));
    assert_eq!(std::fs::read_to_string(root.join("mrpack/overrides.txt")).unwrap(), "config/a.txt\n");
    assert!(packwiz::read(&root.join("minecraft/mods/.index/modmenu.pw.toml")).unwrap().locked);
    let cfg = std::fs::read_to_string(root.join("instance.cfg")).unwrap();
    for line in ["ManagedPack=true", "ManagedPackID=PACK", "ManagedPackName=My Pack", "ManagedPackType=modrinth", "ManagedPackVersionID=VER", "ManagedPackVersionName=v1"] {
        assert!(cfg.lines().any(|l| l == line), "{line} in {cfg}");
    }
    let pack = std::fs::read_to_string(root.join("mmc-pack.json")).unwrap();
    assert!(pack.contains("net.fabricmc.fabric-loader") && pack.contains("0.16.10"));
    assert_eq!(install(index(files), &[]).await.unwrap().id, "My- Pack(1)");

    // Failures leave nothing behind.
    assert!(install(index(vec![file("../evil.jar", "required", &hash)]), &[]).await.is_err());
    assert!(install(index(vec![]), &["overrides/../../evil.txt"]).await.is_err());
    assert!(install(index(vec![file("mods/a.jar", "required", "00")]), &[]).await.is_err());
    assert_eq!(std::fs::read_dir(data.path().join(".staging")).unwrap().count(), 0);
    assert_eq!(std::fs::read_dir(data.path().join("instances")).unwrap().count(), 2);
}

#[tokio::test]
async fn packs_on_disk_need_approval_for_unknown_files() {
    use bora_modplatform::mrpack::{Import, Imported, import};
    let (api, log) = server().await;
    let data = tempfile::tempdir().unwrap();
    let archive = data.path().join("Cool Pack 1.2.mrpack");
    let file = |path: &str, url: String| serde_json::json!({ "path": path, "downloads": [url],
        "hashes": { "sha512": bora_net::checksum::digest_hex(Algorithm::Sha512, JAR) } });
    let index = |files: Vec<serde_json::Value>| serde_json::json!({ "formatVersion": 1, "game": "minecraft", "versionId": "1", "name": "Pack",
        "files": files, "dependencies": { "minecraft": "1.21.4", "fabric-loader": "0.16.10" } });
    mrpack(&archive, index(vec![file("mods/far.jar", format!("{}/jar", api.base))]), &["overrides/Mods/in.jar", "overrides/config/a.txt"]);
    let before = std::fs::read(&archive).unwrap();

    let mut request = Import { archive: archive.clone(), group: Some("Packs".into()), ..Import::default() };
    let all = vec!["Mods/in.jar".to_owned(), "mods/far.jar".to_owned()];
    assert_eq!(import(&api, data.path(), &request, false, &|_, _| {}).await.unwrap(), Imported::Untrusted(all.clone()));
    // Agreeing to one file is not agreeing to the others.
    request.approved = all[..1].to_vec();
    assert_eq!(import(&api, data.path(), &request, false, &|_, _| {}).await.unwrap(), Imported::Untrusted(all.clone()));
    assert!(log.lock().unwrap().is_empty() && !data.path().join("instances").exists(), "nothing is downloaded or created before");

    request.approved = all;
    let Imported::Created(created) = import(&api, data.path(), &request, false, &|_, _| {}).await.unwrap() else { panic!() };
    assert_eq!(created.id, "Cool Pack 1.2");
    let root = data.path().join("instances/Cool Pack 1.2");
    assert!(root.join("minecraft/mods/far.jar").exists() && root.join("minecraft/config/a.txt").exists());
    assert_eq!(bora_instance::managed::read(&root).unwrap(), None);
    assert!(std::fs::read_to_string(data.path().join("instgroups.json")).unwrap().contains("Packs"));
    assert_eq!(std::fs::read(&archive).unwrap(), before);

    // A look-alike host is not Modrinth; a pack with nothing to ask about needs no approval.
    mrpack(&archive, index(vec![file("mods/a.jar", "https://cdn.modrinth.com.evil.example/a.jar".into())]), &[]);
    request.approved.clear();
    assert!(matches!(import(&api, data.path(), &request, false, &|_, _| {}).await.unwrap(), Imported::Untrusted(_)));
    mrpack(&archive, index(vec![]), &["overrides/config/a.txt"]);
    request.name = "Mine".into();
    assert!(matches!(import(&api, data.path(), &request, false, &|_, _| {}).await.unwrap(), Imported::Created(c) if c.name == "Mine"));
    std::fs::write(&archive, "not a zip").unwrap();
    assert!(import(&api, data.path(), &request, false, &|_, _| {}).await.is_err());
    assert_eq!(std::fs::read_dir(data.path().join(".staging")).unwrap().count(), 0);
}

/// Every file under `dir` with its content.
fn snapshot(dir: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    let mut out = std::collections::BTreeMap::new();
    for entry in std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()) {
        if entry.is_dir() {
            out.extend(snapshot(&entry));
        } else {
            out.insert(entry.clone(), std::fs::read(&entry).unwrap());
        }
    }
    out
}

#[tokio::test]
async fn modpack_updates_keep_the_users_files() {
    let (api, log) = server().await;
    let data = tempfile::tempdir().unwrap();
    let file = |path: &str, url: &str, content: &[u8]| {
        serde_json::json!({ "path": path, "hashes": { "sha512": bora_net::checksum::digest_hex(Algorithm::Sha512, content) },
            "downloads": [format!("{}/{url}", api.base)] })
    };
    let index = |minecraft: &str, files: Vec<serde_json::Value>| {
        serde_json::json!({ "formatVersion": 1, "game": "minecraft", "versionId": "1", "name": "Pack", "files": files,
            "dependencies": { "minecraft": minecraft, "fabric-loader": "0.16.10" } })
    };
    let archive = data.path().join("pack.mrpack");
    let version = |name: &str| Version { id: format!("id-{name}"), name: name.into(), ..Version::default() };
    let project = Project { id: "PACK".into(), name: "Pack".into(), ..Project::default() };
    let v1 = vec![file("mods/same.jar", "jar/same", b"same"), file("mods/old.jar", "jar/old", b"old"), file("mods/off.jar", "jar/off", b"off")];
    mrpack(&archive, index("1.21.4", v1), &["overrides/config/pack.txt", "overrides/config/dropped.txt", "overrides/saves/World/level.dat"]);
    bora_modplatform::mrpack::create(&api, Staging::new(data.path()).unwrap(), &archive, &project, &version("v1"), true, &|_, _| {}).await.unwrap();

    // What the user did since.
    let root = data.path().join("instances/Pack");
    let game = root.join("minecraft");
    let write = |path: &str, text: &str| std::fs::write(game.join(path), text).unwrap();
    write("mods/mine.jar", "mine");
    write("config/pack.txt", "edited");
    write("config/mine.txt", "mine");
    write("saves/World/level.dat", "played");
    for name in ["same", "off"] {
        std::fs::rename(game.join(format!("mods/{name}.jar")), game.join(format!("mods/{name}.jar.disabled"))).unwrap();
    }
    let cfg = std::fs::read_to_string(root.join("instance.cfg")).unwrap();
    std::fs::write(root.join("instance.cfg"), cfg + "JavaPath=/my/java\n").unwrap();
    let pack = std::fs::read_to_string(root.join("mmc-pack.json")).unwrap();
    std::fs::write(root.join("mmc-pack.json"), pack.replacen('[', r#"[{"uid":"custom.mine","version":"1"},{"uid":"org.lwjgl3","version":"3","dependencyOnly":true},"#, 1)).unwrap();
    let before = snapshot(&root);

    let update = async |index: serde_json::Value, files: &[&str]| {
        mrpack(&archive, index, files);
        let staging = Staging::new(data.path()).unwrap();
        bora_modplatform::packupdate::apply(&api, &staging, &archive, &root, &game, &version("v2"), true, &|_, _| {}).await
    };
    let v2 = || vec![file("mods/same.jar", "jar/same", b"same"), file("mods/new.jar", "jar/new", b"new")];
    // A failure halfway (a file is where a folder must go) changes nothing.
    write("notes", "mine");
    assert!(update(index("1.21.5", v2()), &["overrides/notes/a.txt", "overrides/config/pack.txt"]).await.is_err());
    std::fs::remove_file(game.join("notes")).unwrap();
    assert_eq!(snapshot(&root), before);
    assert!(update(index("1.21.5", vec![file("mods/new.jar", "gone", b"new")]), &[]).await.is_err());
    assert_eq!(snapshot(&root), before);

    log.lock().unwrap().clear();
    update(index("1.21.5", v2()), &["overrides/config/pack.txt", "overrides/saves/World/level.dat", "overrides/saves/Other/level.dat"]).await.unwrap();
    assert!(!log.lock().unwrap().iter().any(|u| u == "/jar/same"), "unchanged files are not downloaded");
    let mods: Vec<String> = { let mut m: Vec<_> = std::fs::read_dir(game.join("mods")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).filter(|n| n != ".index").collect(); m.sort(); m };
    assert_eq!(mods, ["mine.jar", "new.jar", "same.jar.disabled"]);
    let read = |path: &str| std::fs::read_to_string(root.join(path)).unwrap();
    assert_eq!((read("minecraft/saves/World/level.dat"), read("minecraft/config/mine.txt")), ("played".into(), "mine".into()));
    assert_eq!(read("minecraft/config/pack.txt"), "overrides/config/pack.txt");
    assert_eq!(read("mrpack/previous/minecraft/config/pack.txt"), "edited");
    assert!(game.join("saves/Other/level.dat").exists() && !game.join("config/dropped.txt").exists());
    assert!(!root.join("mrpack/previous/minecraft/mods/old.jar").exists());
    let cfg = read("instance.cfg");
    for line in ["JavaPath=/my/java", "name=Pack v2", "ManagedPackVersionID=id-v2"] {
        assert!(cfg.lines().any(|l| l == line), "{line} in {cfg}");
    }
    let pack = read("mmc-pack.json");
    assert!(pack.contains("1.21.5") && pack.contains("custom.mine") && !pack.contains("org.lwjgl3"), "{pack}");
    assert_eq!(std::fs::read_dir(data.path().join(".staging")).unwrap().count(), 0);
}

/// `tests/Packwiz_test.cpp`
#[test]
fn packwiz_files_from_prisms_tests() {
    let dir = fixtures().join("prism-src/Packwiz");
    let m = packwiz::read(&dir.join("borderless-mining.pw.toml")).unwrap();
    assert_eq!((m.name.as_str(), m.file_name.as_str(), m.side.as_str()), ("Borderless Mining", "borderless-mining-1.1.1+1.18.jar", "client"));
    assert_eq!((m.provider, m.version_id.as_str(), m.project_id.as_str()), ("modrinth", "ug2qKTPR", "kYq5qkSL"));
    let m = packwiz::read(&dir.join("screenshot-to-clipboard-fabric.pw.toml")).unwrap();
    assert_eq!((m.name.as_str(), m.side.as_str()), ("Screenshot to Clipboard (Fabric)", "both"));
    assert_eq!((m.provider, m.version_id.as_str(), m.project_id.as_str()), ("curseforge", "3509043", "327154"));
}

/// The keys and values `V1::updateModIndex` writes.
#[tokio::test]
async fn written_metadata_has_prisms_layout() {
    let (api, _) = server().await;
    let dir = tempfile::tempdir().unwrap();
    let p = plan(&api, &target(dir.path())).await;
    packwiz::write(dir.path(), &p.items[0].project, &p.items[0].version, false).unwrap();
    let text = std::fs::read_to_string(dir.path().join("modmenu.pw.toml")).unwrap();
    let t: toml::Table = text.parse().unwrap();
    assert_eq!(t["side"].as_str(), Some("client"));
    assert_eq!(t["x-prismlauncher-release-type"].as_str(), Some("Release"));
    assert!(t["x-prismlauncher-loaders"].as_array().unwrap().contains(&"fabric".into()));
    assert_eq!(t["x-prismlauncher-dependencies"][0]["type"].as_str(), Some("REQUIRED"));
    assert_eq!(t["download"]["hash-format"].as_str(), Some("sha512"));
    assert_eq!(t["update"]["modrinth"]["mod-id"].as_str(), Some(MOD_MENU));
    assert!(text.contains("\n[download]\n"), "{text}");
}

/// `ModrinthPackExportTask`: a mod without metadata is found by its hash and
/// downloaded by the pack; files Modrinth does not know go into `overrides/`.
#[tokio::test]
async fn export_looks_up_unknown_files() {
    use bora_modplatform::packexport;
    let (api, log) = server().await;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("inst");
    let game = root.join("minecraft");
    std::fs::create_dir_all(game.join("mods")).unwrap();
    std::fs::write(game.join("mods/modmenu.jar"), JAR).unwrap();
    std::fs::write(game.join("mods/private.jar"), b"mine").unwrap();
    let pack = bora_instance::pack::PackProfileFile::parse(br#"{"components":[{"uid":"net.minecraft","version":"1.21.4"}],"formatVersion":1}"#).unwrap();
    let options = packexport::Options { name: "P".into(), version: "1".into(), summary: String::new(), optional_files: true };
    let filter = packexport::filter(&root, &game, &[game.join("mods")]);
    let output = dir.path().join("p.mrpack");
    packexport::export(&api, &options, &game, &pack, &filter, true, &output, &mut |_, _| {}).await.unwrap();

    let request = log.lock().unwrap().iter().find(|r| r.starts_with("/version_files")).cloned().unwrap();
    assert!(request.contains(&bora_net::checksum::digest_hex(Algorithm::Sha512, JAR)) && request.contains(r#""algorithm":"sha512""#));
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&output).unwrap()).unwrap();
    assert_eq!(zip.file_names().collect::<Vec<_>>(), ["modrinth.index.json", "overrides/mods/private.jar"]);
    let index: serde_json::Value = serde_json::from_reader(zip.by_name("modrinth.index.json").unwrap()).unwrap();
    assert_eq!(index["dependencies"], serde_json::json!({ "minecraft": "1.21.4" }));
    let file = &index["files"][0];
    assert_eq!(file["path"], "mods/modmenu.jar");
    assert_eq!(file["downloads"], serde_json::json!(["https://cdn.modrinth.com/data/mOgUt4GM/versions/7iGb2ltH/modmenu-13.0.3.jar"]));
    assert_eq!((file["fileSize"].as_i64(), file["hashes"]["sha1"].as_str()), (Some(1050777), Some("4cab0014a7223c6988fde70064579dc66ef8f000")));
}

#[tokio::test]
async fn texture_packs_search_resource_packs_of_old_versions() {
    // `TexturePackResourceModel`: Modrinth's resource packs, with one facet
    // group of all the versions (`getGameVersionsArray`), and the same versions
    // for the project's versions (`getVersionsURL`).
    let (api, log) = server().await;
    let old = ["1.5.2".to_owned(), "1.6 Pre-Release 1".to_owned(), "b1.7.3".to_owned()];
    api.search_any(Kind::TexturePack, "", &old, &["fabric"], 25).await.unwrap();
    let _ = api.versions_any(Kind::TexturePack, MOD_MENU, &old, &["fabric"]).await.unwrap();
    let decode = |s: &str| s.replace("%22", "\"").replace("%5B", "[").replace("%5D", "]").replace("%3A", ":").replace("%2C", ",");
    let log = log.lock().unwrap();
    let search = decode(&log[0]);
    assert!(search.starts_with("/search?offset=25&limit=25&query=&index=relevance&"), "{search}");
    assert!(search.ends_with(r#"facets=[["versions:1.5.2","versions:1.6-pre1","versions:b1.7.3"],["project_type:resourcepack"]]"#), "{search}");
    assert_eq!(decode(&log[1]), format!(r#"/project/{MOD_MENU}/version?include_changelog=false&game_versions=["1.5.2","1.6-pre1","b1.7.3"]"#));
}
