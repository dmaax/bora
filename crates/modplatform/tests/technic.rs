//! Technic platform and Solder against a local mock server; the expected
//! files are what `TechnicPackProcessor.cpp` writes.

use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};

use bora_instance::pack::PackProfileFile;
use bora_modplatform::technic::{Details, Request, Technic, install_zip};
use bora_net::{Algorithm, JobConfig, NetJob};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, data) in entries {
        zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// Serves `routes` (path with query → body; `{base}` is replaced); returns
/// the base URL and the requested paths.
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
            // Zips are sent as they are.
            let body = match routes.get(&target) {
                Some(raw) if raw.starts_with(b"PK") => Some(raw.clone()),
                _ => body,
            };
            let (status, body) = body.map_or(("404 Not Found", Vec::new()), |b| ("200 OK", b));
            let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = socket.write_all(&[head.as_bytes(), &body].concat()).await;
        }
    });
    (base, log)
}

fn client(base: &str, client_id: &str) -> Technic {
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let job = Arc::new(NetJob::new(http, JobConfig { retry_limit: 0, ..JobConfig::default() }, None));
    Technic { job, base: format!("{base}/"), client_id: client_id.into() }
}

fn components(instance: &Path) -> Vec<(String, String)> {
    let pack = PackProfileFile::parse(&std::fs::read(instance.join("mmc-pack.json")).unwrap()).unwrap();
    pack.components.into_iter().map(|c| (c.uid, c.version)).collect()
}

fn routes(list: &[(&str, &[u8])]) -> HashMap<String, Vec<u8>> {
    list.iter().map(|(k, v)| (k.to_string(), v.to_vec())).collect()
}

#[tokio::test]
async fn search_and_metadata() {
    let (base, log) = server(routes(&[
        ("/trending?build=multimc", br#"{"modpacks":[{"name":"Vanilla","slug":"vanilla"},{"name":"Tekkit","slug":"tekkit","iconUrl":"{base}/logo/t.png"}]}"#),
        ("/search?build=multimc&q=hexxit%20x&cid=me", br#"{"modpacks":[{"name":"Hexxit","slug":"hexxit","iconUrl":null}]}"#),
        ("/modpack/tekkit?build=multimc", br#"{"name":"tekkit","displayName":"Tekkit","url":null,"solder":"{base}/solder/","minecraft":"1.12.2","version":"1.2.10","user":"Technic"}"#),
        ("/solder/modpack/tekkit", br#"{"recommended":"1.2.9","latest":"1.2.10","builds":["1.2.9","1.2.10"]}"#),
        ("/logo/t.png", b"png"),
    ]))
    .await;
    let technic = client(&base, "");
    let found = technic.search("").await.unwrap();
    assert_eq!(found.iter().map(|p| p.slug.as_str()).collect::<Vec<_>>(), ["tekkit"]);
    assert_eq!(found[0].logo_name, "tekkit.png");
    let with_id = client(&base, "me");
    assert_eq!(with_id.search("hexxit x").await.unwrap()[0].name, "Hexxit");

    let details = technic.details("tekkit").await.unwrap();
    assert!(details.solder);
    assert_eq!(details.url, format!("{base}/solder"));
    let versions = technic.versions("tekkit", &details).await;
    assert_eq!((versions.list, versions.selected.as_str()), (vec!["1.2.10".to_owned(), "1.2.9".to_owned()], "1.2.9"));

    let cache = tempfile::tempdir().unwrap();
    let logo = technic.logo(&found[0], cache.path()).await.unwrap();
    assert_eq!(std::fs::read(&logo).unwrap(), b"png");
    // Cached: not asked for again.
    technic.logo(&found[0], cache.path()).await.unwrap();
    assert_eq!(log.lock().unwrap().iter().filter(|p| p.starts_with("/logo")).count(), 1);
    // Failures are errors, not empty lists.
    assert!(technic.search("nothing").await.is_err());
}

#[tokio::test]
async fn single_zip_pack() {
    let jar = zip(&[("version.json", br#"{"inheritsFrom":"1.7.10","libraries":[{"name":"net.minecraftforge:forge:1.7.10-10.13.4.1614-1.7.10"}]}"#)]);
    let pack = zip(&[("bin/modpack.jar", &jar), ("config/a.cfg", b"a"), ("mods/m.jar", b"m")]);
    let (base, _) = server(routes(&[("/packs/p.zip", &pack)])).await;
    let technic = client(&base, "");
    let data = tempfile::tempdir().unwrap();
    let request = Request { name: "Blightfall".into(), icon: "technic_blightfall".into(), group: Some("Technic".into()) };
    let created = install_zip(&technic.job, data.path(), &format!("{base}/packs/p.zip"), "1.7.10", &request, &|_, _| {}).await.unwrap();
    assert_eq!((created.id.as_str(), created.name.as_str()), ("Blightfall", "Blightfall"));
    let root = data.path().join("instances/Blightfall");
    assert_eq!(std::fs::read(root.join("minecraft/config/a.cfg")).unwrap(), b"a");
    assert_eq!(std::fs::read(root.join("minecraft/bin/modpack.jar")).unwrap(), jar);
    assert_eq!(components(&root), [("net.minecraft".into(), "1.7.10".into()), ("net.minecraftforge".into(), "10.13.4.1614".into())]);
    let cfg = std::fs::read_to_string(root.join("instance.cfg")).unwrap();
    assert!(cfg.contains("iconKey=technic_blightfall\n") && cfg.contains("name=Blightfall\n"), "{cfg}");
    let (groups, _) = bora_instance::groups::GroupList::load(data.path(), &data.path().join("instances")).unwrap();
    assert!(groups.groups["Technic"].instances.contains("Blightfall"));
    // Nothing is left behind.
    assert_eq!(std::fs::read_dir(data.path().join(".staging")).unwrap().count(), 0);
    // A missing zip fails and creates nothing.
    assert!(install_zip(&technic.job, data.path(), &format!("{base}/packs/missing.zip"), "1.7.10", &request, &|_, _| {}).await.is_err());
    assert_eq!(std::fs::read_dir(data.path().join("instances")).unwrap().count(), 1);
}

#[tokio::test]
async fn solder_pack() {
    // Old packs: Forge in the jar, the Minecraft version from the build.
    let forge = b"forge.major.number=7\nforge.minor.number=8\nforge.revision.number=1\nforge.build.number=738\n";
    let base_zip = zip(&[("bin/modpack.jar", &zip(&[("forgeversion.properties", forge)])), ("config/x.cfg", b"first")]);
    let mod_zip = zip(&[("mods/m.zip", b"m"), ("config/x.cfg", b"second")]);
    let md5 = |b: &[u8]| bora_net::checksum::digest_hex(Algorithm::Md5, b);
    let build = format!(
        r#"{{"minecraft":"1.4.7","mods":[{{"name":"base","version":"1","md5":"{}","url":"{{base}}/mods/base.zip"}},{{"name":"m","md5":"","url":"{{base}}/mods/m.zip"}}]}}"#,
        md5(&base_zip)
    );
    let bad = r#"{"minecraft":"1.4.7","mods":[{"name":"m","md5":"0123456789abcdef0123456789abcdef","url":"{base}/mods/m.zip"}]}"#;
    let (base, log) = server(routes(&[
        ("/solder/modpack/tekkit/3.1.2", build.as_bytes()),
        ("/solder/modpack/tekkit/bad", bad.as_bytes()),
        ("/mods/base.zip", &base_zip),
        ("/mods/m.zip", &mod_zip),
    ]))
    .await;
    let technic = client(&base, "");
    let data = tempfile::tempdir().unwrap();
    let request = Request { name: "Tekkit".into(), icon: "default".into(), group: None };
    let details = Details { url: format!("{base}/solder"), solder: true, minecraft: "1.2.5".into(), ..Default::default() };
    let created = technic.install(data.path(), "tekkit", &details, "3.1.2", &request, &|_, _| {}).await.unwrap();
    let root = data.path().join("instances").join(&created.id);
    // Later mods overwrite earlier files.
    assert_eq!(std::fs::read(root.join("minecraft/config/x.cfg")).unwrap(), b"second");
    let found = components(&root);
    assert_eq!(found.len(), 3);
    assert_eq!(found[0], ("net.minecraft".into(), "1.4.7".into()));
    assert!(found[1].0.starts_with("custom.jarmod."));
    assert_eq!(found[2], ("net.minecraftforge".into(), "7.8.1.738".into()));
    assert!(!std::fs::read_to_string(root.join("instance.cfg")).unwrap().contains("iconKey"));
    assert!(log.lock().unwrap().contains(&"/solder/modpack/tekkit/3.1.2".to_owned()));

    // A wrong md5 fails the install.
    let err = technic.install_solder(data.path(), "tekkit", &details, "bad", &request, &|_, _| {}).await.unwrap_err();
    assert!(err.to_string().contains("checksum"), "{err}");
    assert_eq!(std::fs::read_dir(data.path().join("instances")).unwrap().count(), 1);
    assert_eq!(std::fs::read_dir(data.path().join(".staging")).unwrap().count(), 0);
}
