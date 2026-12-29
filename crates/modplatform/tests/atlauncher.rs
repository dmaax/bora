//! ATLauncher's CDN and API against a local mock server.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use rl_modplatform::atlauncher::{Atl, Sorting, filter};
use rl_net::{JobConfig, NetJob};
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
