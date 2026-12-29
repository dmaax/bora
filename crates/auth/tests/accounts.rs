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
