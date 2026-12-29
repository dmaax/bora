//! `bora-auth` against the mock services. Expectations come from the real Prism
//! 12.0.0 run recorded in `tests/fixtures/prism-12/dot-minecraft`.

use std::io::{BufRead, BufReader};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use base64::prelude::{BASE64_STANDARD, Engine as _};
use bora_auth::{Account, AccountStore, AuthFlow, Failure, SecretStore, StoreError};
use bora_engine::account::account_session;
use bora_launch::LaunchMode;
use serde_json::{Value, json};

const HOSTS: [&str; 5] =
    ["login.microsoftonline.com", "user.auth.xboxlive.com", "xsts.auth.xboxlive.com", "api.minecraftservices.com", "textures.minecraft.net"];

fn fixture(name: &str) -> Value {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/prism-12/dot-minecraft").join(name);
    serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap()
}

fn prism_account() -> Value {
    let mut a = fixture("after/accounts.json")["accounts"][0].take();
    a.as_object_mut().unwrap().remove("active");
    a
}

struct Mock {
    process: Child,
    dir: tempfile::TempDir,
    flow: AuthFlow,
}

impl Drop for Mock {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl Mock {
    fn start(args: &[&str]) -> Mock {
        let dir = tempfile::tempdir().unwrap();
        let file = |n: &str| -> PathBuf { dir.path().join(n) };
        let skin = prism_account()["profile"]["skin"]["data"].as_str().unwrap().to_owned();
        std::fs::write(file("skin.png"), BASE64_STANDARD.decode(skin).unwrap()).unwrap();
        let mut process = Command::new(env!("CARGO_BIN_EXE_mock-mcauth"))
            .args(["--listen", "127.0.0.1:0"])
            .arg("--ca-out")
            .arg(file("ca.pem"))
            .arg("--log")
            .arg(file("log"))
            .arg("--texture")
            .arg(file("skin.png"))
            .args(args)
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(process.stderr.take().unwrap()).read_line(&mut line).unwrap();
        let addr: SocketAddr = line.split_whitespace().nth(3).unwrap().parse().unwrap();
        let ca = reqwest::Certificate::from_pem(&std::fs::read(file("ca.pem")).unwrap()).unwrap();
        // Only the mock's CA is trusted, so a request can never reach the real services.
        let mut client = reqwest::Client::builder().no_proxy().tls_built_in_root_certs(false).add_root_certificate(ca);
        for h in HOSTS {
            client = client.resolve(h, addr);
        }
        let client_id = prism_account()["msa-client-id"].as_str().unwrap().to_owned();
        let flow = AuthFlow { client: client.build().unwrap(), client_id, user_agent: "test".into(), timeout: Duration::from_secs(10) };
        Mock { process, dir, flow }
    }

    /// The requests in the shape of `capture.py`'s `auth-requests.json`.
    fn requests(&self) -> Vec<Value> {
        let log = std::fs::read_to_string(self.dir.path().join("log")).unwrap();
        log.lines()
            .map(|l| {
                let r: Value = serde_json::from_str(l).unwrap();
                json!({
                    "method": r["method"], "host": r["host"], "path": r["path"].as_str().unwrap().split('?').next().unwrap(),
                    "headers": r["headers"], "body": r["body"], "status": r["status"],
                })
            })
            .collect()
    }
}

/// Header names are case-insensitive, `Accept: */*` is the HTTP client's default,
/// and JSON bodies are compared by value.
fn normalize(mut r: Value) -> Value {
    let mut headers: Vec<(String, String)> = r["headers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| (h[0].as_str().unwrap().to_lowercase(), h[1].as_str().unwrap().to_owned()))
        .filter(|(k, v)| ["content-type", "accept", "x-xbl-contract-version", "authorization"].contains(&k.as_str()) && v != "*/*")
        .collect();
    headers.sort();
    r["headers"] = json!(headers);
    if let Ok(body) = serde_json::from_str::<Value>(r["body"].as_str().unwrap()) {
        r["body"] = body;
    }
    r
}

/// Timestamps depend on when the run happened: keep only the lifetimes.
fn lifetimes(mut account: Value) -> Value {
    for t in ["msa", "utoken", "xrp-mc", "ygg"] {
        let life = account[t]["exp"].as_i64().unwrap() - account[t]["iat"].as_i64().unwrap();
        account[t]["iat"] = 0.into();
        account[t]["exp"] = life.into();
    }
    account
}

fn stale(mock: &Mock, refresh_token: &str) -> Account {
    let mut a = Account { msa_client_id: mock.flow.client_id.clone(), ..Account::default() };
    a.msa.refresh_token = refresh_token.into();
    a
}

#[tokio::test]
async fn refresh_sends_and_stores_what_prism_does() {
    let mock = Mock::start(&[]);
    let mut account = stale(&mock, "mock-refresh");
    let mut saved = String::new();
    mock.flow.refresh(&mut account, |a| saved = a.msa.refresh_token.clone()).await.unwrap();
    assert_eq!(saved, "mock-msa-refresh-token");
    assert_eq!(lifetimes(account.to_v3()), lifetimes(prism_account()));

    let ours: Vec<Value> = mock.requests().into_iter().filter(|r| r["host"] != "textures.minecraft.net").map(normalize).collect();
    let prism: Vec<Value> = fixture("auth-requests.json").as_array().unwrap().iter().cloned().map(normalize).collect();
    assert_eq!(ours, prism);
}

#[tokio::test]
async fn device_code_login_waits_for_the_user() {
    let mock = Mock::start(&["--pending", "1"]);
    let mut codes = Vec::new();
    let account = mock.flow.login(|c| codes.push(c)).await.unwrap();
    assert_eq!(codes.len(), 1);
    assert_eq!((codes[0].code.as_str(), codes[0].url.as_str()), ("MOCKCODE", "https://www.microsoft.com/link"));
    assert_eq!(lifetimes(account.to_v3()), lifetimes(prism_account()));
    let polls = mock.requests().iter().filter(|r| r["path"] == "/consumers/oauth2/v2.0/token").count();
    assert_eq!(polls, 2);
}

#[tokio::test]
async fn failures_map_to_account_states() {
    let mock = Mock::start(&["--xerr", "2148916238"]);
    let e = mock.flow.refresh(&mut stale(&mock, "ok"), |_| {}).await.unwrap_err();
    assert_eq!(e.failure, Failure::Soft);
    assert!(e.message.contains("underaged"), "{e}");

    // An expired session forgets its token.
    let mut account = stale(&mock, "expired");
    let mut saved = None;
    let e = mock.flow.refresh(&mut account, |a| saved = Some(a.msa.refresh_token.clone())).await.unwrap_err();
    assert_eq!((e.failure, saved.as_deref()), (Failure::Hard, Some("")));

    // Accounts of another client ID (e.g. Prism's) are refused without any request.
    let before = mock.requests().len();
    let mut other = stale(&mock, "ok");
    other.msa_client_id = "other".into();
    assert_eq!(mock.flow.refresh(&mut other, |_| {}).await.unwrap_err().failure, Failure::Disabled);
    assert_eq!(mock.flow.refresh(&mut stale(&mock, ""), |_| {}).await.unwrap_err().failure, Failure::Disabled);
    assert_eq!(mock.requests().len(), before);
}

#[tokio::test]
async fn accounts_without_game_or_profile() {
    let mock = Mock::start(&["--no-ownership", "--no-profile"]);
    let mut account = stale(&mock, "ok");
    mock.flow.refresh(&mut account, |_| {}).await.unwrap();
    assert!(!account.owns_minecraft() && !account.has_profile());
}

#[tokio::test]
async fn unreachable_servers_mean_offline() {
    let mut mock = Mock::start(&[]);
    mock.process.kill().unwrap();
    mock.process.wait().unwrap();
    let mut account = stale(&mock, "ok");
    let e = mock.flow.refresh(&mut account, |_| panic!("nothing to save")).await.unwrap_err();
    assert_eq!((e.failure, account.msa.refresh_token.as_str()), (Failure::Offline, "ok"));
    assert!(!e.message.contains("http"), "{e}");
}

#[derive(Clone, Default)]
struct Memory(std::sync::Arc<std::sync::Mutex<std::collections::BTreeMap<String, String>>>);

impl SecretStore for Memory {
    fn set(&self, id: &str, secret: &str) -> Result<(), StoreError> {
        self.0.lock().unwrap().insert(id.into(), secret.into());
        Ok(())
    }
    fn get(&self, id: &str) -> Result<Option<String>, StoreError> {
        Ok(self.0.lock().unwrap().get(id).cloned())
    }
    fn delete(&self, id: &str) -> Result<(), StoreError> {
        self.0.lock().unwrap().remove(id);
        Ok(())
    }
}

#[tokio::test]
async fn launch_session_online_then_offline() {
    let mut mock = Mock::start(&[]);
    let secrets = Memory::default();
    let mut store = AccountStore::open(mock.dir.path(), secrets.clone()).unwrap();
    store.add(mock.flow.login(|_| {}).await.unwrap()).unwrap();

    let s = account_session(&mut store, 0, Some(&mock.flow)).await.unwrap();
    // The session line of the launch script the real Prism wrote for this account.
    let script = fixture("launch.json")["launches"][0]["stdin"].as_str().unwrap().to_owned();
    assert!(script.lines().any(|l| l == format!("sessionId {}", s.session)), "{}\n{script}", s.session);
    assert_eq!((s.player_name.as_str(), s.user_type.as_str(), s.launch_mode), ("MockPlayer", "msa", LaunchMode::Normal));

    // Auth servers gone: the game still starts, offline and without a token.
    mock.process.kill().unwrap();
    mock.process.wait().unwrap();
    let s = account_session(&mut store, 0, Some(&mock.flow)).await.unwrap();
    assert_eq!((s.access_token.as_str(), s.player_name.as_str(), s.launch_mode), ("0", "MockPlayer", LaunchMode::Offline));
    assert_eq!(secrets.0.lock().unwrap().values().collect::<Vec<_>>(), ["mock-msa-refresh-token"]);
}

#[tokio::test]
async fn launch_needs_a_valid_session_and_the_game() {
    let mock = Mock::start(&["--no-ownership"]);
    let mut store = AccountStore::open(mock.dir.path(), Memory::default()).unwrap();
    store.add(stale(&mock, "ok")).unwrap();
    store.add(stale(&mock, "expired")).unwrap();
    let e = account_session(&mut store, 0, Some(&mock.flow)).await.unwrap_err();
    assert!(e.to_string().contains("does not own"), "{e}");
    let e = account_session(&mut store, 1, Some(&mock.flow)).await.unwrap_err();
    assert!(e.to_string().contains("Log in again"), "{e}");
    assert_eq!(store.unlock(1).unwrap().msa.refresh_token, "");
}
