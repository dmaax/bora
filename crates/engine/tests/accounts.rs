//! `LaunchController::{decideAccount, decideLaunchMode, login}` over a store
//! in memory: the per-instance account (`InstanceAccountId`), the default one,
//! the demo for no account, the offline accounts imported from Prism. The
//! Microsoft side (refresh, demo for accounts without the game, profile setup)
//! is tested against mock-mcauth in `tools/mock-mcauth/tests/auth_flow.rs`.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use bora_auth::{AccountStore, SecretStore, StoreError};
use bora_config::{DynamicDefaults, Flavor, GlobalSettings, SettingsFile};
use bora_engine::account::{decide_session, offline_account};
use bora_engine::{Answer, EventSink, Player, Question, TextQuestion};
use bora_launch::LaunchMode;

#[derive(Clone, Default)]
struct Memory(Arc<Mutex<BTreeMap<String, String>>>);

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

/// Answers every question with `yes` and every name question with `name`;
/// records what was asked.
#[derive(Default)]
struct Window {
    yes: bool,
    name: Option<String>,
    asked: Mutex<Vec<String>>,
}

impl EventSink for Window {
    fn launcher_line(&self, _: String) {}
    fn game_line(&self, _: &str, _: bora_api::LogLine) {}
    fn crashed(&self, _: &str) {}
    fn ask(&self, q: Question) -> tokio::sync::oneshot::Receiver<Answer> {
        self.asked.lock().unwrap().push(format!("{}: {}", q.title, q.text));
        let (tx, rx) = tokio::sync::oneshot::channel();
        let _ = tx.send(Answer { yes: self.yes, checked: false });
        rx
    }
    fn ask_text(&self, q: TextQuestion) -> tokio::sync::oneshot::Receiver<Option<String>> {
        self.asked.lock().unwrap().push(format!("{}: {} [{}]", q.title, q.message, q.text));
        let (tx, rx) = tokio::sync::oneshot::channel();
        let _ = tx.send(self.name.clone());
        rx
    }
}

fn global(dir: &Path) -> GlobalSettings {
    let defaults = DynamicDefaults { console_font: String::new(), console_font_size: 11, max_mem_alloc: 4096, downloads_dir: String::new(), auto_java: false, jvisualvm_path: String::new() };
    GlobalSettings::new(SettingsFile::load(&dir.join("prismlauncher.cfg"), Flavor::Unix).unwrap(), defaults)
}

async fn session(dir: &Path, secrets: &Memory, player: Player, instance_account: &str, w: &Window) -> anyhow::Result<bora_launch::AuthSession> {
    let mut g = global(dir);
    let no_flow = |_: &GlobalSettings| -> anyhow::Result<Option<bora_auth::AuthFlow>> { panic!("no Microsoft account is used") };
    decide_session(&player, instance_account, false, dir, &mut g, &no_flow, secrets.clone(), w, "inst").await
}

/// AUTH-08: the instance's account (`InstanceAccountId` = profile id) wins over
/// the default; a chosen account over both. Offline accounts get Prism's
/// offline session (oracle scenario `offline-account`: `token:0:<id>`, user
/// type `offline`, online mode).
#[tokio::test]
async fn instance_account_then_default() {
    let dir = tempfile::tempdir().unwrap();
    let secrets = Memory::default();
    let mut store = AccountStore::open(dir.path(), secrets.clone()).unwrap();
    store.add(offline_account("Alex")).unwrap();
    store.add(offline_account("Steve")).unwrap();
    assert_eq!(store.default_index(), Some(0));
    let steve = store.accounts().nth(1).unwrap().profile.id.clone();
    assert_eq!(steve, "5627dd98e6be3c21b8a8e92344183641", "createOffline: uuidFromUsername");
    let w = Window::default();

    let s = session(dir.path(), &secrets, Player::Account(None), "", &w).await.unwrap();
    assert_eq!(s.player_name, "Alex");
    let s = session(dir.path(), &secrets, Player::Account(None), &steve, &w).await.unwrap();
    assert_eq!((s.player_name.as_str(), s.session.as_str(), s.user_type.as_str(), s.launch_mode), ("Steve", "token:0:5627dd98e6be3c21b8a8e92344183641", "offline", LaunchMode::Normal));
    // An instance account that no longer exists falls back to the default.
    let s = session(dir.path(), &secrets, Player::Account(None), "gone", &w).await.unwrap();
    assert_eq!(s.player_name, "Alex");
    let s = session(dir.path(), &secrets, Player::Account(Some("steve".into())), "", &w).await.unwrap();
    assert_eq!(s.player_name, "Steve");
    assert!(w.asked.lock().unwrap().is_empty());
}

/// AUTH-11: no account to use → "Play demo?" (`askPlayDemo`), then the name
/// (`askOfflineName`, "Player" or `LastOfflinePlayerName`) → `MakeDemo`.
#[tokio::test]
async fn no_account_plays_the_demo() {
    let dir = tempfile::tempdir().unwrap();
    let secrets = Memory::default();
    let w = Window { yes: true, name: Some("Demo_1".into()), ..Window::default() };
    let s = session(dir.path(), &secrets, Player::Account(None), "", &w).await.unwrap();
    assert_eq!(s.launch_mode, LaunchMode::Demo);
    assert_eq!((s.player_name.as_str(), s.session.as_str(), s.access_token.as_str(), s.user_type.as_str()), ("Demo_1", "-", "0", ""));
    assert_eq!(s.uuid, bora_launch::session::offline_uuid("Demo_1"));
    assert_eq!(
        *w.asked.lock().unwrap(),
        [
            "Play demo?: No account was selected for launch.\n\nDo you want to play the demo?",
            "Player name: Choose your demo mode player name [Player]",
        ]
    );
    // askOfflineName stores the name and offers it next time.
    assert_eq!(global(dir.path()).get("LastOfflinePlayerName").unwrap().to_qstring(), "Demo_1");
    let w = Window { yes: true, name: Some("Other".into()), ..Window::default() };
    let s = session(dir.path(), &secrets, Player::Demo, "", &w).await.unwrap();
    assert_eq!((s.player_name.as_str(), s.launch_mode), ("Other", LaunchMode::Demo));
    // "Launch Demo" asks only for the name.
    assert_eq!(*w.asked.lock().unwrap(), ["Player name: Choose your demo mode player name [Demo_1]"]);

    // Declined, or the name dialog cancelled: "No account selected for launch".
    let w = Window { yes: false, name: Some("x".into()), ..Window::default() };
    let e = session(dir.path(), &secrets, Player::Account(None), "", &w).await.unwrap_err();
    assert_eq!(e.to_string(), "No account selected for launch");
    let w = Window { yes: true, name: None, ..Window::default() };
    let e = session(dir.path(), &secrets, Player::Demo, "", &w).await.unwrap_err();
    assert_eq!(e.to_string(), "No account selected for launch");
}

/// D-050a: the offline player name (no account) still plays the full game.
#[tokio::test]
async fn offline_player_is_no_demo() {
    let dir = tempfile::tempdir().unwrap();
    let w = Window::default();
    let s = session(dir.path(), &Memory::default(), Player::Offline("Steve".into()), "", &w).await.unwrap();
    assert_eq!((s.launch_mode, s.session.as_str()), (LaunchMode::Normal, "token:0:5627dd98e6be3c21b8a8e92344183641"));
}

/// AUTH-06 + AUTH-08 against the oracle: scenario `instance-account` (Prism's
/// accounts.json with MockPlayer as the default and the offline Steve, the
/// instance's `InstanceAccountId` = Steve, no `--profile`). Imported here, the
/// same account plays with the session line Prism wrote.
#[tokio::test]
async fn instance_account_matches_prism() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/prism-12/instance-account");
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(fixture.join("before/accounts.json"), dir.path().join("accounts.json")).unwrap();
    let cfg = std::fs::read_to_string(fixture.join("before/instances/inst/instance.cfg")).unwrap();
    let id = cfg.lines().find_map(|l| l.strip_prefix("InstanceAccountId=")).unwrap();
    let s = session(dir.path(), &Memory::default(), Player::Account(None), id, &Window::default()).await.unwrap();

    let launch: serde_json::Value = serde_json::from_slice(&std::fs::read(fixture.join("launch.json")).unwrap()).unwrap();
    let script = launch["launches"][0]["stdin"].as_str().unwrap();
    assert!(script.lines().any(|l| l == format!("userName {}", s.player_name)), "{script}");
    assert!(script.lines().any(|l| l == format!("sessionId {}", s.session)), "{script}");
    assert_eq!(s.launch_mode, LaunchMode::Normal);
}
