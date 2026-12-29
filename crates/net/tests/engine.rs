//! Download engine behaviour against a scripted local HTTP server.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use bora_net::checksum::{digest_hex, Algorithm};
use bora_net::job::{build_client, Proxy};
use bora_net::{Download, DownloadError, DownloadOutcome, JobConfig, MetaCache, NetJob, Sink};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

const BODY: &[u8] = b"hello world, this is the payload";

#[derive(Default)]
struct State {
    hits: HashMap<String, usize>,
    active: usize,
    max_active: usize,
}

async fn serve(state: Arc<Mutex<State>>) -> String {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (sock, _) = l.accept().await.unwrap();
            let state = state.clone();
            tokio::spawn(async move {
                let (r, mut w) = sock.into_split();
                let mut r = BufReader::new(r);
                let mut line = String::new();
                if r.read_line(&mut line).await.unwrap_or(0) == 0 {
                    return;
                }
                let path = line.split_whitespace().nth(1).unwrap_or("/").split('?').next().unwrap_or("/").to_owned();
                let mut headers = HashMap::new();
                loop {
                    let mut h = String::new();
                    r.read_line(&mut h).await.unwrap();
                    let h = h.trim_end().to_owned();
                    if h.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':') {
                        headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
                    }
                }
                let n = {
                    let mut s = state.lock().await;
                    let n = s.hits.entry(path.clone()).or_default();
                    *n += 1;
                    let n = *n;
                    s.active += 1;
                    s.max_active = s.max_active.max(s.active);
                    n
                };
                let resp = |status: &str, extra: &str, body: &[u8]| {
                    let mut v = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n", body.len()).into_bytes();
                    v.extend_from_slice(body);
                    v
                };
                let out = match path.as_str() {
                    "/ok" => resp("200 OK", "ETag: \"e1\"\r\nCache-Control: public, max-age=600\r\nLast-Modified: Tue, 01 Dec 2026 17:08:09 GMT\r\n", BODY),
                    "/cond" => {
                        if headers.get("if-none-match").map(String::as_str) == Some("\"e1\"") {
                            resp("304 Not Modified", "ETag: \"e1\"\r\nCache-Control: max-age=600\r\n", b"")
                        } else {
                            resp("200 OK", "ETag: \"e1\"\r\nCache-Control: max-age=600\r\n", BODY)
                        }
                    }
                    "/flaky" if n == 1 => resp("500 Internal Server Error", "", b"boom"),
                    "/flaky" => resp("200 OK", "", BODY),
                    "/ratelimit" if n == 1 => resp("429 Too Many Requests", "Retry-After: 1\r\n", b""),
                    "/ratelimit" => resp("200 OK", "", BODY),
                    "/redirect" => resp("302 Found", "Location: /ok\r\n", b""),
                    "/slow" => {
                        w.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nabc").await.unwrap();
                        tokio::time::sleep(Duration::from_secs(5)).await;
                        Vec::new()
                    }
                    "/range" => match headers.get("range").and_then(|r| r.strip_prefix("bytes=")).and_then(|r| r.trim_end_matches('-').parse::<usize>().ok()) {
                        Some(from) => resp("206 Partial Content", &format!("Content-Range: bytes {from}-{}/{}\r\n", BODY.len() - 1, BODY.len()), &BODY[from..]),
                        None => resp("200 OK", "", BODY),
                    },
                    "/busy" => {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        resp("200 OK", "", BODY)
                    }
                    "/ua" => resp("200 OK", "", headers.get("user-agent").cloned().unwrap_or_default().as_bytes()),
                    _ => resp("404 Not Found", "", b""),
                };
                let _ = w.write_all(&out).await;
                let _ = w.shutdown().await;
                state.lock().await.active -= 1;
            });
        }
    });
    format!("http://{addr}")
}

fn job(cache: Option<Arc<Mutex<MetaCache>>>) -> NetJob {
    let cfg = JobConfig { concurrency: 2, retry_limit: 2, transfer_timeout: Duration::from_secs(1), user_agent: "TestLauncher/1.0".into() };
    NetJob::new(build_client(&Proxy::None).unwrap(), cfg, cache)
}

async fn run1(j: &NetJob, d: Download) -> Result<DownloadOutcome, DownloadError> {
    j.run(vec![d], None, CancellationToken::new()).await.remove(0)
}

#[tokio::test]
async fn file_download_with_checksum_and_user_agent() {
    let base = serve(Arc::default()).await;
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("sub/file.bin");
    let j = job(None);
    let d = Download::new(format!("{base}/ok"), Sink::File(target.clone())).checksum(Algorithm::Sha1, &digest_hex(Algorithm::Sha1, BODY));
    assert!(matches!(run1(&j, d).await.unwrap(), DownloadOutcome::Written { bytes, .. } if bytes == BODY.len() as u64));
    assert_eq!(std::fs::read(&target).unwrap(), BODY);
    let ua = run1(&j, Download::new(format!("{base}/ua"), Sink::Memory)).await.unwrap();
    assert_eq!(ua, DownloadOutcome::Memory(b"TestLauncher/1.0".to_vec()));
    let r = run1(&j, Download::new(format!("{base}/redirect"), Sink::Memory)).await.unwrap();
    assert_eq!(r, DownloadOutcome::Memory(BODY.to_vec()));
}

#[tokio::test]
async fn checksum_mismatch_leaves_no_file() {
    let base = serve(Arc::default()).await;
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("file.bin");
    let j = job(None);
    let r = run1(&j, Download::new(format!("{base}/ok"), Sink::File(target.clone())).checksum(Algorithm::Sha256, &"0".repeat(64))).await;
    assert!(matches!(r, Err(DownloadError::Checksum { .. })));
    assert!(!target.exists());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0, "partial file removed");
}

#[tokio::test]
async fn retries_and_timeouts() {
    let state: Arc<Mutex<State>> = Arc::default();
    let base = serve(state.clone()).await;
    let j = job(None);
    assert!(run1(&j, Download::new(format!("{base}/flaky"), Sink::Memory)).await.is_ok());
    assert_eq!(state.lock().await.hits["/flaky"], 2);
    let started = std::time::Instant::now();
    let r = run1(&j, Download::new(format!("{base}/slow"), Sink::Memory)).await;
    assert!(matches!(r, Err(DownloadError::Timeout(_))), "{r:?}");
    assert_eq!(state.lock().await.hits["/slow"], 3, "1 try + NetworkRetryLimit(2) retries");
    assert!(started.elapsed() < Duration::from_secs(8));
    assert_eq!(run1(&j, Download::new(format!("{base}/missing"), Sink::Memory)).await, Err(DownloadError::Status(404)));
}

#[tokio::test]
async fn rate_limit_auto_retry() {
    let state: Arc<Mutex<State>> = Arc::default();
    let base = serve(state.clone()).await;
    let j = job(None);
    let mut d = Download::new(format!("{base}/ratelimit"), Sink::Memory);
    assert_eq!(run1(&j, d.clone()).await, Err(DownloadError::RateLimited(1)), "no auto-retry by default");
    d.auto_retry_429 = true;
    assert!(run1(&j, d).await.is_ok());
}

#[tokio::test]
async fn cache_hit_conditional_and_metacache() {
    let state: Arc<Mutex<State>> = Arc::default();
    let base = serve(state.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let cache = Arc::new(Mutex::new(MetaCache::with_prism_bases(dir.path())));
    let j = job(Some(cache.clone()));
    let now = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;

    let entry = cache.lock().await.resolve_entry("meta", "net.minecraft/index.json", "", now());
    assert!(entry.stale);
    let r = run1(&j, Download::new(format!("{base}/cond"), Sink::Cache { entry, eternal: false })).await.unwrap();
    assert!(matches!(r, DownloadOutcome::Written { .. }));
    // fresh entry -> no request at all
    let entry = cache.lock().await.resolve_entry("meta", "net.minecraft/index.json", "", now());
    assert!(!entry.stale);
    assert_eq!(entry.md5sum, digest_hex(Algorithm::Md5, BODY));
    assert_eq!((entry.etag.as_str(), entry.max_age), ("\"e1\"", 600));
    assert!(matches!(run1(&j, Download::new(format!("{base}/cond"), Sink::Cache { entry, eternal: false })).await.unwrap(), DownloadOutcome::CacheHit { .. }));
    assert_eq!(state.lock().await.hits["/cond"], 1);
    // expired entry with local file -> conditional request -> 304
    let mut stale = cache.lock().await.resolve_entry("meta", "net.minecraft/index.json", "", now() + 10_000);
    assert!(stale.stale);
    stale.etag = "\"e1\"".into();
    let r = run1(&j, Download::new(format!("{base}/cond"), Sink::Cache { entry: stale, eternal: false })).await.unwrap();
    assert!(matches!(r, DownloadOutcome::NotModified { .. }));
    // saved index is valid Prism format and reloads
    cache.lock().await.save().unwrap();
    let mut reloaded = MetaCache::with_prism_bases(dir.path());
    reloaded.load();
    assert!(!reloaded.resolve_entry("meta", "net.minecraft/index.json", "", now()).stale);
}

#[tokio::test]
async fn resume_and_accept_local() {
    let base = serve(Arc::default()).await;
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("big.bin");
    std::fs::write(dir.path().join("big.bin.bora-part"), &BODY[..10]).unwrap();
    let j = job(None);
    let mut d = Download::new(format!("{base}/range"), Sink::File(target.clone())).checksum(Algorithm::Sha1, &digest_hex(Algorithm::Sha1, BODY));
    d.resumable = true;
    let r = run1(&j, d).await.unwrap();
    assert!(matches!(r, DownloadOutcome::Written { resumed_from: 10, .. }), "{r:?}");
    assert_eq!(std::fs::read(&target).unwrap(), BODY);
    // AcceptLocalFiles: request fails, existing file accepted
    let mut d = Download::new(format!("{base}/missing"), Sink::File(target.clone()));
    d.accept_local_files = true;
    assert!(matches!(run1(&j, d).await.unwrap(), DownloadOutcome::AcceptedLocal { .. }));
}

#[tokio::test]
async fn concurrency_limit_and_cancellation() {
    let state: Arc<Mutex<State>> = Arc::default();
    let base = serve(state.clone()).await;
    let j = job(None);
    let ds: Vec<Download> = (0..8).map(|i| Download::new(format!("{base}/busy?{i}"), Sink::Memory)).collect();
    let rs = j.run(ds, None, CancellationToken::new()).await;
    assert!(rs.iter().all(Result::is_ok));
    assert!(state.lock().await.max_active <= 2, "max active {}", state.lock().await.max_active);

    let cancel = CancellationToken::new();
    cancel.cancel();
    let rs = j.run(vec![Download::new(format!("{base}/busy"), Sink::Memory)], None, cancel).await;
    assert_eq!(rs[0], Err(DownloadError::Cancelled));
}
