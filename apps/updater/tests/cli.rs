//! The real `bora-updater` binary against a local mock releases API.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Serves `body` for every request, `requests` times.
fn serve(body: String, requests: usize) -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    std::thread::spawn(move || {
        for _ in 0..requests {
            let Ok((mut s, _)) = l.accept() else { return };
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut line = String::new();
            while r.read_line(&mut line).is_ok_and(|n| n > 0) {
                if line == "\r\n" {
                    break;
                }
                line.clear();
            }
            let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            let _ = s.flush();
            let _ = s.shutdown(std::net::Shutdown::Write);
            let _ = r.read_to_end(&mut Vec::new());
        }
    });
    format!("http://{addr}/repos/someone/bora/releases")
}

/// The updater copied into a portable installation with a launcher next to it.
fn installation(dir: &Path) -> PathBuf {
    let root = dir.join("Bora");
    std::fs::create_dir_all(&root).unwrap();
    let exe = root.join(bora_name("bora-updater"));
    std::fs::copy(env!("CARGO_BIN_EXE_bora-updater"), &exe).unwrap();
    std::fs::write(root.join(bora_name("bora")), "launcher").unwrap();
    std::fs::write(root.join("portable.txt"), "").unwrap();
    exe
}

fn bora_name(n: &str) -> String {
    if cfg!(windows) { format!("{n}.exe") } else { n.to_owned() }
}

const RELEASES: &str = r#"[{"id": 9, "name": "Bora 99.0.0", "tag_name": "v99.0.0", "created_at": "2026-12-28T10:00:00Z",
  "draft": false, "prerelease": false, "body": "notes", "assets": []}]"#;

#[test]
fn check_only_and_install_refused() {
    let dir = tempfile::tempdir().unwrap();
    let exe = installation(dir.path());
    let url = serve(RELEASES.into(), 2);
    let out = Command::new(&exe).args(["--check-only", "--update-url", &url]).output().unwrap();
    assert_eq!(out.status.code(), Some(100), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "Name: Bora 99.0.0\nVersion: v99.0.0\nTimeStamp: 2026-12-28T10:00:00Z\nnotes\n");
    // portable: the data dir is the root, where the logs go
    assert!(exe.parent().unwrap().join("logs/BoraUpdater-CheckOnly-0.log").exists());

    // this build has no signing key: nothing is installed
    let out = Command::new(&exe).args(["--update-url", &url]).output().unwrap();
    if option_env!("BORA_UPDATE_PUBKEY").is_none() {
        assert_eq!(out.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&out.stderr).contains("no update signing key"), "{}", String::from_utf8_lossy(&out.stderr));
    }
    assert_eq!(std::fs::read_to_string(exe.parent().unwrap().join(bora_name("bora"))).unwrap(), "launcher");
}

#[test]
fn command_line() {
    let dir = tempfile::tempdir().unwrap();
    let exe = installation(dir.path());
    let help = Command::new(&exe).arg("--help").output().unwrap();
    assert!(String::from_utf8_lossy(&help.stdout).contains("--check-only"));
    let bad = Command::new(&exe).arg("--bogus").output().unwrap();
    assert_eq!(bad.status.code(), Some(1));
    // not an installation: no launcher next to the updater
    std::fs::remove_file(exe.parent().unwrap().join(bora_name("bora"))).unwrap();
    let out = Command::new(&exe).args(["--check-only", "--update-url", "someone/bora"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("can not find the main executable"));
    // plain http to another machine is refused before any request
    std::fs::write(exe.parent().unwrap().join(bora_name("bora")), "launcher").unwrap();
    let out = Command::new(&exe).args(["--check-only", "--update-url", "http://example.org/releases"]).output().unwrap();
    assert!(String::from_utf8_lossy(&out.stderr).contains("not an https URL"));
}
