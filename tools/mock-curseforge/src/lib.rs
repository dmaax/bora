//! A mock of the CurseForge API v1 over `tests/fixtures/curseforge`: the
//! endpoints Prism 12.0.0's `FlameAPI.cpp` calls, under `/v1`, plus
//! Modrinth's `POST /version_files` under `/modrinth` (the
//! `FallbackMRBlockedMods` lookup by sha1) and the files under `/download`.
//!
//! Every `/v1` request must carry `x-api-key` with the mock's key, as the
//! real API wants; otherwise the answer is 403.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use bora_net::Algorithm;
use bora_net::checksum::digest_hex;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

/// A request the mock answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    pub method: String,
    /// Path and query.
    pub target: String,
    pub body: String,
    pub key: String,
}

pub struct Mock {
    /// `http://127.0.0.1:<port>`; the API is at `<base>/v1`.
    pub base: String,
    pub log: Arc<Mutex<Vec<Seen>>>,
}

impl Mock {
    pub fn api(&self) -> String {
        format!("{}/v1", self.base)
    }

    pub fn modrinth(&self) -> String {
        format!("{}/modrinth", self.base)
    }

    /// The requests so far, as `METHOD target body`.
    pub fn requests(&self) -> Vec<String> {
        self.log.lock().unwrap().iter().map(|s| format!("{} {} {}", s.method, s.target, s.body).trim_end().to_owned()).collect()
    }
}

/// The fixtures with what depends on the bytes filled in.
struct Data {
    mods: Vec<Value>,
    files: Vec<Value>,
    categories: Vec<Value>,
    /// By file id.
    contents: BTreeMap<i64, Vec<u8>>,
}

fn zip_dir(dir: &Path) -> Vec<u8> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                walk(&path, out);
            } else {
                out.push(path);
            }
        }
    }
    let mut files = Vec::new();
    walk(dir, &mut files);
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for file in files {
        let name = file.strip_prefix(dir).unwrap().to_string_lossy().replace('\\', "/");
        zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(&std::fs::read(&file).unwrap()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn read_list(path: &Path) -> Vec<Value> {
    serde_json::from_str::<Value>(&std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))).unwrap().as_array().cloned().unwrap_or_default()
}

impl Data {
    fn load(fixtures: &Path, base: &str) -> Data {
        let mut contents = BTreeMap::new();
        let mut files = read_list(&fixtures.join("files.json"));
        for f in &mut files {
            let id = f["id"].as_i64().unwrap();
            let name = f["fileName"].as_str().unwrap().to_owned();
            let pack = fixtures.join("packs").join(id.to_string());
            let bytes = if pack.is_dir() {
                zip_dir(&pack)
            } else {
                std::fs::read(fixtures.join("contents").join(&name)).unwrap_or_else(|_| format!("CurseForge mock file {id} ({name})\n").into_bytes())
            };
            if let Some(url) = f["downloadUrl"].as_str() {
                f["downloadUrl"] = json!(url.replace("{base}", base));
            }
            f["hashes"] = json!([{ "value": digest_hex(Algorithm::Sha1, &bytes), "algo": 1 }, { "value": digest_hex(Algorithm::Md5, &bytes), "algo": 2 }]);
            f["fileLength"] = json!(bytes.len());
            f["fileFingerprint"] = json!(bora_modplatform::flame::murmur2::fingerprint(&bytes));
            contents.insert(id, bytes);
        }
        Data { mods: read_list(&fixtures.join("mods.json")), files, categories: read_list(&fixtures.join("categories.json")), contents }
    }

    fn file(&self, id: i64) -> Option<&Value> {
        self.files.iter().find(|f| f["id"].as_i64() == Some(id))
    }

    fn the_mod(&self, id: i64) -> Option<&Value> {
        self.mods.iter().find(|m| m["id"].as_i64() == Some(id))
    }
}

/// `QUrl` percent-decoding of a query value.
fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(byte) = text.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn ids(body: &Value, key: &str) -> Vec<i64> {
    let list = body.get(key).and_then(Value::as_array).cloned().unwrap_or_default();
    list.iter().filter_map(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok())).collect()
}

fn data(v: Value) -> (u16, Vec<u8>) {
    (200, json!({ "data": v }).to_string().into_bytes())
}

/// The answer to one request: status and body.
fn answer(d: &Data, key: &str, base: &str, seen: &Seen) -> (u16, Vec<u8>) {
    let (path, query) = seen.target.split_once('?').unwrap_or((&seen.target, ""));
    let query: BTreeMap<String, String> = query.split('&').filter_map(|kv| kv.split_once('=')).map(|(k, v)| (k.to_owned(), decode(v))).collect();
    let body: Value = serde_json::from_str(&seen.body).unwrap_or(Value::Null);
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    if parts.first() == Some(&"v1") && seen.key != key {
        return (403, b"{\"error\":\"forbidden\"}".to_vec());
    }
    let int = |s: &str| s.parse::<i64>().ok();
    match parts[..] {
        ["download", id] => match int(id).and_then(|id| d.contents.get(&id)) {
            Some(bytes) => (200, bytes.clone()),
            None => (404, Vec::new()),
        },
        ["v1", "mods", "search"] => {
            let class = query.get("classId").and_then(|c| int(c));
            let filter = query.get("searchFilter").map(|s| s.to_lowercase()).unwrap_or_default();
            let index = query.get("index").and_then(|i| int(i)).unwrap_or(0).max(0) as usize;
            let size = query.get("pageSize").and_then(|i| int(i)).unwrap_or(50).max(0) as usize;
            let found: Vec<Value> = d
                .mods
                .iter()
                .filter(|m| class.is_none_or(|c| m["classId"].as_i64() == Some(c)))
                .filter(|m| m["name"].as_str().unwrap_or_default().to_lowercase().contains(&filter))
                .skip(index)
                .take(size)
                .cloned()
                .collect();
            let count = found.len();
            (200, json!({ "data": found, "pagination": { "index": index, "pageSize": size, "resultCount": count, "totalCount": count } }).to_string().into_bytes())
        }
        ["v1", "mods"] if seen.method == "POST" => data(Value::Array(ids(&body, "modIds").iter().filter_map(|id| d.the_mod(*id).cloned()).collect())),
        ["v1", "mods", "files"] if seen.method == "POST" => data(Value::Array(ids(&body, "fileIds").iter().filter_map(|id| d.file(*id).cloned()).collect())),
        ["v1", "mods", id] => match int(id).and_then(|id| d.the_mod(id)) {
            Some(m) => data(m.clone()),
            None => (404, Vec::new()),
        },
        ["v1", "mods", id, "description"] => data(json!(format!("<p>Description of {id}</p>"))),
        ["v1", "mods", id, "files"] => {
            let id = int(id);
            let version = query.get("gameVersion");
            let loader = query.get("modLoaderType").and_then(|l| int(l)).and_then(|l| ["", "forge", "cauldron", "liteloader", "fabric", "quilt", "neoforge"].get(l as usize).copied());
            let has = |f: &Value, name: &str| f["gameVersions"].as_array().into_iter().flatten().any(|v| v.as_str().is_some_and(|v| v.eq_ignore_ascii_case(name)));
            let found = d
                .files
                .iter()
                .filter(|f| f["modId"].as_i64() == id)
                .filter(|f| version.is_none_or(|v| has(f, v)))
                .filter(|f| loader.is_none_or(|l| has(f, l)))
                .cloned()
                .collect();
            data(Value::Array(found))
        }
        ["v1", "mods", _, "files", file] => match int(file).and_then(|id| d.file(id)) {
            Some(f) => data(f.clone()),
            None => (404, Vec::new()),
        },
        ["v1", "mods", _, "files", file, "changelog"] => data(json!(format!("<ul><li>Changes of file {file}</li></ul>"))),
        ["v1", "fingerprints"] | ["v1", "fingerprints", _] if seen.method == "POST" => {
            let wanted = ids(&body, "fingerprints");
            let matches: Vec<Value> = d
                .files
                .iter()
                .filter(|f| f["fileFingerprint"].as_i64().is_some_and(|p| wanted.contains(&p)))
                .map(|f| json!({ "id": f["modId"], "file": f, "latestFiles": [f] }))
                .collect();
            let ids: Vec<Value> = matches.iter().map(|m| m["file"]["fileFingerprint"].clone()).collect();
            let unmatched: Vec<i64> = wanted.iter().copied().filter(|w| !ids.iter().any(|i| i.as_i64() == Some(*w))).collect();
            data(json!({ "isCacheBuilt": true, "exactMatches": matches, "exactFingerprints": ids, "partialMatches": [], "partialMatchFingerprints": {}, "unmatchedFingerprints": unmatched }))
        }
        ["v1", "categories"] => {
            let class = query.get("classId").and_then(|c| int(c));
            data(Value::Array(d.categories.iter().filter(|c| class.is_none_or(|k| c["classId"].as_i64() == Some(k))).cloned().collect()))
        }
        // Modrinth's answer for files it has too: version objects by hash.
        ["modrinth", "version_files"] if seen.method == "POST" => {
            let hashes: Vec<String> = body["hashes"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
            let mut out = serde_json::Map::new();
            for f in d.files.iter().filter(|f| f["modId"].as_i64() == Some(1005)) {
                let sha1 = f["hashes"][0]["value"].as_str().unwrap_or_default().to_owned();
                if !hashes.contains(&sha1) {
                    continue;
                }
                let id = f["id"].as_i64().unwrap_or(0);
                let bytes = &d.contents[&id];
                out.insert(
                    sha1.clone(),
                    json!({
                        "id": "MRFALLBK", "project_id": "MRPROJ01", "name": "Fallback Mod 1.0", "version_number": "1.0", "version_type": "release",
                        "date_published": "2024-01-01T00:00:00Z", "game_versions": ["1.20.1"], "loaders": ["forge"], "dependencies": [],
                        "files": [{ "url": format!("{base}/download/{id}"), "filename": f["fileName"], "primary": true, "size": bytes.len(),
                                    "hashes": { "sha1": sha1, "sha512": digest_hex(Algorithm::Sha512, bytes) } }]
                    }),
                );
            }
            (200, Value::Object(out).to_string().into_bytes())
        }
        _ => (404, Vec::new()),
    }
}

async fn handle(socket: tokio::net::TcpStream, d: Arc<Data>, key: Arc<String>, base: Arc<String>, log: Arc<Mutex<Vec<Seen>>>) -> std::io::Result<()> {
    let mut socket = BufReader::new(socket);
    let mut line = String::new();
    socket.read_line(&mut line).await?;
    let mut words = line.split(' ');
    let method = words.next().unwrap_or_default().to_owned();
    let target = words.next().unwrap_or_default().to_owned();
    let (mut header, mut length, mut api_key) = (String::new(), 0, String::new());
    while socket.read_line(&mut header).await? > 2 {
        let lower = header.to_lowercase();
        if let Some(n) = lower.strip_prefix("content-length:") {
            length = n.trim().parse().unwrap_or(0);
        }
        if lower.starts_with("x-api-key:") {
            api_key = header["x-api-key:".len()..].trim().to_owned();
        }
        header.clear();
    }
    let mut body = vec![0; length];
    socket.read_exact(&mut body).await?;
    let seen = Seen { method, target, body: String::from_utf8_lossy(&body).into_owned(), key: api_key };
    let (status, reply) = answer(&d, &key, &base, &seen);
    log.lock().unwrap().push(seen);
    let reason = match status {
        200 => "OK",
        403 => "Forbidden",
        _ => "Not Found",
    };
    let head = format!("HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", reply.len());
    socket.write_all(&[head.as_bytes(), &reply].concat()).await
}

/// Serves `fixtures` on `listener` until the runtime stops.
pub async fn run(listener: TcpListener, fixtures: &Path, key: &str, log: Arc<Mutex<Vec<Seen>>>) {
    let base = Arc::new(format!("http://{}", listener.local_addr().unwrap()));
    let d = Arc::new(Data::load(fixtures, &base));
    let key = Arc::new(key.to_owned());
    loop {
        let Ok((socket, _)) = listener.accept().await else { continue };
        let (d, key, base, log) = (d.clone(), key.clone(), base.clone(), log.clone());
        tokio::spawn(async move {
            let _ = handle(socket, d, key, base, log).await;
        });
    }
}

/// The fixtures of this repository.
pub fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/curseforge")
}

/// Starts a mock on a free port of 127.0.0.1, in the current runtime.
pub async fn start(key: &str) -> Mock {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let log = Arc::new(Mutex::new(Vec::new()));
    let (key, seen) = (key.to_owned(), log.clone());
    tokio::spawn(async move { run(listener, &fixtures(), &key, seen).await });
    Mock { base, log }
}
