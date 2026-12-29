//! Accounts for the launch pipeline and the front-ends: the non-interactive
//! part of Prism's `LaunchController::{decideAccount, decideLaunchMode, login}`.

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
pub use bora_auth::DeviceCode;
use bora_auth::{AccountStore, AccountType, AuthFlow, Failure, SecretStore};
use bora_config::GlobalSettings;
use bora_launch::{AuthSession, LaunchMode};

/// Every change rewrites the whole account file, so a login must not overlap with
/// the refresh of a starting game.
static CHANGES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Who plays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Player {
    /// No account: an offline player with this name.
    Offline(String),
    /// A logged-in account by profile name; `None` = the instance's or default one.
    Account(Option<String>),
}

fn auth_flow(global: &GlobalSettings) -> Result<AuthFlow> {
    let client_id = bora_auth::msa_client_id(&global.get("MSAClientIDOverride")?.to_qstring())
        .ok_or_else(|| anyhow!("Microsoft login is not configured: set MSAClientIDOverride in prismlauncher.cfg to your own client ID"))?;
    Ok(AuthFlow {
        client: bora_net::job::build_client(&crate::proxy_from(global)).map_err(|e| anyhow!("{e}"))?,
        client_id,
        user_agent: crate::user_agent(global)?,
        timeout: Duration::from_secs(global.get("RequestTimeout")?.to_int().max(1) as u64),
    })
}

/// Device-code login; returns the profile name of the new account.
pub async fn login(dir: Option<&Path>, show: impl FnMut(DeviceCode)) -> Result<String> {
    let data = crate::open_data(dir)?;
    let flow = auth_flow(&data.global)?;
    AccountStore::open(&data.path, bora_auth::Keychain)?.check_keychain()?;
    let account = flow.login(show).await?;
    // Without a profile there is nothing to identify the account by later.
    if !account.has_profile() {
        bail!("This account has no Minecraft profile yet. Create one on minecraft.net first.");
    }
    let name = account.profile.name.clone();
    // The list may have changed while the user was logging in.
    let _guard = CHANGES.lock().await;
    AccountStore::open(&data.path, bora_auth::Keychain)?.add(account)?;
    Ok(name)
}

/// Profile names, and whether each is the default account.
pub fn accounts(dir: Option<&Path>) -> Result<Vec<(String, bool)>> {
    let store = AccountStore::open(&crate::open_data(dir)?.path, bora_auth::Keychain)?;
    Ok(store.accounts().enumerate().map(|(i, a)| (a.profile.name.clone(), store.default_index() == Some(i))).collect())
}

/// Keep the choice for the next start: the default account, or (with none) the
/// offline name.
pub async fn remember(dir: Option<&Path>, player: &Player) -> Result<()> {
    let mut data = crate::open_data(dir)?;
    let _guard = CHANGES.lock().await;
    let mut store = AccountStore::open(&data.path, bora_auth::Keychain)?;
    match player {
        Player::Account(None) => Ok(()),
        Player::Account(Some(name)) => Ok(store.set_default(store.find(name))?),
        Player::Offline(name) => {
            data.global.set("LastOfflinePlayerName", name.as_str())?;
            Ok(store.set_default(None)?)
        }
    }
}

pub fn offline_name(dir: Option<&Path>) -> Result<String> {
    Ok(crate::open_data(dir)?.global.get("LastOfflinePlayerName")?.to_qstring())
}

pub async fn logout(dir: Option<&Path>, name: &str) -> Result<()> {
    let _guard = CHANGES.lock().await;
    let mut store = AccountStore::open(&crate::open_data(dir)?.path, bora_auth::Keychain)?;
    let index = store.find(name).ok_or_else(|| anyhow!("no account named '{name}'"))?;
    Ok(store.remove(index)?)
}

pub(crate) async fn session(player: &Player, instance_account: &str, net_offline: bool, data: &Path, global: &GlobalSettings) -> Result<AuthSession> {
    let name = match player {
        Player::Offline(name) => {
            let uuid = bora_launch::session::offline_uuid(name);
            return Ok(AuthSession::for_account("offline", "0", &uuid, name, LaunchMode::Normal));
        }
        Player::Account(name) => name,
    };
    let _guard = CHANGES.lock().await;
    let mut store = AccountStore::open(data, bora_auth::Keychain)?;
    let index = match name {
        Some(n) => store.find(n).ok_or_else(|| anyhow!("no account named '{n}'"))?,
        None => store.find(instance_account).or(store.default_index()).ok_or_else(|| anyhow!("no default account: log in, or choose an account or offline name"))?,
    };
    let flow = if net_offline { None } else { Some(auth_flow(global)?) };
    account_session(&mut store, index, flow.as_ref()).await
}

/// Refreshes the account and builds its session. Without `flow`, or when the
/// auth servers cannot be reached, the session is an offline one.
pub async fn account_session<S: SecretStore>(store: &mut AccountStore<S>, index: usize, flow: Option<&AuthFlow>) -> Result<AuthSession> {
    let mut account = store.accounts().nth(index).context("no such account")?.clone();
    let mut mode = LaunchMode::Offline;
    if let Some(flow) = flow {
        account = store.unlock(index)?;
        let mut saved = Ok(());
        let result = flow.refresh(&mut account, |a| saved = store.update(index, a)).await;
        saved.context("storing the renewed session")?;
        match result {
            Ok(()) => {
                store.update(index, &account)?;
                mode = LaunchMode::Normal;
            }
            Err(e) if e.failure == Failure::Offline => {}
            Err(e) if e.failure == Failure::Soft => bail!("{e}"),
            Err(e) => bail!("{e} Log in again."),
        }
    }
    if account.kind == AccountType::Msa && !account.owns_minecraft() {
        bail!("This account does not own Minecraft.");
    }
    if !account.has_profile() {
        bail!("This account has no Minecraft profile.");
    }
    let p = &account.profile;
    let mut session = AuthSession::for_account(account.type_string(), &account.minecraft.token, &p.id, &p.name, mode);
    if mode == LaunchMode::Offline {
        session.make_offline(&p.name);
    }
    Ok(session)
}
