//! Player selector and accounts dialog, over `bora_engine::account`.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use bora_engine::{Player, account};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use tokio::sync::oneshot;

use crate::MainWindow;

/// Keychain and network calls block: they get their own thread and runtime.
pub fn block_on<T>(f: impl Future<Output = anyhow::Result<T>>) -> anyhow::Result<T> {
    tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(f)
}

/// Reload the account list. `select` chooses a player by name, else the current
/// choice is kept, else (at startup) the default account.
fn refresh(ui: &MainWindow, data: &Path, select: Option<&str>, startup: bool) {
    let accounts = match account::accounts(Some(data)) {
        Ok(a) => a,
        Err(e) => {
            ui.set_account_error(format!("{e:#}").into());
            ui.set_status_text(format!("Could not read the accounts: {e:#}").into());
            Vec::new()
        }
    };
    let current = selected_account(ui);
    let wanted = select.or(current.as_deref());
    let index = accounts.iter().position(|(name, default)| if startup { *default } else { Some(name.as_str()) == wanted });
    let names: Vec<SharedString> = accounts.iter().map(|(n, _)| n.into()).collect();
    let mut players = names.clone();
    players.push("Offline player".into());
    ui.set_accounts(ModelRc::new(VecModel::from(names)));
    ui.set_players(ModelRc::new(VecModel::from(players)));
    ui.set_player_index(index.unwrap_or(accounts.len()) as i32);
}

fn selected_account(ui: &MainWindow) -> Option<String> {
    ui.get_accounts().row_data(usize::try_from(ui.get_player_index()).ok()?).map(Into::into)
}

/// Who plays, as chosen in the selector.
pub fn player(ui: &MainWindow) -> Player {
    match selected_account(ui) {
        Some(name) => Player::Account(Some(name)),
        None => Player::Offline(ui.get_offline_name().trim().to_owned()),
    }
}

pub fn setup(ui: &MainWindow, data: &Path) {
    refresh(ui, data, None, true);
    ui.set_offline_name(account::offline_name(Some(data)).unwrap_or_default().into());

    // Dropping the sender cancels the login.
    let cancel: Rc<RefCell<Option<oneshot::Sender<()>>>> = Rc::default();

    let weak = ui.as_weak();
    let dir: PathBuf = data.to_owned();
    let cancel_login = cancel.clone();
    ui.on_login(move || {
        let Some(ui) = weak.upgrade() else { return };
        ui.set_account_error("".into());
        ui.set_login_code("".into());
        ui.set_account_busy(true);
        let (tx, rx) = oneshot::channel::<()>();
        *cancel_login.borrow_mut() = Some(tx);
        let (weak, dir) = (weak.clone(), dir.clone());
        std::thread::spawn(move || {
            let weak_code = weak.clone();
            let show = move |c: account::DeviceCode| {
                let _ = weak_code.upgrade_in_event_loop(move |ui| {
                    ui.set_login_url(c.url.into());
                    ui.set_login_code(c.code.into());
                });
            };
            let result = block_on(async {
                tokio::select! {
                    r = account::login(Some(&dir), show) => r.map(Some),
                    _ = rx => Ok(None),
                }
            });
            let _ = weak.upgrade_in_event_loop(move |ui| {
                ui.set_account_busy(false);
                ui.set_login_code("".into());
                match result {
                    Ok(Some(name)) => {
                        refresh(&ui, &dir, Some(&name), false);
                        ui.set_status_text(format!("Logged in as {name}").into());
                        crate::setup_wizard::logged_in(&ui, &dir, &name);
                    }
                    Ok(None) => {}
                    Err(e) => ui.set_account_error(format!("{e:#}").into()),
                }
            });
        });
    });

    ui.on_cancel_login(move || drop(cancel.borrow_mut().take()));

    let weak = ui.as_weak();
    let dir: PathBuf = data.to_owned();
    ui.on_logout(move |name| {
        let Some(ui) = weak.upgrade() else { return };
        ui.set_account_error("".into());
        ui.set_account_busy(true);
        let (weak, dir) = (weak.clone(), dir.clone());
        std::thread::spawn(move || {
            let result = block_on(account::logout(Some(&dir), &name));
            let _ = weak.upgrade_in_event_loop(move |ui| {
                ui.set_account_busy(false);
                match result {
                    Ok(()) => refresh(&ui, &dir, None, false),
                    Err(e) => ui.set_account_error(format!("{e:#}").into()),
                }
            });
        });
    });
}
