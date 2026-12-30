use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;
use std::rc::Rc;

use bora_auth::{Account, AccountStore, SecretStore, StoreError};
use serde_json::{Value, json};

fn prism(scenario: &str) -> String {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/prism-12").join(scenario).join("accounts.json");
    std::fs::read_to_string(p).unwrap()
}

fn accounts(text: &str) -> Vec<Account> {
    let root: Value = serde_json::from_str(text).unwrap();
    root["accounts"].as_array().unwrap().iter().map(|a| Account::from_v3(a).unwrap()).collect()
}

#[test]
fn prism_accounts_roundtrip_byte_for_byte() {
    let text = prism("dot-minecraft/after");
    let mut list: Vec<Value> = accounts(&text).iter().map(Account::to_v3).collect();
    list[0]["active"] = true.into();
    assert_eq!(bora_qtjson::to_indented(&json!({ "formatVersion": 3, "accounts": list })), text);
}

#[derive(Clone, Default)]
struct Memory(Rc<RefCell<BTreeMap<String, String>>>);

impl SecretStore for Memory {
    fn set(&self, id: &str, secret: &str) -> Result<(), StoreError> {
        self.0.borrow_mut().insert(id.into(), secret.into());
        Ok(())
    }
    fn get(&self, id: &str) -> Result<Option<String>, StoreError> {
        Ok(self.0.borrow().get(id).cloned())
    }
    fn delete(&self, id: &str) -> Result<(), StoreError> {
        self.0.borrow_mut().remove(id);
        Ok(())
    }
}

#[test]
fn secrets_stay_out_of_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let secrets = Memory::default();
    let account = accounts(&prism("dot-minecraft/after")).remove(0);
    let mut store = AccountStore::open(dir.path(), secrets.clone()).unwrap();
    store.add(account.clone()).unwrap();
    store.add(account.clone()).unwrap(); // the same profile replaces
    assert_eq!(store.accounts().count(), 1);

    let text = std::fs::read_to_string(dir.path().join("bora-accounts.json")).unwrap();
    for t in [&account.msa.token, &account.msa.refresh_token, &account.user.token, &account.xsts.token, &account.minecraft.token] {
        assert!(!t.is_empty() && !text.contains(t.as_str()), "{t} leaked");
    }
    assert!(!dir.path().join("accounts.json").exists());

    let mut store = AccountStore::open(dir.path(), secrets.clone()).unwrap();
    assert_eq!((store.default_index(), store.find("mockplayer")), (Some(0), Some(0)));
    let back = store.unlock(0).unwrap();
    assert_eq!((&back.msa.refresh_token, &back.msa_client_id, &back.profile), (&account.msa.refresh_token, &account.msa_client_id, &account.profile));

    store.remove(0).unwrap();
    assert!(secrets.0.borrow().is_empty());
    assert_eq!(AccountStore::open(dir.path(), secrets).unwrap().accounts().count(), 0);
}

/// Needs a running keychain (Secret Service on Linux): `cargo test -p bora-auth -- --ignored`
#[tokio::test]
#[ignore]
async fn system_keychain_works_inside_tokio() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = AccountStore::open(dir.path(), bora_auth::Keychain).unwrap();
    store.check_keychain().unwrap();
    store.add(accounts(&prism("dot-minecraft/after")).remove(0)).unwrap();
    assert_eq!(store.unlock(0).unwrap().msa.refresh_token, "mock-msa-refresh-token");
    store.remove(0).unwrap();
}

/// AUTH-06: the accounts.json Prism 12.0.0 wrote in the `offline-account` oracle run
/// (an MSA account and an offline one) becomes our list, without Prism's tokens.
#[test]
fn prism_accounts_are_imported() {
    let dir = tempfile::tempdir().unwrap();
    let prism_file = prism("offline-account/after");
    std::fs::write(dir.path().join("accounts.json"), &prism_file).unwrap();
    let secrets = Memory::default();
    let mut store = AccountStore::open(dir.path(), secrets.clone()).unwrap();
    let list: Vec<&Account> = store.accounts().collect();
    assert_eq!(list.len(), 2);
    assert_eq!((list[0].type_string(), list[0].profile.name.as_str()), ("msa", "MockPlayer"));
    assert_eq!((list[1].type_string(), list[1].profile.name.as_str(), list[1].profile.id.as_str()), ("offline", "Steve", "5627dd98e6be3c21b8a8e92344183641"));
    // The offline account keeps what makes its session (`ygg` token "0", userName, clientToken).
    assert_eq!(list[1].minecraft.token, "0");
    assert_eq!(list[1].minecraft.extra["userName"], "Steve");
    assert!(!list[1].owns_minecraft());
    assert!(list[0].owns_minecraft() && list[0].msa.refresh_token.is_empty() && list[0].minecraft.token.is_empty());
    assert_eq!(list[0].msa_client_id, "c36a9fb6-4f2a-41ff-90bd-ae7cc92031eb");
    assert_eq!(store.default_index(), Some(0));
    assert_eq!(store.find("steve"), Some(1));
    assert_eq!(store.find(&store.id(1)), Some(1));
    assert_eq!(store.unlock(0).unwrap().msa.refresh_token, "", "Prism's refresh token is not taken over");
    // Only reading: nothing is written until the list changes.
    assert!(!dir.path().join("bora-accounts.json").exists());

    store.set_default(Some(1)).unwrap();
    let ours = std::fs::read_to_string(dir.path().join("bora-accounts.json")).unwrap();
    for secret in ["mock-msa-refresh-token", "mock-msa-access-token", "mock-xsts-token", "mock-minecraft-access-token"] {
        assert!(!ours.contains(secret), "{secret} copied");
    }
    assert_eq!(std::fs::read_to_string(dir.path().join("accounts.json")).unwrap(), prism_file, "Prism's file is never written");
    let store = AccountStore::open(dir.path(), secrets).unwrap();
    assert_eq!((store.accounts().count(), store.default_index()), (2, Some(1)));
    // From now on our list wins, even when it is empty.
}

/// `AccountList::loadV3` skips accounts that do not load and repeated profiles;
/// another `formatVersion` is not read.
#[test]
fn prism_import_skips_what_prism_skips() {
    let dir = tempfile::tempdir().unwrap();
    let offline = |name: &str, id: &str| json!({"type": "Offline", "ygg": {"token": "0"}, "profile": {"id": id, "name": name, "skin": {"id": "", "url": "", "variant": ""}, "capes": []}});
    let file = json!({"formatVersion": 3, "accounts": [offline("Alex", "aa"), {"type": "Mojang"}, offline("Alex2", "aa"), offline("Steve", "bb")]});
    std::fs::write(dir.path().join("accounts.json"), file.to_string()).unwrap();
    let store = AccountStore::open(dir.path(), Memory::default()).unwrap();
    let names: Vec<&str> = store.accounts().map(|a| a.profile.name.as_str()).collect();
    assert_eq!((names, store.default_index()), (vec!["Alex", "Steve"], None));

    std::fs::write(dir.path().join("accounts.json"), json!({"formatVersion": 2, "accounts": [offline("Alex", "aa")]}).to_string()).unwrap();
    assert_eq!(AccountStore::open(dir.path(), Memory::default()).unwrap().accounts().count(), 0);
}
