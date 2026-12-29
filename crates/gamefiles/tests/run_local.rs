//! End-to-end game update against a local static HTTP server.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use bora_gamefiles::fmllibs::FmlLib;
use bora_gamefiles::meta_files::{MetaFiles, NetMode};
use bora_gamefiles::plan::{AssetIndexDownload, LibraryDownload, LibraryPlan};
use bora_gamefiles::run::Updater;
use bora_net::checksum::{digest_hex, Algorithm};
use bora_net::job::{build_client, Proxy};
use bora_net::{JobConfig, MetaCache, NetJob};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

type Files = Arc<Mutex<HashMap<String, Vec<u8>>>>;

async fn serve(files: Files, hits: Arc<Mutex<usize>>) -> String {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (sock, _) = l.accept().await.unwrap();
            let (files, hits) = (files.clone(), hits.clone());
            tokio::spawn(async move {
                let (r, mut w) = sock.into_split();
                let mut r = BufReader::new(r);
                let mut line = String::new();
                r.read_line(&mut line).await.unwrap();
                loop {
                    let mut h = String::new();
                    r.read_line(&mut h).await.unwrap();
                    if h.trim().is_empty() {
                        break;
                    }
                }
                *hits.lock().await += 1;
                let path = line.split_whitespace().nth(1).unwrap_or("/").to_owned();
                let body = files.lock().await.get(&path).cloned();
                let out = match body {
                    Some(b) => {
                        let mut v = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nCache-Control: max-age=600\r\nConnection: close\r\n\r\n", b.len()).into_bytes();
                        v.extend(b);
                        v
                    }
                    None => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
                };
                let _ = w.write_all(&out).await;
                let _ = w.shutdown().await;
            });
        }
    });
    format!("http://{addr}")
}

fn job() -> Arc<NetJob> {
    let cfg = JobConfig { concurrency: 4, retry_limit: 0, transfer_timeout: Duration::from_secs(5), user_agent: "t/1".into() };
    Arc::new(NetJob::new(build_client(&Proxy::None).unwrap(), cfg, None))
}

#[tokio::test]
async fn libraries_fml_and_assets() {
    let files: Files = Arc::default();
    let hits: Arc<Mutex<usize>> = Arc::default();
    let base = serve(files.clone(), hits.clone()).await;
    let lib = b"library jar".to_vec();
    let fml = b"argo".to_vec();
    let obj = b"sound".to_vec();
    let obj_hash = digest_hex(Algorithm::Sha1, &obj);
    let index = format!(r#"{{"objects":{{"minecraft/sounds/a.ogg":{{"hash":"{obj_hash}","size":{}}}}}}}"#, obj.len()).into_bytes();
    {
        let mut f = files.lock().await;
        f.insert("/libs/org/x/lib/1.0/lib-1.0.jar".into(), lib.clone());
        f.insert("/fml/argo-small-3.2.jar".into(), fml.clone());
        f.insert("/indexes/17.json".into(), index.clone());
        f.insert(format!("/res/{}/{}", &obj_hash[..2], obj_hash), obj.clone());
    }
    let data = tempfile::tempdir().unwrap();
    let cache = Arc::new(Mutex::new(MetaCache::with_prism_bases(data.path())));
    let job = Arc::new(NetJob::new(build_client(&Proxy::None).unwrap(), JobConfig { concurrency: 4, retry_limit: 0, transfer_timeout: Duration::from_secs(5), user_agent: "t/1".into() }, Some(cache.clone())));
    let up = Updater { job, cache: cache.clone(), cancel: CancellationToken::new() };
    let game = data.path().join("instances/i/minecraft");
    Updater::ensure_folders(&game).unwrap();

    let plan = LibraryPlan {
        downloads: vec![LibraryDownload { storage: "org/x/lib/1.0/lib-1.0.jar".into(), url: format!("{base}/libs/org/x/lib/1.0/lib-1.0.jar"), sha1: digest_hex(Algorithm::Sha1, &lib), always_stale: false }],
        missing_local: vec![],
    };
    up.libraries(&plan).await.unwrap();
    assert_eq!(std::fs::read(data.path().join("libraries/org/x/lib/1.0/lib-1.0.jar")).unwrap(), lib);

    // FML lib with a deliberately different checksum fails; the real one succeeds.
    let wrong = [FmlLib { filename: "argo-small-3.2.jar", sha1: "58912ea2858d168c50781f956fa5b59f0f7c6b51" }];
    assert!(up.fml_libs(&wrong, &format!("{base}/fml/"), &game).await.is_err());
    let sha = digest_hex(Algorithm::Sha1, &fml);
    let leaked: &'static str = Box::leak(sha.into_boxed_str());
    up.fml_libs(&[FmlLib { filename: "argo-small-3.2.jar", sha1: leaked }], &format!("{base}/fml/"), &game).await.unwrap();
    assert_eq!(std::fs::read(game.join("lib/argo-small-3.2.jar")).unwrap(), fml);

    let idx = AssetIndexDownload { id: "17".into(), url: format!("{base}/indexes/17.json"), sha1: digest_hex(Algorithm::Sha1, &index), path: data.path().join("assets/indexes/17.json") };
    up.assets(&idx, data.path(), &format!("{base}/res/")).await.unwrap();
    assert_eq!(std::fs::read(data.path().join("assets/objects").join(&obj_hash[..2]).join(&obj_hash)).unwrap(), obj);

    // metacache: eternal library entry, aged asset index entry
    cache.lock().await.save().unwrap();
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(data.path().join("metacache")).unwrap()).unwrap();
    let e = saved["entries"].as_array().unwrap();
    assert!(e.iter().any(|x| x["base"] == "libraries" && x["eternal"] == true && x["md5sum"] == digest_hex(Algorithm::Md5, &lib)));
    assert!(e.iter().any(|x| x["base"] == "asset_indexes" && x["max_age"] == 600));

    // second run: library cached (no request), objects present (no request);
    // the asset index is always refetched like Prism.
    let before = *hits.lock().await;
    up.libraries(&plan).await.unwrap();
    up.assets(&idx, data.path(), &format!("{base}/res/")).await.unwrap();
    assert_eq!(*hits.lock().await - before, 1, "only the asset index is refetched");

    // missing local artifacts are fatal
    let bad = LibraryPlan { downloads: vec![], missing_local: vec!["/x/libraries/foo.jar".into()] };
    assert!(up.libraries(&bad).await.is_err());
}

#[tokio::test]
async fn meta_chain_with_sha256() {
    let files: Files = Arc::default();
    let base = serve(files.clone(), Arc::default()).await;
    let version = br#"{"formatVersion":1,"uid":"net.minecraft","version":"1.0","mainClass":"M"}"#.to_vec();
    let list = format!(r#"{{"formatVersion":1,"uid":"net.minecraft","versions":[{{"version":"1.0","releaseTime":"2020-01-01T00:00:00+00:00","sha256":"{}"}}]}}"#, digest_hex(Algorithm::Sha256, &version)).into_bytes();
    let index = format!(r#"{{"formatVersion":1,"packages":[{{"uid":"net.minecraft","sha256":"{}"}}]}}"#, digest_hex(Algorithm::Sha256, &list)).into_bytes();
    {
        let mut f = files.lock().await;
        f.insert("/meta/index.json".into(), index);
        f.insert("/meta/net.minecraft/index.json".into(), list);
        f.insert("/meta/net.minecraft/1.0.json".into(), version.clone());
    }
    let data = tempfile::tempdir().unwrap();
    let cache = Arc::new(Mutex::new(MetaCache::with_prism_bases(data.path())));
    let meta = MetaFiles::new(&format!("{base}/meta"), data.path().join("meta"), job(), cache);
    assert_eq!(meta.load_version("net.minecraft", "1.0", NetMode::Online).await.unwrap(), version);
    // offline afterwards: served from disk
    assert_eq!(meta.load_version("net.minecraft", "1.0", NetMode::Offline).await.unwrap(), version);
    // tampered local file is rejected online and refetched
    std::fs::write(data.path().join("meta/net.minecraft/1.0.json"), b"{\"tampered\":true}").unwrap();
    assert_eq!(meta.load_version("net.minecraft", "1.0", NetMode::Online).await.unwrap(), version);
    // server serving a file that does not match the published sha256 -> error, not kept
    files.lock().await.insert("/meta/net.minecraft/1.0.json".into(), b"{\"evil\":true}".to_vec());
    std::fs::remove_file(data.path().join("meta/net.minecraft/1.0.json")).unwrap();
    assert!(meta.load_version("net.minecraft", "1.0", NetMode::Online).await.is_err());
    assert!(!data.path().join("meta/net.minecraft/1.0.json").exists());
}
