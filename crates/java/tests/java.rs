use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[cfg(unix)]
use bora_java::find;
use bora_java::{install, managed};
use bora_net::{Algorithm, JobConfig, NetJob, checksum::digest_hex};
use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// Serves `files` by path; anything else is a 404.
async fn server(files: HashMap<String, Vec<u8>>) -> (String, NetJob) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let mut socket = BufReader::new(listener.accept().await.unwrap().0);
            let (mut first, mut line) = (String::new(), String::new());
            socket.read_line(&mut first).await.unwrap();
            while socket.read_line(&mut line).await.unwrap() > 2 {
                line.clear();
            }
            let body = files.get(first.split(' ').nth(1).unwrap());
            let status = if body.is_some() { "200 OK" } else { "404 Not Found" };
            let body = body.cloned().unwrap_or_default();
            let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = socket.write_all(&[head.as_bytes(), &body].concat()).await;
        }
    });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    (base, NetJob::new(client, JobConfig { retry_limit: 0, ..JobConfig::default() }, None))
}

fn version_file(url: &str, kind: &str, body: &[u8]) -> Vec<u8> {
    let entry = |os: &str, url: &str| json!({ "name": "java-runtime-x", "runtimeOS": os, "downloadType": kind, "url": url,
        "checksum": { "type": "sha256", "hash": digest_hex(Algorithm::Sha256, body) } });
    json!({ "runtimes": [entry("other-os", "http://wrong"), entry("linux-x64", url)] }).to_string().into_bytes()
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

async fn install_manifest(dir: &Path, files: serde_json::Value) -> Result<PathBuf, install::Error> {
    let (files_base, _) = server(HashMap::from([("/java".into(), b"java".to_vec())])).await;
    let manifest = json!({ "files": files }).to_string().replace("BASE", &files_base).into_bytes();
    let (base, job) = server(HashMap::from([("/m.json".into(), manifest.clone())])).await;
    let runtime = install::runtime(&version_file(&format!("{base}/m.json"), "manifest", &manifest), "linux-x64", "java-runtime-x").unwrap();
    install::install(&job, &runtime, dir, &|_, _| {}).await
}

fn file(hash_of: &[u8]) -> serde_json::Value {
    json!({ "type": "file", "executable": true, "downloads": { "raw": { "url": "BASE/java", "sha1": digest_hex(Algorithm::Sha1, hash_of) } } })
}

#[tokio::test]
async fn mojang_runtimes_are_complete_or_absent() {
    let dir = tempfile::tempdir().unwrap();
    // A failed installation leaves nothing.
    assert!(install_manifest(dir.path(), json!({ "bin/java": file(b"other") })).await.is_err());
    assert!(install_manifest(dir.path(), json!({ "readme": file(b"java") })).await.is_err(), "no bin/java");
    assert!(install_manifest(dir.path(), json!({ "bin/java": file(b"java"), "../evil": file(b"java") })).await.is_err());
    let escape = json!({ "bin/java": file(b"java"), "lib/x": { "type": "link", "target": "../../../evil" } });
    assert!(install_manifest(dir.path(), escape).await.is_err());
    assert!(names(dir.path()).is_empty());

    // One without its executable is replaced.
    std::fs::create_dir_all(dir.path().join("java-runtime-x/old")).unwrap();
    let files = json!({ "bin": { "type": "directory" }, "bin/java": file(b"java"), "legal/a/LICENSE": { "type": "link", "target": "../../bin/java" } });
    let java = install_manifest(dir.path(), files).await.unwrap();
    assert_eq!(java, dir.path().join("java-runtime-x/bin/java"));
    assert_eq!(names(&dir.path().join("java-runtime-x")), ["bin", "legal"]);
    assert_eq!(std::fs::read(dir.path().join("java-runtime-x/legal/a/LICENSE")).unwrap(), b"java");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(java).unwrap().permissions().mode() & 0o111, 0o111);
    }
    assert_eq!(names(dir.path()), ["java-runtime-x"]);
}

#[tokio::test]
async fn archives_lose_their_top_folder() {
    let dir = tempfile::tempdir().unwrap();
    // macOS layout, whose files must be reachable from the top.
    for (path, expected) in [("jdk-21/bin/java", "bin"), ("jdk-21/x.jre/Contents/Home/bin/java", "x.jre")] {
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
        let mut header = tar::Header::new_gnu();
        header.set_size(4);
        header.set_mode(0o755);
        tar.append_data(&mut header, path, &b"java"[..]).unwrap();
        let archive = tar.into_inner().unwrap().finish().unwrap();
        let (base, job) = server(HashMap::from([("/jdk.tar.gz".into(), archive.clone())])).await;
        let runtime = install::runtime(&version_file(&format!("{base}/jdk.tar.gz"), "archive", &archive), "linux-x64", "java-runtime-x").unwrap();
        let java = install::install(&job, &runtime, dir.path(), &|_, _| {}).await.unwrap();
        assert_eq!(std::fs::read(java).unwrap(), b"java");
        assert!(dir.path().join("java-runtime-x").join(expected).exists());
        assert_eq!(names(dir.path()), ["java-runtime-x"]);
    }
}

#[test]
fn runtimes_need_a_matching_platform_name_and_checksum() {
    let file = version_file("http://x", "archive", b"");
    assert!(install::runtime(&file, "linux-x64", "java-runtime-x").is_some());
    assert!(install::runtime(&file, "linux-x64", "jre-legacy").is_none());
    assert!(install::runtime(&file, "linux-arm64", "java-runtime-x").is_none());
    let unchecked = String::from_utf8(file).unwrap().replace("checksum", "nothing");
    assert!(install::runtime(unchecked.as_bytes(), "linux-x64", "java-runtime-x").is_none());
    for name in ["../x", "a/b", "", ".", "..", ".hidden", "/x"] {
        assert_eq!(managed(Path::new("/java"), name), None, "{name}");
    }
}

#[test]
#[cfg(unix)]
fn installations_are_found_once() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let add = |path: &str| {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "").unwrap();
        path
    };
    let expected = [
        add("path/java"),
        add("usr/lib/jvm/java-21/bin/java"),
        add("opt/openjdk-bin-17/bin/java"),
        add("home/.sdkman/candidates/java/8/bin/java"),
        add("data/java/java-runtime-x/bin/java"),
        add("home/.minecraft/runtime/jre-legacy/linux/jre-legacy/bin/java"),
    ];
    add("opt/other/bin/java");
    add("data/java/.java-runtime-y.part/bin/java");
    std::os::unix::fs::symlink("java-21", root.join("usr/lib/jvm/default")).unwrap();
    let env = |name: &str| match name {
        "PATH" => Some(root.join("path").display().to_string()),
        "HOME" => Some(root.join("home").display().to_string()),
        _ => None,
    };
    assert_eq!(find::candidates(&root, &env, &root.join("data/java")), expected);
}
