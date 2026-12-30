//! Accounts for the launch pipeline and the front-ends: Prism's
//! `LaunchController::{decideAccount, decideLaunchMode, login}` (with its demo
//! and profile-setup questions), the account list (`AccountList`, imported from
//! Prism's `accounts.json`: D-050), `ProfileSetupDialog` and the skin and cape
//! changes of `SkinManageDialog`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
pub use bora_auth::DeviceCode;
pub use bora_auth::{NameStatus, valid_profile_name};
use bora_auth::data::{Profile, Token};
use bora_auth::{Account, AccountStore, AccountType, AuthFlow, Failure, SecretStore};
use bora_config::GlobalSettings;
use bora_launch::{AuthSession, LaunchMode};

use crate::{Buttons, EventSink, Question, TextQuestion};

/// Every change rewrites the whole account file, so a login must not overlap with
/// the refresh of a starting game.
static CHANGES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Who plays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Player {
    /// No account: an offline player with this name.
    Offline(String),
    /// A logged-in account by profile name or [`AccountInfo::id`]; `None` = the
    /// instance's or default one.
    Account(Option<String>),
    /// "Launch Demo" (`LaunchMode::Demo` wanted): the player's name is asked.
    Demo,
}

/// One account of the list, for the front-ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountInfo {
    /// Stable, also for an account without a profile (`AccountStore::id`).
    pub id: String,
    /// The profile name; empty without a profile.
    pub name: String,
    pub offline: bool,
    pub default: bool,
    /// `MinecraftAccount::ownsMinecraft`.
    pub owns_minecraft: bool,
    pub has_profile: bool,
    /// `profile.skin.variant`, e.g. "CLASSIC".
    pub skin_variant: String,
}

impl AccountInfo {
    /// What the lists show: the profile name, else a placeholder.
    pub fn label(&self) -> String {
        if self.has_profile { self.name.clone() } else { "(no Minecraft profile yet)".into() }
    }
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

fn info<S: SecretStore>(store: &AccountStore<S>, index: usize) -> AccountInfo {
    let a = store.accounts().nth(index).expect("index in range");
    AccountInfo {
        id: store.id(index),
        name: a.profile.name.clone(),
        offline: a.kind == AccountType::Offline,
        default: store.default_index() == Some(index),
        owns_minecraft: a.owns_minecraft(),
        has_profile: a.has_profile(),
        skin_variant: a.profile.skin.variant.clone(),
    }
}

/// Device-code login. An account without a Minecraft profile is kept too: its
/// profile is set up next (`ProfileSetupDialog`).
pub async fn login(dir: Option<&Path>, show: impl FnMut(DeviceCode)) -> Result<AccountInfo> {
    let data = crate::open_data(dir)?;
    let flow = auth_flow(&data.global)?;
    AccountStore::open(&data.path, bora_auth::Keychain)?.check_keychain()?;
    let account = flow.login(show).await?;
    // The list may have changed while the user was logging in.
    let _guard = CHANGES.lock().await;
    let mut store = AccountStore::open(&data.path, bora_auth::Keychain)?;
    let index = store.add(account)?;
    Ok(info(&store, index))
}

/// `MinecraftAccount::createOffline` + `AccountListPage::on_actionAddOffline_triggered`
/// (the first account becomes the default).
pub fn offline_account(name: &str) -> Account {
    let mut extra = serde_json::Map::new();
    extra.insert("userName".into(), name.into());
    extra.insert("clientToken".into(), bora_config::create_instance_uuid().unwrap_or_default().into());
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    Account {
        kind: AccountType::Offline,
        minecraft: Token { issued: Some(now), token: "0".into(), extra, ..Token::default() },
        profile: Profile { id: bora_launch::session::offline_uuid(name), name: name.into(), ..Profile::default() },
        ..Account::default()
    }
}

pub async fn add_offline(dir: Option<&Path>, name: &str) -> Result<AccountInfo> {
    if name.trim().is_empty() {
        bail!("enter a player name");
    }
    let data = crate::open_data(dir)?;
    let _guard = CHANGES.lock().await;
    let mut store = AccountStore::open(&data.path, bora_auth::Keychain)?;
    let index = store.add(offline_account(name.trim()))?;
    Ok(info(&store, index))
}

/// The account list (`AccountList`), Prism's own imported while we have none.
pub fn list(dir: Option<&Path>) -> Result<Vec<AccountInfo>> {
    let store = AccountStore::open(&crate::open_data(dir)?.path, bora_auth::Keychain)?;
    Ok((0..store.accounts().count()).map(|i| info(&store, i)).collect())
}

/// Profile names of the accounts that can play, and whether each is the default account.
pub fn accounts(dir: Option<&Path>) -> Result<Vec<(String, bool)>> {
    Ok(list(dir)?.into_iter().filter(|a| a.has_profile).map(|a| (a.name, a.default)).collect())
}

/// `AccountListPage::on_actionSetDefault_triggered` / `on_actionNoDefault_triggered`.
pub async fn set_default(dir: Option<&Path>, id: Option<&str>) -> Result<()> {
    let _guard = CHANGES.lock().await;
    let mut store = AccountStore::open(&crate::open_data(dir)?.path, bora_auth::Keychain)?;
    let index = id.map(|id| store.find(id).ok_or_else(|| anyhow!("no account '{id}'"))).transpose()?;
    Ok(store.set_default(index)?)
}

/// Keep the choice for the next start: the default account, or (with none) the
/// offline name.
pub async fn remember(dir: Option<&Path>, player: &Player) -> Result<()> {
    let mut data = crate::open_data(dir)?;
    let _guard = CHANGES.lock().await;
    let mut store = AccountStore::open(&data.path, bora_auth::Keychain)?;
    match player {
        Player::Account(None) | Player::Demo => Ok(()),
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

/// The window the launch's questions go to.
pub(crate) struct Asker<'a> {
    pub sink: &'a dyn EventSink,
    pub instance: &'a str,
}

impl Asker<'_> {
    async fn yes_no(&self, title: &str, text: String) -> bool {
        let q = Question { instance: self.instance.into(), title: title.into(), text, buttons: Buttons::YesNo { default_yes: false }, checkbox: None };
        crate::ask(self.sink, q).await.yes
    }

    async fn text(&self, title: &str, message: String, text: String) -> Option<String> {
        let q = TextQuestion { instance: self.instance.into(), title: title.into(), message, text };
        self.sink.ask_text(q).await.ok().flatten()
    }
}

/// `LaunchController::askPlayDemo`; `None` asks nothing (Launch Demo).
fn demo_question(account_selected: bool) -> String {
    let text = if account_selected {
        "This account does not own Minecraft.\nYou need to purchase the game first to play the full version."
    } else {
        "No account was selected for launch."
    };
    format!("{text}\n\nDo you want to play the demo?")
}

/// `askOfflineName` for the demo + `AuthSession::MakeDemo`.
async fn demo_session(ask: &Asker<'_>, global: &mut GlobalSettings) -> Result<AuthSession> {
    let last = global.get("LastOfflinePlayerName")?.to_qstring();
    let name = if last.is_empty() { "Player".to_owned() } else { last };
    let Some(name) = ask.text("Player name", "Choose your demo mode player name".into(), name).await.filter(|n| !n.trim().is_empty()) else {
        bail!("No account selected for launch");
    };
    let name = name.trim().to_owned();
    global.set("LastOfflinePlayerName", name.as_str())?;
    let mut session = AuthSession::default();
    session.make_demo(&name, &bora_launch::session::offline_uuid(&name));
    Ok(session)
}

pub(crate) async fn session(player: &Player, instance_account: &str, net_offline: bool, data: &Path, global: &mut GlobalSettings, sink: &dyn EventSink, instance: &str) -> Result<AuthSession> {
    let flow = |global: &GlobalSettings| if net_offline { Ok(None) } else { auth_flow(global).map(Some) };
    decide_session(player, instance_account, net_offline, data, global, &flow, bora_auth::Keychain, sink, instance).await
}

/// `LaunchController::login` without a window of its own: the questions go to
/// `sink`. `flow` is only asked for when a Microsoft account is used.
#[allow(clippy::too_many_arguments)]
pub async fn decide_session<S: SecretStore + Clone>(
    player: &Player,
    instance_account: &str,
    net_offline: bool,
    data: &Path,
    global: &mut GlobalSettings,
    flow: &dyn Fn(&GlobalSettings) -> Result<Option<AuthFlow>>,
    secrets: S,
    sink: &dyn EventSink,
    instance: &str,
) -> Result<AuthSession> {
    let ask = Asker { sink, instance };
    let name = match player {
        Player::Offline(name) => {
            let uuid = bora_launch::session::offline_uuid(name);
            return Ok(AuthSession::for_account("offline", "0", &uuid, name, LaunchMode::Normal));
        }
        Player::Demo => return demo_session(&ask, global).await,
        Player::Account(name) => name,
    };
    let guard = CHANGES.lock().await;
    let store = AccountStore::open(data, secrets.clone())?;
    // decideAccount: the chosen one, else the instance's (by profile id), else the default.
    let index = match name {
        Some(n) => Some(store.find(n).ok_or_else(|| anyhow!("no account named '{n}'"))?),
        None => store.find(instance_account).or(store.default_index()),
    };
    let account = index.map(|i| store.accounts().nth(i).expect("found").clone());
    drop(store);
    drop(guard);
    // decideLaunchMode: without an account, or with one that does not own the
    // game, it is the demo (asked first: askPlayDemo). Offline accounts play
    // without that check (D-050a).
    let (index, account) = match (index, account) {
        (Some(i), Some(a)) if a.kind == AccountType::Offline || a.owns_minecraft() => (i, a),
        _ => {
            if index.is_none() && AccountStore::open(data, secrets.clone())?.accounts().any(Account::owns_minecraft) {
                bail!("no default account: log in, or choose an account or offline name");
            }
            if !ask.yes_no("Play demo?", demo_question(index.is_some())).await {
                bail!("No account selected for launch");
            }
            return demo_session(&ask, global).await;
        }
    };
    if account.kind == AccountType::Offline {
        // fillSession of an offline account: its "0" token, never MakeOffline.
        let mode = if net_offline { LaunchMode::Offline } else { LaunchMode::Normal };
        let p = &account.profile;
        return Ok(AuthSession::for_account("offline", &account.minecraft.token, &p.id, &p.name, mode));
    }
    let flow = flow(global)?;
    account_session_with(data, secrets, index, flow.as_ref(), Some(&ask)).await
}

/// Refreshes the account and builds its session. Without `flow`, or when the
/// auth servers cannot be reached, the session is an offline one.
pub async fn account_session<S: SecretStore>(store: &mut AccountStore<S>, index: usize, flow: Option<&AuthFlow>) -> Result<AuthSession> {
    let account = refreshed(store, index, flow).await?;
    finish_session(account.0, account.1)
}

async fn account_session_with<S: SecretStore + Clone>(data: &Path, secrets: S, index: usize, flow: Option<&AuthFlow>, ask: Option<&Asker<'_>>) -> Result<AuthSession> {
    let (mut account, mode) = {
        let _guard = CHANGES.lock().await;
        let mut store = AccountStore::open(data, secrets.clone())?;
        refreshed(&mut store, index, flow).await?
    };
    // LaunchController::login: an online account without a profile sets one up first.
    if let (Some(ask), Some(flow), LaunchMode::Normal, false) = (ask, flow, mode, account.has_profile()) {
        let id = AccountStore::open(data, secrets.clone())?.id(index);
        let mut online = Online { data: data.to_owned(), id, account, flow: flow.clone(), secrets };
        let mut message = String::from("Choose your Minecraft name. It can be changed later on minecraft.net.");
        loop {
            let Some(name) = ask.text("Profile setup", message.clone(), String::new()).await else { bail!("The profile setup was cancelled.") };
            let name = name.trim().to_owned();
            match online.name_status(&name).await {
                NameStatus::Available => match online.create_profile(&name).await {
                    Ok(()) => break,
                    Err(e) => message = format!("{e:#}"),
                },
                NameStatus::Exists(text) | NameStatus::Error(text) => message = text,
            }
        }
        account = online.account;
    }
    finish_session(account, mode)
}

async fn refreshed<S: SecretStore>(store: &mut AccountStore<S>, index: usize, flow: Option<&AuthFlow>) -> Result<(Account, LaunchMode)> {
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
    Ok((account, mode))
}

fn finish_session(account: Account, mode: LaunchMode) -> Result<AuthSession> {
    if account.kind == AccountType::Msa && !account.owns_minecraft() {
        bail!("This account does not own Minecraft.");
    }
    if !account.has_profile() {
        bail!("This account has no Minecraft profile: set it up in the accounts dialog.");
    }
    let p = &account.profile;
    let mut session = AuthSession::for_account(account.type_string(), &account.minecraft.token, &p.id, &p.name, mode);
    if mode == LaunchMode::Offline && account.kind == AccountType::Msa {
        session.make_offline(&p.name);
    }
    Ok(session)
}

/// An account with a fresh Minecraft token, for the profile and skin calls
/// (Prism keeps its tokens; we refresh first: D-016). Every change refreshes
/// the account again and stores it, as `SkinManageDialog::accept` does.
pub struct Online<S: SecretStore + Clone = bora_auth::Keychain> {
    data: PathBuf,
    id: String,
    account: Account,
    flow: AuthFlow,
    secrets: S,
}

/// Refreshes the account (by [`AccountInfo::id`] or name) for [`Online`]'s calls.
pub async fn online(dir: Option<&Path>, id: &str) -> Result<Online> {
    let data = crate::open_data(dir)?;
    let flow = auth_flow(&data.global)?;
    Online::with_flow(&data.path, id, flow, bora_auth::Keychain).await
}

impl<S: SecretStore + Clone> Online<S> {
    /// The account at `id` in the data dir `data`, refreshed through `flow`.
    pub async fn with_flow(data: &Path, id: &str, flow: AuthFlow, secrets: S) -> Result<Self> {
        let mut online = Online { data: data.to_owned(), id: id.to_owned(), account: Account::default(), flow, secrets };
        online.refresh().await?;
        Ok(online)
    }

    pub fn account(&self) -> &Account {
        &self.account
    }

    async fn refresh(&mut self) -> Result<()> {
        let _guard = CHANGES.lock().await;
        let mut store = AccountStore::open(&self.data, self.secrets.clone())?;
        let index = store.find(&self.id).ok_or_else(|| anyhow!("the account is gone"))?;
        if store.accounts().nth(index).is_some_and(|a| a.kind == AccountType::Offline) {
            bail!("Offline accounts have no profile on the Minecraft servers.");
        }
        let (account, mode) = refreshed(&mut store, index, Some(&self.flow)).await?;
        if mode != LaunchMode::Normal {
            bail!("The Minecraft servers cannot be reached.");
        }
        self.account = account;
        Ok(())
    }

    /// `ProfileSetupDialog::nameEdited` + `checkName`.
    pub async fn name_status(&self, name: &str) -> NameStatus {
        if !bora_auth::valid_profile_name(name) {
            return NameStatus::Error(bora_auth::services::NAME_TOO_SHORT.into());
        }
        self.flow.name_status(&self.account.minecraft.token, name).await
    }

    /// `ProfileSetupDialog::setupProfile`, then the account is refreshed.
    pub async fn create_profile(&mut self, name: &str) -> Result<()> {
        if !bora_auth::valid_profile_name(name) {
            bail!(bora_auth::services::NAME_TOO_SHORT);
        }
        self.flow.create_profile(&self.account.minecraft.token, name).await?;
        self.refresh().await
    }

    /// `SkinManageDialog::accept`: upload the skin, change the cape if it is a
    /// different one (empty = no cape), refresh.
    pub async fn upload_skin(&mut self, png: &Path, variant: &str, cape: &str) -> Result<()> {
        let bytes = std::fs::read(png).with_context(|| format!("Could not open file {} for reading", png.display()))?;
        let token = self.account.minecraft.token.clone();
        self.flow.upload_skin(&token, &bytes, variant).await?;
        if cape != self.account.profile.current_cape {
            self.flow.set_cape(&token, cape).await?;
        }
        self.refresh().await
    }

    /// `SkinManageDialog::on_resetBtn_clicked`.
    pub async fn reset_skin(&mut self) -> Result<()> {
        self.flow.reset_skin(&self.account.minecraft.token).await?;
        self.refresh().await
    }

    /// The cape images of `SkinManageDialog::setupCapes`, in `<skins>/capes/<id>.png`,
    /// downloaded once when missing: (id, alias, the image file if there is one).
    pub async fn capes(&self, skins_dir: &Path) -> Vec<(String, String, Option<PathBuf>)> {
        let capes_dir = skins_dir.join("capes");
        let _ = std::fs::create_dir_all(&capes_dir);
        let mut out = Vec::new();
        for cape in self.account.profile.capes.values() {
            let path = capes_dir.join(format!("{}.png", cape.id));
            if !cape.data.is_empty() && image::load_from_memory(&cape.data).is_ok() {
                let _ = std::fs::write(&path, &cape.data);
            }
            if !path.exists()
                && !cape.url.is_empty()
                && let Ok(r) = self.flow.client.get(&cape.url).header("User-Agent", &self.flow.user_agent).send().await
                && r.status().is_success()
                && let Ok(bytes) = r.bytes().await
            {
                let _ = std::fs::write(&path, &bytes);
            }
            let file = image::open(&path).is_ok().then_some(path);
            out.push((cape.id.clone(), cape.alias.clone(), file));
        }
        out
    }

    /// `SkinManageDialog::on_urlBtn_clicked`: a skin from the web into `skins_dir`,
    /// named after the URL's file name; it must be a valid skin.
    pub async fn download_skin(&self, url: &str, skins_dir: &Path) -> Result<PathBuf> {
        let parsed = url::Url::parse(url).map_err(|_| anyhow!("Invalid url"))?;
        let name = parsed.path_segments().and_then(|mut s| s.next_back()).filter(|n| !n.is_empty()).unwrap_or("skin").to_owned();
        let mut path = skins_dir.join(&name);
        let reply = self.flow.client.get(parsed).header("User-Agent", &self.flow.user_agent).send().await;
        let bytes = match reply {
            Ok(r) if r.status().is_success() => r.bytes().await.ok(),
            _ => None,
        };
        let bytes = bytes.ok_or_else(|| anyhow!("Unable to download the skin: '{url}'."))?;
        if path.extension().is_none() {
            path.set_extension("png");
        }
        std::fs::write(&path, &bytes)?;
        if !crate::skins::is_valid_skin(&path) {
            let _ = std::fs::remove_file(&path);
            bail!("Skin images must be 64x64 or 64x32 pixel PNG files.");
        }
        Ok(path)
    }

    /// Only the cape (`makeCapeChangeRequest`).
    pub async fn set_cape(&mut self, cape: &str) -> Result<()> {
        self.flow.set_cape(&self.account.minecraft.token, cape).await?;
        self.refresh().await
    }
}
