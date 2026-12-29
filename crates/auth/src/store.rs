//! Our account list: `bora-accounts.json`, in Prism's accounts.json v3 schema. The
//! only secret kept is the Microsoft refresh token, in the OS keychain; the file
//! holds `{"keyring": "<entry id>"}` in its place (D-008, D-016).
//! Prism's own `accounts.json` is never written.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::data::{Account, AccountType, Token};

pub const FILE_NAME: &str = "bora-accounts.json";
const SERVICE: &str = "bora"; // product name, D-012

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{FILE_NAME} is not a valid account list")]
    Invalid,
    #[error("the system keychain is not available: {0}")]
    Keychain(String),
}

pub trait SecretStore {
    fn set(&self, id: &str, secret: &str) -> Result<(), StoreError>;
    /// `None` when there is no such entry.
    fn get(&self, id: &str) -> Result<Option<String>, StoreError>;
    fn delete(&self, id: &str) -> Result<(), StoreError>;
}

/// Keychain Services, Windows Credential Manager or the Secret Service.
pub struct Keychain;

/// The Secret Service client blocks on its own executor, which must not happen on
/// a tokio worker: every call gets a plain thread.
fn entry<T: Send>(id: &str, f: impl FnOnce(keyring::Entry) -> keyring::Result<T> + Send) -> Result<Option<T>, StoreError> {
    let run = || {
        if let Err(e) = keyring::Entry::store_status() {
            return Err(StoreError::Keychain(e.to_string()));
        }
        match keyring::Entry::new(SERVICE, id).and_then(f) {
            Ok(v) => Ok(Some(v)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(StoreError::Keychain(e.to_string())),
        }
    };
    std::thread::scope(|s| s.spawn(run).join()).unwrap_or_else(|_| Err(StoreError::Keychain("the keychain client failed".into())))
}

impl SecretStore for Keychain {
    fn set(&self, id: &str, secret: &str) -> Result<(), StoreError> {
        // Bytes, not a password: Windows stores those as UTF-16, halving its size limit.
        entry(id, |e| e.set_secret(secret.as_bytes())).map(drop)
    }
    fn get(&self, id: &str) -> Result<Option<String>, StoreError> {
        Ok(entry(id, |e| e.get_secret())?.and_then(|b| String::from_utf8(b).ok()))
    }
    fn delete(&self, id: &str) -> Result<(), StoreError> {
        entry(id, |e| e.delete_credential()).map(drop)
    }
}

struct Item {
    account: Account,
    /// Keychain entry id.
    key: String,
}

pub struct AccountStore<S = Keychain> {
    path: PathBuf,
    secrets: S,
    items: Vec<Item>,
    default: Option<usize>,
}

fn new_key() -> Result<String, StoreError> {
    bora_config::create_instance_uuid().map_err(|e| StoreError::Io(std::io::Error::other(e.to_string())))
}

impl<S: SecretStore> AccountStore<S> {
    /// Does not touch the keychain: secrets are read by [`Self::unlock`].
    pub fn open(data_dir: &Path, secrets: S) -> Result<Self, StoreError> {
        let mut s = AccountStore { path: data_dir.join(FILE_NAME), secrets, items: Vec::new(), default: None };
        let bytes = match std::fs::read(&s.path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(s),
            Err(e) => return Err(e.into()),
        };
        let root: Value = serde_json::from_slice(&bytes).map_err(|_| StoreError::Invalid)?;
        if root.get("formatVersion").and_then(Value::as_i64) != Some(3) {
            return Err(StoreError::Invalid);
        }
        for v in root.get("accounts").and_then(Value::as_array).ok_or(StoreError::Invalid)? {
            let account = Account::from_v3(v).ok_or(StoreError::Invalid)?;
            let key = match v.pointer("/msa/refresh_token/keyring").and_then(Value::as_str) {
                Some(k) => k.to_owned(),
                None => new_key()?,
            };
            if v.get("active").and_then(Value::as_bool) == Some(true) {
                s.default = Some(s.items.len());
            }
            s.items.push(Item { account, key });
        }
        Ok(s)
    }

    /// Fails when secrets cannot be stored; checked before asking the user to log in.
    pub fn check_keychain(&self) -> Result<(), StoreError> {
        let key = new_key()?;
        self.secrets.set(&key, "test")?;
        self.secrets.delete(&key)
    }

    pub fn accounts(&self) -> impl Iterator<Item = &Account> {
        self.items.iter().map(|i| &i.account)
    }

    pub fn default_index(&self) -> Option<usize> {
        self.default
    }

    pub fn set_default(&mut self, index: Option<usize>) -> Result<(), StoreError> {
        if self.default == index {
            return Ok(());
        }
        self.default = index;
        self.save()
    }

    /// By profile name (ignoring case) or profile id.
    pub fn find(&self, name_or_id: &str) -> Option<usize> {
        if name_or_id.is_empty() {
            return None;
        }
        self.accounts().position(|a| a.profile.id == name_or_id || a.profile.name.eq_ignore_ascii_case(name_or_id))
    }

    /// The account with its refresh token.
    pub fn unlock(&self, index: usize) -> Result<Account, StoreError> {
        let item = &self.items[index];
        let mut account = item.account.clone();
        if account.kind == AccountType::Msa {
            account.msa.refresh_token = self.secrets.get(&item.key)?.unwrap_or_default();
        }
        Ok(account)
    }

    /// Adds the account, replacing one with the same profile. The first becomes the default.
    pub fn add(&mut self, account: Account) -> Result<(), StoreError> {
        match self.find(&account.profile.id) {
            Some(i) => self.update(i, &account),
            None => {
                let key = new_key()?;
                let index = self.items.len();
                let default = self.default;
                self.items.push(Item { account: Account::default(), key });
                self.default.get_or_insert(index);
                self.update(index, &account).inspect_err(|_| {
                    self.items.truncate(index);
                    self.default = default;
                })
            }
        }
    }

    pub fn update(&mut self, index: usize, account: &Account) -> Result<(), StoreError> {
        let item = &mut self.items[index];
        if !account.msa.refresh_token.is_empty() {
            self.secrets.set(&item.key, &account.msa.refresh_token)?;
        } else if account.kind == AccountType::Msa {
            self.secrets.delete(&item.key)?;
        }
        item.account = account.clone();
        // Every launch refreshes first, so the short-lived tokens are not kept.
        for t in [&mut item.account.msa, &mut item.account.user, &mut item.account.xsts] {
            *t = Token::default();
        }
        if account.kind == AccountType::Msa {
            item.account.minecraft = Token::default();
        }
        self.save()
    }

    pub fn remove(&mut self, index: usize) -> Result<(), StoreError> {
        if self.items[index].account.kind == AccountType::Msa {
            self.secrets.delete(&self.items[index].key)?;
        }
        self.items.remove(index);
        self.default = match self.default {
            Some(d) if d == index => None,
            Some(d) if d > index => Some(d - 1),
            d => d,
        };
        self.save()
    }

    fn save(&self) -> Result<(), StoreError> {
        let accounts: Vec<Value> = self
            .items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let mut v = item.account.to_v3();
                if item.account.kind == AccountType::Msa {
                    v["msa"] = json!({ "refresh_token": { "keyring": item.key } });
                }
                if self.default == Some(i) {
                    v["active"] = true.into();
                }
                v
            })
            .collect();
        let text = bora_qtjson::to_indented(&json!({ "formatVersion": 3, "accounts": accounts }));
        Ok(bora_config::fsx::atomic_write(&self.path, text.as_bytes())?)
    }
}
