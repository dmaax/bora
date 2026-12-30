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

/// Answers questions with Yes and name questions from a list; records them.
#[derive(Default)]
struct Window {
    names: std::sync::Mutex<Vec<String>>,
    asked: std::sync::Mutex<Vec<String>>,
}

impl bora_engine::EventSink for Window {
    fn launcher_line(&self, _: String) {}
    fn game_line(&self, _: &str, _: bora_api::LogLine) {}
    fn crashed(&self, _: &str) {}
    fn ask(&self, q: bora_engine::Question) -> tokio::sync::oneshot::Receiver<bora_engine::Answer> {
        self.asked.lock().unwrap().push(format!("{}: {}", q.title, q.text));
        let (tx, rx) = tokio::sync::oneshot::channel();
        let _ = tx.send(bora_engine::Answer { yes: true, checked: false });
        rx
    }
    fn ask_text(&self, q: bora_engine::TextQuestion) -> tokio::sync::oneshot::Receiver<Option<String>> {
        self.asked.lock().unwrap().push(format!("{}: {}", q.title, q.message));
        let (tx, rx) = tokio::sync::oneshot::channel();
        let mut names = self.names.lock().unwrap();
        let _ = tx.send((!names.is_empty()).then(|| names.remove(0)));
        rx
    }
}

fn global(dir: &Path) -> bora_config::GlobalSettings {
    let defaults = bora_config::DynamicDefaults { console_font: String::new(), console_font_size: 11, max_mem_alloc: 4096, downloads_dir: String::new(), auto_java: false, jvisualvm_path: String::new() };
    bora_config::GlobalSettings::new(bora_config::SettingsFile::load(&dir.join("prismlauncher.cfg"), bora_config::Flavor::Unix).unwrap(), defaults)
}

async fn decide(mock: &Mock, secrets: &Memory, w: &Window) -> anyhow::Result<bora_launch::AuthSession> {
    let flow = mock.flow.clone();
    let flow = move |_: &bora_config::GlobalSettings| -> anyhow::Result<Option<AuthFlow>> { Ok(Some(flow.clone())) };
    let mut g = global(mock.dir.path());
    bora_engine::account::decide_session(&bora_engine::Player::Account(None), "", false, mock.dir.path(), &mut g, &flow, secrets.clone(), w, "inst").await
}

/// AUTH-11: `decideLaunchMode` makes an account that does not own the game a
/// demo without refreshing it; the session is `MakeDemo`'s.
#[tokio::test]
async fn account_without_the_game_plays_the_demo() {
    let mock = Mock::start(&["--no-ownership"]);
    let secrets = Memory::default();
    let mut store = AccountStore::open(mock.dir.path(), secrets.clone()).unwrap();
    store.add(mock.flow.login(|_| {}).await.unwrap()).unwrap();
    assert!(!store.accounts().next().unwrap().owns_minecraft());
    let before = mock.requests().len();
    let w = Window { names: std::sync::Mutex::new(vec!["Visitor".into()]), ..Window::default() };
    let s = decide(&mock, &secrets, &w).await.unwrap();
    assert_eq!((s.launch_mode, s.player_name.as_str(), s.user_type.as_str(), s.session.as_str()), (LaunchMode::Demo, "Visitor", "", "-"));
    assert_eq!(
        *w.asked.lock().unwrap(),
        [
            "Play demo?: This account does not own Minecraft.\nYou need to purchase the game first to play the full version.\n\nDo you want to play the demo?",
            "Player name: Choose your demo mode player name",
        ]
    );
    assert_eq!(mock.requests().len(), before, "no refresh for an account without the game");
}

/// AUTH-09: name check and profile creation as `ProfileSetupDialog` sends them,
/// the mock answering in the shapes its parser reads.
#[tokio::test]
async fn profile_setup() {
    let mock = Mock::start(&["--no-profile"]);
    let secrets = Memory::default();
    let mut store = AccountStore::open(mock.dir.path(), secrets.clone()).unwrap();
    let index = store.add(mock.flow.login(|_| {}).await.unwrap()).unwrap();
    assert!(!store.accounts().next().unwrap().has_profile());
    let id = store.id(index);
    let mut online = bora_engine::account::Online::with_flow(mock.dir.path(), &id, mock.flow.clone(), secrets.clone()).await.unwrap();

    use bora_engine::account::NameStatus;
    assert_eq!(online.name_status("ab").await, NameStatus::Error("Name is too short - must be between 3 and 16 characters long.".into()));
    assert_eq!(online.name_status("mockplayer").await, NameStatus::Exists("Minecraft profile with name mockplayer already exists.".into()));
    assert_eq!(online.name_status("NotAllowedName").await, NameStatus::Exists("The name NotAllowedName is not allowed.".into()));
    assert_eq!(online.name_status("Fresh_Name").await, NameStatus::Available);
    let e = online.create_profile("MockPlayer").await.unwrap_err();
    assert_eq!(e.to_string(), "The server responded with the following error:\n\nHTTP Status: 403\nPath: /minecraft/profile\nError: FORBIDDEN\nMessage: Cannot create profile\n");
    online.create_profile("Fresh_Name").await.unwrap();
    assert_eq!(online.account().profile.name, "Fresh_Name");
    // stored, and found by its new name
    let store = AccountStore::open(mock.dir.path(), secrets.clone()).unwrap();
    assert_eq!(store.find("fresh_name"), Some(index));

    let requests = mock.requests();
    let check = requests.iter().find(|r| r["path"] == "/minecraft/profile/name/Fresh_Name/available").unwrap();
    let create = requests.iter().rfind(|r| r["method"] == "POST" && r["path"] == "/minecraft/profile").unwrap();
    let headers = |r: &Value| normalize(r.clone())["headers"].clone();
    let expected = json!([["accept", "application/json"], ["authorization", "Bearer mock-minecraft-access-token"], ["content-type", "application/json"]]);
    assert_eq!((check["method"].as_str(), headers(check)), (Some("GET"), expected.clone()));
    assert_eq!((create["body"].as_str(), headers(create)), (Some(r#"{"profileName":"Fresh_Name"}"#), expected));
}

/// ProfileSetupDialog at launch: an online account without a profile asks for
/// a name until one can be created, then plays with it.
#[tokio::test]
async fn launch_sets_up_the_profile() {
    let mock = Mock::start(&["--no-profile"]);
    let secrets = Memory::default();
    let mut store = AccountStore::open(mock.dir.path(), secrets.clone()).unwrap();
    store.add(mock.flow.login(|_| {}).await.unwrap()).unwrap();
    let w = Window { names: std::sync::Mutex::new(vec!["MockPlayer".into(), "Fresh".into()]), ..Window::default() };
    let s = decide(&mock, &secrets, &w).await.unwrap();
    assert_eq!((s.player_name.as_str(), s.launch_mode), ("Fresh", LaunchMode::Normal));
    let asked = w.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[1], "Profile setup: Minecraft profile with name MockPlayer already exists.");

    // Cancelled: no launch.
    let mock = Mock::start(&["--no-profile"]);
    let mut store = AccountStore::open(mock.dir.path(), secrets.clone()).unwrap();
    store.add(mock.flow.login(|_| {}).await.unwrap()).unwrap();
    let e = decide(&mock, &secrets, &Window::default()).await.unwrap_err();
    assert_eq!(e.to_string(), "The profile setup was cancelled.");
}

/// AUTH-10: `SkinManageDialog::accept` (upload, then the cape when it changed,
/// then a refresh), hiding the cape and resetting the skin.
#[tokio::test]
async fn skins_and_capes() {
    let mock = Mock::start(&["--cape", "migrator:Migrator", "--cape", "pan:Pan"]);
    let secrets = Memory::default();
    let mut store = AccountStore::open(mock.dir.path(), secrets.clone()).unwrap();
    let index = store.add(mock.flow.login(|_| {}).await.unwrap()).unwrap();
    let id = store.id(index);
    let mut online = bora_engine::account::Online::with_flow(mock.dir.path(), &id, mock.flow.clone(), secrets.clone()).await.unwrap();
    let capes: Vec<(&str, &str)> = online.account().profile.capes.values().map(|c| (c.id.as_str(), c.alias.as_str())).collect();
    assert_eq!(capes, [("migrator", "Migrator"), ("pan", "Pan")]);

    // The local skins folder starts with the account's skin (SkinList::update).
    let skins_dir = mock.dir.path().join("skins");
    let list = bora_engine::skins::SkinList::load(&skins_dir, online.account()).unwrap();
    assert_eq!(list.skins.iter().map(|s| s.name()).collect::<Vec<_>>(), ["MockPlayer"]);
    let capes = online.capes(&skins_dir).await;
    assert!(capes.iter().all(|c| c.2.is_some()), "cape images downloaded: {capes:?}");

    let skin = mock.dir.path().join("skin.png");
    let before = mock.requests().len();
    online.upload_skin(&skin, "SLIM", "migrator").await.unwrap();
    assert_eq!((online.account().profile.skin.variant.as_str(), online.account().profile.current_cape.as_str()), ("SLIM", "migrator"));
    assert!(online.account().profile.skin.url.contains("mock-upload"));
    let new: Vec<Value> = mock.requests()[before..].to_vec();
    let upload = &new[0];
    assert_eq!((upload["method"].as_str(), upload["path"].as_str()), (Some("POST"), Some("/minecraft/profile/skins")));
    let content_type = upload["headers"].as_array().unwrap().iter().find(|h| h[0].as_str().unwrap().eq_ignore_ascii_case("content-type")).unwrap()[1].as_str().unwrap().to_owned();
    assert!(content_type.starts_with("multipart/form-data; boundary="), "{content_type}");
    let body = upload["body"].as_str().unwrap();
    assert!(body.contains("name=\"file\"; filename=\"skin.png\"") && body.contains("name=\"variant\"\r\n\r\nSLIM\r\n"), "{body}");
    assert_eq!((new[1]["method"].as_str(), new[1]["path"].as_str(), new[1]["body"].as_str()), (Some("PUT"), Some("/minecraft/profile/capes/active"), Some(r#"{"capeId":"migrator"}"#)));
    assert_eq!(new[2]["path"], "/consumers/oauth2/v2.0/token", "then the account is refreshed");

    // The same cape again: no cape request.
    let before = mock.requests().len();
    online.upload_skin(&skin, "CLASSIC", "migrator").await.unwrap();
    assert!(mock.requests()[before..].iter().all(|r| r["path"] != "/minecraft/profile/capes/active"));

    online.set_cape("").await.unwrap();
    assert_eq!(online.account().profile.current_cape, "");
    online.reset_skin().await.unwrap();
    assert_eq!((online.account().profile.skin.id.as_str(), online.account().profile.skin.variant.as_str()), ("mock-skin", "CLASSIC"));
    let methods: Vec<(String, String)> = mock.requests().iter().filter(|r| r["method"] == "DELETE").map(|r| (r["method"].as_str().unwrap().into(), r["path"].as_str().unwrap().into())).collect();
    assert_eq!(methods, [("DELETE".into(), "/minecraft/profile/capes/active".into()), ("DELETE".into(), "/minecraft/profile/skins/active".into())]);
    // The stored account follows.
    assert_eq!(AccountStore::open(mock.dir.path(), secrets).unwrap().accounts().next().unwrap().profile.skin.id, "mock-skin");
}
