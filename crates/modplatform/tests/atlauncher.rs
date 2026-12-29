//! ATLauncher's CDN and API against a local mock server.

use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};

use bora_instance::pack::PackProfileFile;
use bora_meta::index::VersionList;
use bora_meta::version_file::VersionFile;
use bora_modplatform::atlauncher::install::{Choices, InstallMode, Meta, Request, blocked_answer, blocked_list};
use bora_modplatform::blocked::{HashType, Session, Settings};
use bora_modplatform::atlauncher::{Atl, PackVersion, Sorting, filter, parse_version};
use bora_net::{Algorithm, JobConfig, NetJob};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// Serves `routes` (path → body); returns the base URL and the requested paths.
async fn server(routes: HashMap<String, Vec<u8>>) -> (String, Arc<Mutex<Vec<String>>>) {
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
            let mut header = String::new();
            while socket.read_line(&mut header).await.unwrap() > 2 {
                header.clear();
            }
            seen.lock().unwrap().push(target.clone());
            let (status, body) = routes.get(&target).map_or(("404 Not Found", Vec::new()), |b| ("200 OK", b.clone()));
            let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = socket.write_all(&[head.as_bytes(), &body].concat()).await;
        }
    });
    (base, log)
}

fn routes(list: &[(&str, &[u8])]) -> HashMap<String, Vec<u8>> {
    list.iter().map(|(k, v)| (k.to_string(), v.to_vec())).collect()
}

fn client(base: &str) -> Atl {
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let job = Arc::new(NetJob::new(http, JobConfig { retry_limit: 0, ..JobConfig::default() }, None));
    Atl { job, download: format!("{base}/cdn/"), api: format!("{base}/api/") }
}

#[tokio::test]
async fn index_manifest_share_code_and_logo() {
    let index = br#"[
        {"id":7,"position":2,"name":"Sky Factory 4","type":"public","versions":[{"version":"4.2.4","minecraft":"1.12.2"}]},
        {"id":8,"position":1,"name":"Vanilla Minecraft","type":"public","system":true,"versions":[{"version":"1","minecraft":"1.21"}]},
        {"id":9,"position":3,"name":"FTB Presents Direwolf20","type":"public","versions":[{"version":"1.0","minecraft":"1.7.10"}]}
    ]"#;
    let (base, log) = server(routes(&[
        ("/cdn/launcher/json/packsnew.json", index),
        ("/cdn/packs/SkyFactory4/versions/4.2.4/Configs.json", br#"{"version":"4.2.4","minecraft":"1.12.2","messages":{"install":"Welcome"}}"#),
        ("/api/share-codes/AbC", br#"{"error":false,"code":200,"message":null,"data":{"pack":"SkyFactory4","version":"4.2.4","mods":{"optional":[{"name":"JEI","selected":true}]}}}"#),
        ("/api/share-codes/gone", br#"{"error":true,"code":404,"message":"Share code not found"}"#),
        ("/cdn/launcher/images/skyfactory4.png", b"png"),
    ]))
    .await;
    let atl = client(&base);
    let packs = atl.packs().await.unwrap();
    assert_eq!(packs.len(), 2);
    assert_eq!(filter(&packs, "", Sorting::ByPopularity).iter().map(|p| p.id).collect::<Vec<_>>(), [7, 9]);
    assert_eq!(filter(&packs, "#9", Sorting::ByPopularity)[0].name, "FTB Presents Direwolf20");

    // The manifest's URL uses the name without spaces, not lowercased.
    let manifest = atl.manifest("Sky Factory 4", "4.2.4").await.unwrap();
    assert_eq!(manifest.messages.install, "Welcome");
    assert!(atl.manifest("Sky Factory 4", "9").await.is_err());

    let code = atl.share_code(" AbC ").await.unwrap();
    assert_eq!(code.mods[0].name, "JEI");
    assert!(atl.share_code("gone").await.unwrap_err().to_string().contains("Share code not found"));
    assert!(atl.share_code("  ").await.unwrap_err().to_string().contains("No share code specified!"));

    let cache = tempfile::tempdir().unwrap();
    let logo = atl.logo(&packs[0], cache.path()).await.unwrap();
    assert_eq!(std::fs::read(&logo).unwrap(), b"png");
    atl.logo(&packs[0], cache.path()).await.unwrap();
    assert!(atl.logo(&packs[1], cache.path()).await.is_none());
    assert_eq!(log.lock().unwrap().iter().filter(|p| p.starts_with("/cdn/launcher/images/skyfactory4")).count(), 1);
}

fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, data) in entries {
        zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn md5(b: &[u8]) -> String {
    bora_net::checksum::digest_hex(Algorithm::Md5, b)
}

/// The metadata index: lists and version files by uid (and version).
#[derive(Default)]
struct FakeMeta {
    lists: HashMap<String, String>,
    versions: HashMap<(String, String), String>,
    asked: Mutex<Vec<String>>,
}

impl FakeMeta {
    fn list(mut self, uid: &str, versions: &str) -> Self {
        self.lists.insert(uid.into(), format!(r#"{{"formatVersion":1,"uid":"{uid}","versions":[{versions}]}}"#));
        self
    }
    fn version(mut self, uid: &str, version: &str, body: &str) -> Self {
        self.versions.insert((uid.into(), version.into()), format!(r#"{{"formatVersion":1,"uid":"{uid}","version":"{version}"{body}}}"#));
        self
    }
}

impl Meta for FakeMeta {
    async fn list(&self, uid: &str) -> Option<VersionList> {
        self.asked.lock().unwrap().push(uid.to_owned());
        self.lists.get(uid).map(|l| VersionList::parse(l.as_bytes()).unwrap())
    }
    async fn version(&self, uid: &str, version: &str) -> Option<VersionFile> {
        self.versions.get(&(uid.to_owned(), version.to_owned())).map(|v| VersionFile::parse(v.as_bytes(), "x", false).unwrap())
    }
}

fn entry(version: &str, minecraft: Option<&str>, recommended: bool, time: &str) -> String {
    let requires = minecraft.map(|m| format!(r#","requires":[{{"uid":"net.minecraft","equals":"{m}"}}]"#)).unwrap_or_default();
    format!(r#"{{"version":"{version}","releaseTime":"{time}","recommended":{recommended}{requires}}}"#)
}

fn components(instance: &Path) -> Vec<(String, String, bool, String)> {
    let pack = PackProfileFile::parse(&std::fs::read(instance.join("mmc-pack.json")).unwrap()).unwrap();
    pack.components.into_iter().map(|c| (c.uid, c.version, c.important, c.cached_name)).collect()
}

fn request(name: &str) -> Request {
    Request { name: name.into(), icon: "atl_skyfactory4".into(), group: Some("ATLauncher".into()) }
}

fn choices(optional: &[&str]) -> Choices {
    Choices { optional: Some(optional.iter().map(|s| s.to_string()).collect()), ..Default::default() }
}

#[tokio::test]
async fn full_pack() {
    let configs = zip(&[("config/a.cfg", b"a"), ("mods/dup.jar", b"from configs")]);
    let extract = zip(&[("inner/x.jar", b"x"), ("other/y.jar", b"y")]);
    let decomp = zip(&[("sub/core.jar", b"core"), ("rest", b"r")]);
    let resources = zip(&[("pack.mcmeta", b"{}")]);
    let manifest = format!(
        r#"{{
        "version":"4.2.4","minecraft":"1.12.2",
        "mainClass":{{"mainClass":"net.minecraft.launchwrapper.Launch","depends":"Minecraft Forge"}},
        "extraArguments":{{"arguments":"--tweakClass=com.mumfrey.liteloader.launch.LiteLoaderTweaker --tweakClass optifine.OptiFineTweaker","depends":""}},
        "loader":{{"type":"forge","metadata":{{"version":"14.23.5.2838","recommended":true}}}},
        "configs":{{"filesize":1,"sha1":"{sha1}"}},
        "libraries":[
            {{"url":"libraries/asm-all-5.0.3.jar","file":"asm-all-5.0.3.jar","md5":"1","download":"server","server":"org/ow2/asm/asm-all/5.0.3/asm-all-5.0.3.jar"}},
            {{"url":"libraries/guava-17.0.jar","file":"guava-17.0.jar","md5":"2","download":"server"}},
            {{"url":"libraries/liteloader.jar","file":"liteloader-1.10.2.jar","md5":"8a7c21f32d77ee08b393dd3921ced8eb","download":"server"}},
            {{"url":"https://direct.example/other-1.jar","file":"other-1.jar","md5":"abc","download":"direct"}}
        ],
        "mods":[
            {{"name":"Minecraft Forge","version":"14.23.5.2847","url":"forge.jar","file":"forge.jar","download":"server","type":"jar","client":true}},
            {{"name":"Dup","version":"1","url":"dup.jar","file":"dup.jar","md5":"{dup}","download":"server","type":"mods","client":true}},
            {{"name":"Jar mod","version":"1","url":"{{base}}/files/jarmod.zip","file":"jarmod.zip","download":"direct","type":"jar","client":true}},
            {{"name":"Ex","version":"1","url":"ex.zip","file":"ex.zip","download":"server","type":"extract","extractTo":"mods","extractFolder":"%s%inner%s%","client":true}},
            {{"name":"De","version":"1","url":"de.zip","file":"de.zip","download":"server","type":"decomp","decompType":"coremods","decompFile":"sub/core.jar","client":true}},
            {{"name":"Res","version":"1","url":"res.zip","file":"res.zip","download":"server","type":"resourcepackextract","client":true}},
            {{"name":"Tex","version":"1","url":"tex.zip","file":"tex.zip","download":"server","type":"texturepack","client":true}},
            {{"name":"Dependency","version":"1","url":"dep.jar","file":"dep.jar","download":"server","type":"dependency","client":true}},
            {{"name":"Opt A","version":"1","url":"a.jar","file":"a.jar","download":"server","type":"mods","client":true,"optional":true}},
            {{"name":"Opt B","version":"1","url":"b.jar","file":"b.jar","download":"server","type":"mods","client":true,"optional":true}},
            {{"name":"Server only","version":"1","url":"s.jar","file":"s.jar","download":"server","type":"mods"}},
            {{"name":"Plugin","version":"1","url":"mcpc.jar","file":"mcpc.jar","download":"server","type":"mcpc","client":true}}
        ]
    }}"#,
        sha1 = bora_net::checksum::digest_hex(Algorithm::Sha1, &configs),
        dup = md5(b"dup")
    );
    let (base, log) = server(routes(&[
        ("/cdn/packs/SkyFactory4/versions/4.2.4/Configs.zip", &configs),
        ("/cdn/forge.jar", b"forge"),
        ("/cdn/dup.jar", b"dup"),
        ("/files/jarmod.zip", b"jarmod"),
        ("/cdn/ex.zip", &extract),
        ("/cdn/de.zip", &decomp),
        ("/cdn/res.zip", &resources),
        ("/cdn/tex.zip", b"tex"),
        ("/cdn/dep.jar", b"dep"),
        ("/cdn/a.jar", b"a"),
    ]))
    .await;
    let manifest: PackVersion = parse_version(manifest.replace("{base}", &base).as_bytes()).unwrap();
    let meta = FakeMeta::default()
        .list(
            "net.minecraftforge",
            &[
                entry("14.23.5.2860", Some("1.12.2"), false, "2021-01-03T00:00:00+00:00"),
                entry("14.23.5.2859", Some("1.12.2"), true, "2021-01-02T00:00:00+00:00"),
                entry("36.2.0", Some("1.16.5"), true, "2021-01-04T00:00:00+00:00"),
            ]
            .join(","),
        )
        .version("net.minecraft", "1.12.2", r#","libraries":[{"name":"org.ow2.asm:asm-all:5.2"},{"name":"com.google.guava:guava:15.0"}]"#)
        .version("net.minecraftforge", "14.23.5.2847", r#","mainClass":"net.minecraft.launchwrapper.Launch""#)
        .version("com.mumfrey.liteloader", "1.10.2", r#","+tweakers":["com.mumfrey.liteloader.launch.LiteLoaderTweaker"]"#);
    let atl = client(&base);
    let data = tempfile::tempdir().unwrap();
    let created = atl
        .install(data.path(), "Sky Factory 4", "4.2.4", &manifest, &choices(&["Opt A"]), &meta, &request("Sky Factory 4"), InstallMode::Install, &|_, _| {})
        .await
        .unwrap();
    assert_eq!((created.id.as_str(), created.name.as_str()), ("Sky Factory 4", "Sky Factory 4"));
    let root = data.path().join("instances/Sky Factory 4");
    let game = root.join("minecraft");
    let read = |p: &str| std::fs::read(game.join(p)).unwrap();

    // Files: the configs, then the mods by type; a mod replaces a config file.
    assert_eq!(read("config/a.cfg"), b"a");
    assert_eq!(read("mods/dup.jar"), b"dup");
    assert_eq!(read("jarmods/jarmod.zip"), b"jarmod");
    assert_eq!(read("mods/x.jar"), b"x");
    assert!(!game.join("mods/y.jar").exists() && !game.join("mods/other").exists());
    assert_eq!(read("coremods/sub/core.jar"), b"core");
    assert!(!game.join("coremods/rest").exists());
    assert_eq!(read("resourcepacks/extracted/pack.mcmeta"), b"{}");
    assert_eq!(read("texturepacks/tex.zip"), b"tex");
    assert_eq!(read("mods/1.12.2/dep.jar"), b"dep");
    assert_eq!(read("mods/a.jar"), b"a");
    // Forge is a component: its jar is downloaded, not placed.
    assert!(!game.join("jarmods/forge.jar").exists());
    let requested = log.lock().unwrap().clone();
    assert!(requested.contains(&"/cdn/forge.jar".to_owned()));
    for skipped in ["/cdn/b.jar", "/cdn/s.jar", "/cdn/mcpc.jar"] {
        assert!(!requested.contains(&skipped.to_owned()), "{skipped}");
    }

    // Components: libraries first, the loader as recommended for 1.12.2 and
    // then overridden by the Forge mod, LiteLoader from its md5, the jar mod,
    // the pack's own patch.
    let found = components(&root);
    assert_eq!(found.len(), 6, "{found:?}");
    let libraries = found[0].0.strip_prefix("org.multimc.atlauncher.").unwrap();
    assert_eq!(found[0].3, "Sky Factory 4 4.2.4 (libraries)");
    assert_eq!(found[1], ("net.minecraft".into(), "1.12.2".into(), true, String::new()));
    assert_eq!(found[2], ("net.minecraftforge".into(), "14.23.5.2847".into(), false, String::new()));
    assert_eq!(found[3], ("com.mumfrey.liteloader".into(), "1.10.2".into(), false, String::new()));
    assert!(found[4].0.starts_with("custom.jarmod.") && found[4].3 == "jarmod (jar mod)");
    let pack_patch = found[5].0.clone();
    assert_eq!(found[5].3, "Sky Factory 4 4.2.4");

    // guava 17.0 >= Minecraft's 15.0 is left out; asm 5.0.3 < 5.2 is kept.
    let patch = std::fs::read_to_string(root.join(format!("patches/org.multimc.atlauncher.{libraries}.json"))).unwrap();
    let expected = format!(
        "{{\n    \"formatVersion\": 1,\n    \"libraries\": [\n        {{\n            \"MMC-absoluteUrl\": \"{base}/cdn/libraries/asm-all-5.0.3.jar\",\n            \"name\": \"org.ow2.asm:asm-all:5.0.3\"\n        }},\n        {{\n            \"MMC-absoluteUrl\": \"https://direct.example/other-1.jar\",\n            \"name\": \"org.multimc.atlauncher:abc:1\"\n        }}\n    ],\n    \"name\": \"Sky Factory 4 4.2.4 (libraries)\"\n}}\n"
    );
    assert_eq!(patch, expected);
    // Forge has the main class, LiteLoader the first tweaker.
    let patch = std::fs::read_to_string(root.join(format!("patches/{pack_patch}.json"))).unwrap();
    assert_eq!(patch, "{\n    \"+tweakers\": [\n        \"optifine.OptiFineTweaker\"\n    ],\n    \"formatVersion\": 1,\n    \"name\": \"Sky Factory 4 4.2.4\"\n}\n");

    let cfg = std::fs::read_to_string(root.join("instance.cfg")).unwrap();
    for line in ["name=Sky Factory 4", "iconKey=atl_skyfactory4", "ManagedPack=true", "ManagedPackType=atlauncher", "ManagedPackID=SkyFactory4", "ManagedPackName=Sky Factory 4", "ManagedPackVersionID=4.2.4", "ManagedPackVersionName=4.2.4"] {
        assert!(cfg.lines().any(|l| l == line), "{line} in {cfg}");
    }
    let (groups, _) = bora_instance::groups::GroupList::load(data.path(), &data.path().join("instances")).unwrap();
    assert!(groups.groups["ATLauncher"].instances.contains("Sky Factory 4"));
    assert_eq!(std::fs::read_dir(data.path().join(".staging")).unwrap().count(), 0);
}

fn small(mods: &str, loader: &str) -> PackVersion {
    parse_version(format!(r#"{{"version":"1","minecraft":"1.20.1","noConfigs":true,"loader":{loader},"mods":[{mods}]}}"#).as_bytes()).unwrap()
}

const NO_LOADER: &str = r#"{"type":"","metadata":{}}"#;

#[tokio::test]
async fn loaders() {
    let (base, _) = server(HashMap::new()).await;
    let atl = client(&base);
    let data = tempfile::tempdir().unwrap();
    let meta = FakeMeta::default()
        .list("net.fabricmc.fabric-loader", &[entry("0.16.9", None, false, "2024-02-01T00:00:00+00:00"), entry("0.16.5", None, true, "2024-01-01T00:00:00+00:00")].join(","))
        .list("net.neoforged", &entry("47.1.104", Some("1.20.1"), false, "2024-01-01T00:00:00+00:00"));
    let install = |v: PackVersion, choices: Choices, name: &'static str| {
        let (atl, data, meta) = (&atl, data.path().to_owned(), &meta);
        async move {
            let created = atl.install(&data, "P", "1", &v, &choices, meta, &request(name), InstallMode::Install, &|_, _| {}).await?;
            Ok::<_, bora_modplatform::Error>(components(&data.join("instances").join(created.id)).into_iter().map(|c| (c.0, c.1)).collect::<Vec<_>>())
        }
    };
    let pair = |u: &str, v: &str| (u.to_owned(), v.to_owned());
    // Fabric's newest, whatever the Minecraft version.
    let latest = small("", r#"{"type":"fabric","metadata":{"latest":true}}"#);
    assert_eq!(install(latest, Choices::default(), "a").await.unwrap(), [pair("net.minecraft", "1.20.1"), pair("net.fabricmc.fabric-loader", "0.16.9")]);
    let recommended = small("", r#"{"type":"fabric","metadata":{"recommended":true,"loader":"0.1"}}"#);
    assert_eq!(install(recommended, Choices::default(), "b").await.unwrap()[1], pair("net.fabricmc.fabric-loader", "0.16.5"));
    let neo = small("", r#"{"type":"neoforge","metadata":{"latest":true}}"#);
    assert_eq!(install(neo, Choices::default(), "c").await.unwrap()[1], pair("net.neoforged", "47.1.104"));
    // The pack's own version.
    let fixed = small("", r#"{"type":"forge","metadata":{"version":"47.2.0"}}"#);
    assert_eq!(install(fixed, Choices::default(), "d").await.unwrap()[1], pair("net.minecraftforge", "47.2.0"));
    // Chosen by the user.
    let choose = small("", r#"{"type":"forge","choose":true,"metadata":{}}"#);
    let chosen = Choices { loader_version: Some("47.3.0".into()), ..Default::default() };
    assert_eq!(install(choose.clone(), chosen, "e").await.unwrap()[1], pair("net.minecraftforge", "47.3.0"));
    assert!(install(choose, Choices::default(), "f").await.is_err());
    // Errors.
    let none = small("", r#"{"type":"forge","metadata":{"recommended":true}}"#);
    assert!(install(none, Choices::default(), "g").await.unwrap_err().to_string().contains("Failed to find version for forge loader"));
    let unset = small("", r#"{"type":"forge","metadata":{}}"#);
    assert!(install(unset, Choices::default(), "h").await.unwrap_err().to_string().contains("No loader version set for modpack!"));
    let vanilla = small("", NO_LOADER);
    assert_eq!(install(vanilla, Choices::default(), "i").await.unwrap(), [pair("net.minecraft", "1.20.1")]);
    assert_eq!(std::fs::read_dir(data.path().join("instances")).unwrap().count(), 6);
}

#[tokio::test]
async fn failures_leave_nothing() {
    let local = tempfile::tempdir().unwrap();
    let blocked_file = local.path().join("Blocked-1.0.jar");
    std::fs::write(&blocked_file, b"by hand").unwrap();
    let (base, _) = server(routes(&[("/cdn/m.jar", b"m"), ("/cdn/packs/P/versions/1/Configs.zip", &zip(&[("../evil", b"x")]))])).await;
    let atl = client(&base);
    let data = tempfile::tempdir().unwrap();
    let meta = FakeMeta::default();
    let install = |v: PackVersion, choices: Choices| {
        let (atl, data, meta) = (&atl, data.path().to_owned(), &meta);
        async move { atl.install(&data, "P", "1", &v, &choices, meta, &request("P"), InstallMode::Install, &|_, _| {}).await }
    };
    let error = |r: Result<bora_modplatform::mrpack::Created, bora_modplatform::Error>| r.unwrap_err().to_string();

    let bad_md5 = small(r#"{"name":"M","version":"1","url":"m.jar","file":"m.jar","md5":"0123456789abcdef0123456789abcdef","download":"server","type":"mods","client":true}"#, NO_LOADER);
    assert!(error(install(bad_md5, Choices::default()).await).contains("checksum"));
    let traversal = small(r#"{"name":"M","version":"1","url":"m.jar","file":"../../m.jar","download":"server","type":"mods","client":true}"#, NO_LOADER);
    assert!(error(install(traversal, Choices::default()).await).contains("Blocked path traversal in ../../m.jar"));
    let unknown = small(r#"{"name":"M","version":"1","url":"m.jar","file":"m.jar","download":"torrent","type":"mods","client":true}"#, NO_LOADER);
    assert!(error(install(unknown, Choices::default()).await).contains("Unknown download type: torrent"));
    let kind = small(r#"{"name":"M","version":"1","url":"m.jar","file":"m.jar","download":"server","type":"weird","client":true}"#, NO_LOADER);
    assert!(error(install(kind, Choices::default()).await).contains("Unknown mod type: weird"));
    let optional = small(r#"{"name":"M","version":"1","url":"m.jar","file":"m.jar","download":"server","type":"mods","client":true,"optional":true}"#, NO_LOADER);
    assert!(error(install(optional, Choices::default()).await).contains("Aborted"));
    let library = parse_version(br#"{"version":"1","minecraft":"1","noConfigs":true,"libraries":[{"url":"u","file":"f.jar","md5":"1","download":"browser"}]}"#).unwrap();
    assert!(error(install(library, Choices::default()).await).contains("Unknown or unsupported download type: browser"));
    let mut configs = small("", NO_LOADER);
    configs.no_configs = false;
    assert!(error(install(configs, Choices::default()).await).contains("Failed to extract configs"));

    // A mod to download by hand: refused without the file, copied with it.
    let browser = small(
        &format!(r#"{{"name":"Blocked","version":"1","url":"https://site.example/blocked","file":"Blocked-1.0.jar","md5":"{}","download":"browser","type":"mods","client":true}}"#, md5(b"by hand")),
        NO_LOADER,
    );
    assert!(error(install(browser.clone(), Choices::default()).await).contains("Unknown download type: browser"));
    assert_eq!(std::fs::read_dir(data.path().join("instances")).map(|d| d.count()).unwrap_or(0), 0);
    assert_eq!(std::fs::read_dir(data.path().join(".staging")).unwrap().count(), 0);

    // BlockedModsDialog: listed by file name and md5, found in the downloads folder.
    let mut session = Session::new(
        blocked_list(&browser, &[]),
        HashType::Md5,
        Settings { downloads_dir: local.path().to_owned(), mods_dir: local.path().join("none"), ..Default::default() },
    );
    assert_eq!((session.mods[0].name.as_str(), session.mods[0].website_url.as_str()), ("Blocked-1.0.jar", "https://site.example/blocked"));
    session.start();
    assert!(session.all_matched());
    let files = blocked_answer(&session.mods);
    assert_eq!(files.len(), 1);
    let created = install(browser.clone(), Choices { blocked: Some(files), ..Default::default() }).await.unwrap();
    assert_eq!(std::fs::read(data.path().join("instances").join(&created.id).join("minecraft/mods/Blocked-1.0.jar")).unwrap(), b"by hand");
    // A file the user did not find is left out.
    let created = install(browser, Choices { blocked: Some(HashMap::new()), ..Default::default() }).await.unwrap();
    assert!(!data.path().join("instances").join(&created.id).join("minecraft/mods").exists());
    // The user's file stays.
    assert!(blocked_file.exists());
}
