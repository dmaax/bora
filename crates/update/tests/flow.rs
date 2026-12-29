//! The updater's whole flow against a local mock of GitHub's releases API
//! (no real service is contacted): check, list, download, signature check,
//! backup, unpack, hand-over to the unpacked updater, install, rollback.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bora_update::assets::Platform;
use bora_update::install::UpdateLog;
use bora_update::markers;
use bora_update::signature::SecretKey;
use bora_update::updater::{self, Context, Options, Spawner};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

type Routes = Arc<Mutex<HashMap<String, Vec<u8>>>>;

/// A tiny HTTP/1.1 server: path (with query) → body, 404 otherwise.
async fn serve(routes: Routes) -> String {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((sock, _)) = l.accept().await else { return };
            let routes = routes.clone();
            tokio::spawn(async move {
                let (r, mut w) = sock.into_split();
                let mut r = BufReader::new(r);
                let mut line = String::new();
                if r.read_line(&mut line).await.unwrap_or(0) == 0 {
                    return;
                }
                let path = line.split_whitespace().nth(1).unwrap_or("/").to_owned();
                loop {
                    let mut h = String::new();
                    if r.read_line(&mut h).await.unwrap_or(0) == 0 || h.trim().is_empty() {
                        break;
                    }
                }
                let body = routes.lock().unwrap().get(&path).cloned();
                let (status, body) = match body {
                    Some(b) => ("200 OK", b),
                    None => ("404 Not Found", b"{\"message\":\"Not Found\"}".to_vec()),
                };
                let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = w.write_all(head.as_bytes()).await;
                let _ = w.write_all(&body).await;
                let _ = w.shutdown().await;
                let mut rest = Vec::new();
                let _ = r.read_to_end(&mut rest).await;
            });
        }
    });
    format!("http://{addr}")
}

/// A started program and its arguments.
type Started = (PathBuf, Vec<String>);

#[derive(Default, Clone)]
struct Recorder(Arc<Mutex<Vec<Started>>>);

impl Spawner for Recorder {
    fn spawn_detached(&self, program: &Path, args: &[String], _cwd: Option<&Path>) -> std::io::Result<()> {
        self.0.lock().unwrap().push((program.to_owned(), args.to_vec()));
        Ok(())
    }
}

fn key() -> SecretKey {
    SecretKey::from_seed([42; 32], *b"bora-key")
}

fn tar_gz(files: &[(&str, &str)]) -> Vec<u8> {
    let mut b = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
    for (name, text) in files {
        let mut h = tar::Header::new_gnu();
        h.set_size(text.len() as u64);
        h.set_mode(0o755);
        b.append_data(&mut h, name, text.as_bytes()).unwrap();
    }
    b.into_inner().unwrap().finish().unwrap()
}

fn asset_json(id: i64, name: &str, size: usize, base: &str) -> String {
    format!(
        r#"{{"id": {id}, "name": "{name}", "label": "", "content_type": "application/octet-stream", "size": {size},
            "created_at": "2026-12-28T10:00:00Z", "updated_at": "2026-12-28T10:00:00Z", "browser_download_url": "{base}/dl/{name}"}}"#
    )
}

/// One release `v1.0.1` with a portable archive and its signature.
struct Mock {
    base: String,
    routes: Routes,
}

const ARCHIVE: &str = "Bora-Linux-x86_64-portable-1.0.1.tar.gz";

impl Mock {
    async fn new() -> Mock {
        let routes: Routes = Arc::default();
        let base = serve(routes.clone()).await;
        Mock { base, routes }
    }

    fn put(&self, path: &str, body: Vec<u8>) {
        self.routes.lock().unwrap().insert(path.into(), body);
    }

    /// Publishes `files` as the archive, signed by `signer` (or unsigned).
    fn release(&self, files: &[(&str, &str)], signer: Option<&SecretKey>) {
        let archive = tar_gz(files);
        let sig = signer.map(|sk| sk.sign(&archive, &format!("timestamp:1767000000\tfile:{ARCHIVE}")));
        self.publish(archive, sig);
    }

    fn publish(&self, archive: Vec<u8>, sig: Option<String>) {
        let mut assets = vec![asset_json(11, ARCHIVE, archive.len(), &self.base)];
        if let Some(sig) = sig {
            assets.push(asset_json(12, &format!("{ARCHIVE}.minisig"), sig.len(), &self.base));
            self.put(&format!("/dl/{ARCHIVE}.minisig"), sig.into_bytes());
        }
        self.put(&format!("/dl/{ARCHIVE}"), archive);
        let list = format!(
            r#"[{{"id": 2, "name": "Bora 1.0.1", "tag_name": "v1.0.1", "created_at": "2026-12-28T10:00:00Z", "published_at": "2026-12-28T10:00:00Z",
                 "draft": false, "prerelease": false, "body": "* better", "assets": [{}]}},
                {{"id": 1, "name": "Bora 1.0.0", "tag_name": "v1.0.0", "created_at": "2026-12-01T10:00:00Z", "published_at": "2026-12-01T10:00:00Z",
                 "draft": false, "prerelease": false, "body": "", "assets": []}}]"#,
            assets.join(",")
        );
        self.put("/repos/someone/bora/releases?per_page=30&page=1", list.into_bytes());
    }

    fn url(&self) -> String {
        format!("{}/repos/someone/bora/releases", self.base)
    }
}

/// A portable installation (data dir = root) of version 1.0.0.
fn install_dir(dir: &Path) -> PathBuf {
    let root = dir.join("Bora");
    std::fs::create_dir_all(root.join("instances/demo")).unwrap();
    std::fs::write(root.join("bora"), "gui 1.0.0").unwrap();
    std::fs::write(root.join("bora-updater"), "updater 1.0.0").unwrap();
    std::fs::write(root.join("portable.txt"), "").unwrap();
    std::fs::write(root.join("instances/demo/instance.cfg"), "name=demo\n").unwrap();
    root
}

fn context(root: &Path, key: Option<&SecretKey>, spawner: &Recorder) -> Context {
    Context {
        root: root.to_owned(),
        data: root.to_owned(),
        portable: true,
        appimage: None,
        flatpak: false,
        platform: Platform { artifact: "Linux".into(), arm64: false, portable: true, appimage: false },
        version: "1.0.0".into(),
        git_commit: String::new(),
        key: key.map(SecretKey::public),
        built_in_source: None,
        spawner: Box::new(spawner.clone()),
        finish_delay: Duration::ZERO,
    }
}

fn opts(url: &str) -> Options {
    Options { update_url: Some(url.into()), ..Options::default() }
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap()
}

#[tokio::test]
async fn check_only_and_list() {
    let mock = Mock::new().await;
    mock.release(&[("bora", "gui 1.0.1")], Some(&key()));
    let dir = tempfile::tempdir().unwrap();
    let root = install_dir(dir.path());
    let rec = Recorder::default();
    let ctx = context(&root, Some(&key()), &rec);
    let log = UpdateLog::quiet(&root);

    let out = updater::run(&ctx, &Options { check_only: true, ..opts(&mock.url()) }, &log).await;
    assert_eq!(out.code, updater::EXIT_UPDATE_AVAILABLE);
    assert_eq!(out.stdout, "Name: Bora 1.0.1\nVersion: v1.0.1\nTimeStamp: 2026-12-28T10:00:00Z\n* better\n");
    // what the launcher reads from it
    let parsed = bora_update::check::parse(out.code, &out.stdout, "");
    assert!(matches!(parsed, bora_update::check::CheckResult::Available { ref tag, ref notes, .. } if tag == "v1.0.1" && notes == "* better\n"));

    let up_to_date = updater::run(&ctx, &Options { check_only: true, version: Some("1.0.1".into()), ..opts(&mock.url()) }, &log).await;
    assert_eq!(up_to_date.code, updater::EXIT_OK);
    let list = updater::run(&ctx, &Options { list: true, ..opts(&mock.url()) }, &log).await;
    assert_eq!(list.stdout, "Bora 1.0.1 Version: v1.0.1\nBora 1.0.0 Version: v1.0.0\n");
    // the source from bora_update.cfg
    let mut s = bora_update::settings::UpdateSettings::load(&root);
    s.set_update_url(&mock.url());
    s.save().unwrap();
    let from_cfg = updater::run(&ctx, &Options { check_only: true, ..Options::default() }, &log).await;
    assert_eq!(from_cfg.code, updater::EXIT_UPDATE_AVAILABLE);
    // a check never touches the installation nor the update log
    assert!(rec.0.lock().unwrap().is_empty());
    assert!(!markers::update_log(&root).exists());
}

#[tokio::test]
async fn no_source_no_check() {
    let dir = tempfile::tempdir().unwrap();
    let root = install_dir(dir.path());
    let rec = Recorder::default();
    let out = updater::run(&context(&root, Some(&key()), &rec), &Options { check_only: true, ..Options::default() }, &UpdateLog::quiet(&root)).await;
    assert_eq!(out.code, updater::EXIT_FAILED);
    assert!(out.error.unwrap().contains("no update source"));
}

#[tokio::test]
async fn pages_until_a_short_one() {
    let mock = Mock::new().await;
    let release = |i: usize| {
        format!(r#"{{"id": {}, "name": "r{i}", "tag_name": "0.{i}.0", "created_at": "", "draft": false, "prerelease": false, "assets": []}}"#, i + 1)
    };
    let page1: Vec<String> = (0..30).map(release).collect();
    mock.put("/repos/someone/bora/releases?per_page=30&page=1", format!("[{}]", page1.join(",")).into_bytes());
    mock.put("/repos/someone/bora/releases?per_page=30&page=2", format!("[{}]", release(40)).into_bytes());
    let dir = tempfile::tempdir().unwrap();
    let root = install_dir(dir.path());
    let rec = Recorder::default();
    let ctx = context(&root, Some(&key()), &rec);
    let out = updater::run(&ctx, &Options { list: true, ..opts(&mock.url()) }, &UpdateLog::quiet(&root)).await;
    assert_eq!(out.stdout.lines().count(), 31, "{}", out.stdout);
    let check = updater::run(&ctx, &Options { check_only: true, version: Some("0.1.0".into()), ..opts(&mock.url()) }, &UpdateLog::quiet(&root)).await;
    assert!(check.stdout.contains("Version: 0.40.0"), "{}", check.stdout);
}

#[tokio::test]
async fn portable_update_end_to_end() {
    let mock = Mock::new().await;
    mock.release(&[("bora", "gui 1.0.1"), ("bora-updater", "updater 1.0.1"), ("lib/libnew.so", "new")], Some(&key()));
    let dir = tempfile::tempdir().unwrap();
    let root = install_dir(dir.path());
    let rec = Recorder::default();
    let ctx = context(&root, Some(&key()), &rec);
    let log = UpdateLog::quiet(&root);

    // 1. the installed updater: verify, back up, unpack, hand over
    let out = updater::run(&ctx, &Options { install_version: Some("v1.0.1".into()), ..opts(&mock.url()) }, &log).await;
    assert_eq!(out.code, updater::EXIT_OK, "{:?}", out.error);
    let release = root.join(markers::RELEASE_DIR);
    let spawned = rec.0.lock().unwrap().clone();
    assert_eq!(spawned, [(release.join("bora-updater"), vec!["-d".to_owned(), root.display().to_string()])]);
    let lock = markers::Lock::read(&root.join(markers::LOCK)).unwrap();
    assert_eq!((lock.from.as_str(), lock.to.as_str(), lock.target.clone()), ("1.0.0", "v1.0.1", root.display().to_string()));
    assert_eq!(read(&root.join(markers::CHANGELOG)), "* better");
    assert_eq!(read(&root.join("backup_1.0.0/bora")), "gui 1.0.0");
    assert!(!root.join("bora").exists());
    assert!(log.path().exists() && read(log.path()).contains("Signature verified"));
    // the launcher refuses to start meanwhile (the lock)
    assert!(matches!(markers::find(&root), Some(markers::Found::Locked { .. })));

    // 2. the unpacked updater: install over the old one, relaunch
    let rec2 = Recorder::default();
    let ctx2 = Context { root: release.clone(), ..context(&root, Some(&key()), &rec2) };
    let out = updater::run(&ctx2, &Options { dir: Some(root.clone()), ..Options::default() }, &log).await;
    assert_eq!(out.code, updater::EXIT_OK);
    assert_eq!(read(&root.join("bora")), "gui 1.0.1");
    assert_eq!(read(&root.join("bora-updater")), "updater 1.0.1");
    assert_eq!(read(&root.join("lib/libnew.so")), "new");
    assert_eq!(read(&root.join("instances/demo/instance.cfg")), "name=demo\n");
    assert!(!root.join(markers::UNPACK_MARKER).exists());
    assert_eq!(rec2.0.lock().unwrap()[0].0, root.join("bora"));
    assert!(matches!(markers::find(&root), Some(markers::Found::Succeeded { .. })));
}

#[tokio::test]
async fn refuses_without_a_valid_signature() {
    let mock = Mock::new().await;
    let dir = tempfile::tempdir().unwrap();
    let root = install_dir(dir.path());
    let rec = Recorder::default();
    let install = Options { force: true, ..opts(&mock.url()) };
    let untouched = |root: &Path| {
        assert_eq!(read(&root.join("bora")), "gui 1.0.0");
        assert!(!root.join(markers::LOCK).exists());
        assert!(!root.join(markers::RELEASE_DIR).exists());
        assert!(!root.join(markers::DOWNLOAD_DIR).join(ARCHIVE).exists());
    };

    // no key built in: refused (D-047a)
    mock.release(&[("bora", "evil"), ("bora-updater", "evil")], Some(&key()));
    let out = updater::run(&context(&root, None, &rec), &install, &UpdateLog::quiet(&root)).await;
    assert_eq!(out.code, updater::EXIT_FAILED);
    assert!(out.error.unwrap().contains("no update signing key"));
    untouched(&root);

    // signed by someone else
    let other = SecretKey::from_seed([1; 32], *b"bora-key");
    mock.release(&[("bora", "evil"), ("bora-updater", "evil")], Some(&other));
    let out = updater::run(&context(&root, Some(&key()), &rec), &install, &UpdateLog::quiet(&root)).await;
    assert!(out.error.unwrap().contains("signature"));
    untouched(&root);

    // not signed at all
    mock.release(&[("bora", "evil"), ("bora-updater", "evil")], None);
    let out = updater::run(&context(&root, Some(&key()), &rec), &install, &UpdateLog::quiet(&root)).await;
    assert!(out.error.unwrap().contains("no signature"));
    untouched(&root);

    // the archive was swapped after signing
    let good = tar_gz(&[("bora", "gui 1.0.1"), ("bora-updater", "u")]);
    let sig = key().sign(&good, &format!("timestamp:1\tfile:{ARCHIVE}"));
    mock.publish(tar_gz(&[("bora", "evil 1.0.1"), ("bora-updater", "u")]), Some(sig));
    let out = updater::run(&context(&root, Some(&key()), &rec), &install, &UpdateLog::quiet(&root)).await;
    assert!(out.error.unwrap().contains("does not match"));
    untouched(&root);
    assert!(rec.0.lock().unwrap().is_empty());
}

#[tokio::test]
async fn lock_and_rollback() {
    let mock = Mock::new().await;
    let dir = tempfile::tempdir().unwrap();
    let root = install_dir(dir.path());
    let rec = Recorder::default();
    let install = Options { force: true, ..opts(&mock.url()) };

    // an earlier update left its lock: aborted (Prism asks)
    mock.release(&[("bora", "gui 1.0.1"), ("bora-updater", "u")], Some(&key()));
    markers::Lock::default().write(&root.join(markers::LOCK)).unwrap();
    let out = updater::run(&context(&root, Some(&key()), &rec), &install, &UpdateLog::quiet(&root)).await;
    assert_eq!(out.code, updater::EXIT_ABORTED);
    assert_eq!(read(&root.join("bora")), "gui 1.0.0");

    // a signed release without an updater cannot finish: the backup comes back
    mock.release(&[("bora", "gui 1.0.1")], Some(&key()));
    let out = updater::run(&context(&root, Some(&key()), &rec), &Options { ignore_lock: true, ..install }, &UpdateLog::quiet(&root)).await;
    assert_eq!(out.code, updater::EXIT_FAILED);
    assert_eq!(read(&root.join("bora")), "gui 1.0.0");
    assert_eq!(read(&root.join("bora-updater")), "updater 1.0.0");
    assert!(!root.join(markers::LOCK).exists());
    assert!(matches!(markers::find(&root), Some(markers::Found::Failed { .. })));
}

#[tokio::test]
async fn appimage_is_replaced() {
    let mock = Mock::new().await;
    let image = b"\x7fELF new appimage".to_vec();
    let name = "Bora-Linux-x86_64-1.0.1.AppImage";
    let sig = key().sign(&image, &format!("timestamp:1\tfile:{name}"));
    let assets = [asset_json(1, name, image.len(), &mock.base), asset_json(2, &format!("{name}.minisig"), sig.len(), &mock.base)];
    mock.put(&format!("/dl/{name}"), image.clone());
    mock.put(&format!("/dl/{name}.minisig"), sig.into_bytes());
    mock.put(
        "/repos/someone/bora/releases?per_page=30&page=1",
        format!(r#"[{{"id": 2, "name": "Bora 1.0.1", "tag_name": "1.0.1", "created_at": "", "draft": false, "prerelease": false, "assets": [{}]}}]"#, assets.join(",")).into_bytes(),
    );
    let dir = tempfile::tempdir().unwrap();
    let root = install_dir(dir.path());
    let data = dir.path().join("data");
    let appimage = dir.path().join("Bora.AppImage");
    std::fs::write(&appimage, "old appimage").unwrap();
    let rec = Recorder::default();
    let ctx = Context {
        data: data.clone(),
        portable: false,
        appimage: Some(appimage.clone()),
        platform: Platform { artifact: "Linux".into(), arm64: false, portable: false, appimage: true },
        ..context(&root, Some(&key()), &rec)
    };
    let out = updater::run(&ctx, &opts(&mock.url()), &UpdateLog::quiet(&data)).await;
    assert_eq!(out.code, updater::EXIT_OK, "{:?}", out.error);
    assert_eq!(std::fs::read(&appimage).unwrap(), image);
    assert_eq!(rec.0.lock().unwrap()[0].0, appimage);
    assert!(matches!(markers::find(&data), Some(markers::Found::Succeeded { .. })));
}
