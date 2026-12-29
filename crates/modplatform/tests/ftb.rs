//! FTB modpacks against a local mock server, and FTB App instances from
//! fixture folders; the expected files are what `FTBPackInstallTask.cpp` and
//! `import_ftb/PackInstallTask.cpp` write.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use rl_instance::pack::PackProfileFile;
use rl_modplatform::ftb::{Ftb, Request, app};
use rl_net::{Algorithm, JobConfig, NetJob};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// Serves `routes` (path → body; `{base}` is replaced); returns the base URL
/// and the requested paths.
async fn server(routes: HashMap<String, Vec<u8>>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let log = Arc::new(Mutex::new(Vec::new()));
    let (seen, own) = (log.clone(), base.clone());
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
            seen.lock().unwrap().push(target.clone());
            let body = routes.get(&target).map(|b| String::from_utf8_lossy(b).replace("{base}", &own).into_bytes());
            let (status, body) = body.map_or(("404 Not Found", Vec::new()), |b| ("200 OK", b));
            let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = socket.write_all(&[head.as_bytes(), &body].concat()).await;
        }
    });
    (base, log)
}

fn client(base: &str) -> Ftb {
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let job = Arc::new(NetJob::new(http, JobConfig { retry_limit: 0, ..JobConfig::default() }, None));
    Ftb { job, base: format!("{base}/api") }
}

fn components(instance: &Path) -> Vec<(String, String, bool)> {
    let pack = PackProfileFile::parse(&std::fs::read(instance.join("mmc-pack.json")).unwrap()).unwrap();
    pack.components.into_iter().map(|c| (c.uid, c.version, c.important)).collect()
}

fn sha1(data: &[u8]) -> String {
    rl_net::checksum::digest_hex(Algorithm::Sha1, data)
}

const PACK: &str = r#"{"id":79,"name":"Skies","synopsis":"Sky","description":"d","type":"modpack","featured":false,"installs":5,"plays":9,"updated":1,
    "art":[{"id":1,"url":"{base}/art/square.png","type":"square","width":1,"height":1,"compressed":false,"sha1":"","updated":1},{"id":2,"url":"{base}/art/splash.png","type":"splash","width":1,"height":1,"compressed":false,"sha1":"","updated":1}],
    "authors":[],"tags":[],
    "versions":[{"id":100,"name":"1.0.0","type":"release","updated":1,"specs":{"id":1,"minimum":1,"recommended":1}}]}"#;

fn version(sha_a: &str, path_b: &str, cf: bool) -> String {
    let cf = if cf {
        r#",{"id":4,"type":"mod","path":"mods","name":"cf.jar","version":"1","sha1":"CFSHA","clientonly":false,"serveronly":false,"optional":false,"updated":1,"curseforge":{"project":1,"file":2}}"#
    } else {
        ""
    };
    format!(
        r#"{{"id":100,"parent":79,"name":"1.0.0","type":"release","installs":1,"plays":1,"updated":1,"specs":{{"id":1,"minimum":1,"recommended":1}},
        "targets":[{{"id":1,"type":"game","name":"minecraft","version":"1.20.1","updated":1}},{{"id":2,"type":"modloader","name":"forge","version":"47.2.0","updated":1}}],
        "files":[{{"id":1,"type":"mod","path":"./mods/","name":"a.jar","version":"1","url":"{{base}}/files/a.jar","sha1":"{sha_a}","clientonly":false,"serveronly":false,"optional":false,"updated":1}},
                 {{"id":2,"type":"config","path":"{path_b}","name":"b.cfg","version":"1","url":"{{base}}/files/b.cfg","sha1":"","clientonly":true,"serveronly":false,"optional":false,"updated":1}},
                 {{"id":3,"type":"mod","path":"mods","name":"server.jar","version":"1","url":"{{base}}/files/server.jar","sha1":"","clientonly":false,"serveronly":true,"optional":false,"updated":1}}{cf}]}}"#
    )
}

#[tokio::test]
async fn lists_and_installs_a_pack() {
    let cf_data = b"from curseforge";
    let routes: HashMap<String, Vec<u8>> = [
        ("/api/modpack/all", br#"{"packs":[79,80,81],"total":3}"#.to_vec()),
        ("/api/modpack/79", PACK.as_bytes().to_vec()),
        // No versions: left out.
        ("/api/modpack/80", PACK.replace(r#""versions":[{"id":100,"name":"1.0.0","type":"release","updated":1,"specs":{"id":1,"minimum":1,"recommended":1}}]"#, r#""versions":[]"#).replace("\"id\":79", "\"id\":80").into_bytes()),
        ("/api/modpack/79/100", version(&sha1(b"A"), "config/sub", true).into_bytes()),
        ("/files/a.jar", b"A".to_vec()),
        ("/files/b.cfg", b"B".to_vec()),
        ("/art/square.png", b"square".to_vec()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect();
    let (base, log) = server(routes).await;
    let ftb = client(&base);
    assert_eq!(ftb.list().await.unwrap(), [79, 80, 81]);
    let pack = ftb.pack(79).await.unwrap().unwrap();
    assert!(ftb.pack(80).await.unwrap().is_none());
    // A pack that fails to load is an error (Prism skips it).
    assert!(ftb.pack(81).await.is_err());

    let cache = tempfile::tempdir().unwrap();
    let logo = ftb.logo(&pack, cache.path()).await.unwrap();
    assert_eq!((logo.file_name().unwrap().to_str().unwrap(), std::fs::read(&logo).unwrap()), ("skies.png", b"square".to_vec()));

    assert!(ftb.prepare(&pack, "9.9").await.unwrap_err().to_string().contains("Failed to find pack version 9.9"));
    let mut plan = ftb.prepare(&pack, "1.0.0").await.unwrap();
    assert_eq!(plan.blocked.len(), 1);
    // The user downloaded the CurseForge file; it is found by its hash.
    let downloads = tempfile::tempdir().unwrap();
    std::fs::write(downloads.path().join("cf.jar"), cf_data).unwrap();
    plan.blocked[0].sha1 = sha1(cf_data);
    rl_modplatform::ftb::find_blocked(&mut plan.blocked, &[(downloads.path().to_owned(), false)]);
    assert!(plan.blocked[0].local.is_some());

    let data = tempfile::tempdir().unwrap();
    let request = Request { name: "Skies".into(), icon: "ftb_skies".into(), group: Some("FTB".into()) };
    let created = ftb.install(data.path(), &plan, &request, &|_, _| {}).await.unwrap();
    let root = data.path().join("instances").join(&created.id);
    // Files go to `.minecraft`, the server-only one is left out.
    assert_eq!(std::fs::read(root.join(".minecraft/mods/a.jar")).unwrap(), b"A");
    assert_eq!(std::fs::read(root.join(".minecraft/config/sub/b.cfg")).unwrap(), b"B");
    assert_eq!(std::fs::read(root.join(".minecraft/mods/cf.jar")).unwrap(), cf_data);
    assert!(!root.join(".minecraft/mods/server.jar").exists() && !root.join("minecraft").exists());
    assert_eq!(components(&root), [("net.minecraft".into(), "1.20.1".into(), true), ("net.minecraftforge".into(), "47.2.0".into(), false)]);
    let cfg = std::fs::read_to_string(root.join("instance.cfg")).unwrap();
    for line in ["ManagedPack=true\n", "ManagedPackType=ftb\n", "ManagedPackID=79\n", "ManagedPackName=Skies\n", "ManagedPackVersionID=100\n", "ManagedPackVersionName=1.0.0\n", "iconKey=ftb_skies\n", "name=Skies\n"] {
        assert!(cfg.contains(line), "{line} in {cfg}");
    }
    let (groups, _) = rl_instance::groups::GroupList::load(data.path(), &data.path().join("instances")).unwrap();
    assert!(groups.groups["FTB"].instances.contains(&created.id));
    assert!(!log.lock().unwrap().iter().any(|p| p.contains("server.jar")));
    assert_eq!(std::fs::read_dir(data.path().join(".staging")).unwrap().count(), 0);
}

#[tokio::test]
async fn bad_files_fail_the_install() {
    let routes: HashMap<String, Vec<u8>> = [
        ("/api/modpack/79/100", version("0000000000000000000000000000000000000000", "config", false).into_bytes()),
        ("/files/a.jar", b"A".to_vec()),
        ("/files/b.cfg", b"B".to_vec()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect();
    let (base, _) = server(routes).await;
    let ftb = client(&base);
    let pack = rl_modplatform::ftb::parse_modpack(PACK.as_bytes()).unwrap();
    let data = tempfile::tempdir().unwrap();
    let request = Request { name: "Skies".into(), icon: String::new(), group: None };
    let plan = ftb.prepare(&pack, "1.0.0").await.unwrap();
    assert!(plan.blocked.is_empty());
    let err = ftb.install(data.path(), &plan, &request, &|_, _| {}).await.unwrap_err();
    assert!(err.to_string().contains("a.jar"), "{err}");
    // A path leaving the game folder is refused before anything is downloaded.
    let mut evil = plan.clone();
    evil.version.files[1].path = "../../".into();
    let err = ftb.install(data.path(), &evil, &request, &|_, _| {}).await.unwrap_err();
    assert!(err.to_string().contains("Blocked path traversal"), "{err}");
    assert!(!data.path().join("instances").exists() || std::fs::read_dir(data.path().join("instances")).unwrap().count() == 0);
    assert_eq!(std::fs::read_dir(data.path().join(".staging")).unwrap().count(), 0);
}

#[test]
fn imports_an_ftb_app_instance() {
    let apps = tempfile::tempdir().unwrap();
    let folder = apps.path().join("4a8b-uuid");
    std::fs::create_dir_all(folder.join("mods")).unwrap();
    std::fs::create_dir_all(folder.join(".ftbapp")).unwrap();
    std::fs::write(
        folder.join("instance.json"),
        r#"{"uuid":"4a8b","id":95,"versionId":6000,"name":"FTB Evolution","version":"1.2.0","mcVersion":"1.20.1","jvmArgs":"-Xss4M","totalPlayTime":3725999,"modLoader":"forge-47.2.0"}"#,
    )
    .unwrap();
    std::fs::write(folder.join("mods/m.jar"), b"m").unwrap();
    std::fs::write(folder.join(".ftbapp/version.json"), b"{}").unwrap();
    let found = app::scan(&[apps.path().to_str().unwrap()]);
    assert_eq!(found.len(), 1);
    let data = tempfile::tempdir().unwrap();
    let request = app::Request { name: "FTB Evolution".into(), icon: "default".into(), group: None };
    let created = app::import(data.path(), &found[0], &request, &mut |_| {}).unwrap();
    let root = data.path().join("instances").join(&created.id);
    assert_eq!(std::fs::read(root.join("minecraft/mods/m.jar")).unwrap(), b"m");
    assert!(root.join("minecraft/instance.json").is_file() && root.join("minecraft/.ftbapp/version.json").is_file());
    assert_eq!(components(&root), [("net.minecraft".into(), "1.20.1".into(), true), ("net.minecraftforge".into(), "47.2.0".into(), true)]);
    let cfg = std::fs::read_to_string(root.join("instance.cfg")).unwrap();
    for line in ["InstanceType=OneSix\n", "totalTimePlayed=3725\n", "OverrideJavaArgs=true\n", "JvmArgs=-Xss4M\n", "iconKey=ftb_logo\n", "name=FTB Evolution\n"] {
        assert!(cfg.contains(line), "{line} in {cfg}");
    }
    assert!(!cfg.contains("ManagedPack"), "{cfg}");
    // The FTB App's folder is not changed.
    assert!(folder.join("mods/m.jar").is_file());
}

#[cfg(unix)]
#[test]
fn ftb_app_links_outside_are_refused() {
    let apps = tempfile::tempdir().unwrap();
    let secret = tempfile::tempdir().unwrap();
    std::fs::write(secret.path().join("key"), b"x").unwrap();
    let folder = apps.path().join("p");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("instance.json"), r#"{"uuid":"u","id":1,"versionId":1,"name":"P","version":"1","mcVersion":"1.21.1","totalPlayTime":0,"modLoader":""}"#).unwrap();
    std::os::unix::fs::symlink(secret.path(), folder.join("leak")).unwrap();
    let pack = app::parse_directory(&folder).unwrap();
    assert_eq!(pack.loader, None);
    let data = tempfile::tempdir().unwrap();
    let request = app::Request { name: "P".into(), icon: "ftb_P_1".into(), group: None };
    assert!(app::import(data.path(), &pack, &request, &mut |_| {}).is_err());
    assert_eq!(std::fs::read_dir(data.path().join(".staging")).unwrap().count(), 0);
}
