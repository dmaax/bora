//! Player selector, accounts dialog (`AccountListPage`), profile setup
//! (`ProfileSetupDialog`), skin manager (`SkinManageDialog`) and the launch's
//! name questions, over `bora_engine::account` and `bora_engine::skins`.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use bora_engine::account::{self, AccountInfo, NameStatus, Online};
use bora_engine::skins::{self, Model, SkinList};
use bora_engine::{Player, TextQuestion};
use slint::{ComponentHandle, Image, Model as _, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, Timer, VecModel};
use tokio::sync::oneshot;

use crate::{AccountRow, AccountsState, LifecycleState, MainWindow, SkinRow};

/// Keychain and network calls block: they get their own thread and runtime.
pub fn block_on<T>(f: impl Future<Output = anyhow::Result<T>>) -> anyhow::Result<T> {
    tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(f)
}

/// Reload the account list. `select` chooses a player by name, else the current
/// choice is kept, else (at startup) the default account.
fn refresh(ui: &MainWindow, data: &Path, select: Option<&str>, startup: bool) {
    let list = match account::list(Some(data)) {
        Ok(a) => a,
        Err(e) => {
            ui.set_account_error(format!("{e:#}").into());
            ui.set_status_text(format!("Could not read the accounts: {e:#}").into());
            Vec::new()
        }
    };
    let rows: Vec<AccountRow> = list
        .iter()
        .map(|a| AccountRow {
            id: a.id.as_str().into(),
            label: a.label().into(),
            kind: if a.offline { "Offline" } else { "Microsoft" }.into(),
            is_default: a.default,
            has_profile: a.has_profile,
            owns: a.owns_minecraft,
            offline: a.offline,
        })
        .collect();
    ui.global::<AccountsState>().set_rows(ModelRc::new(VecModel::from(rows)));
    // Only accounts with a profile can be chosen to play.
    let accounts: Vec<&AccountInfo> = list.iter().filter(|a| a.has_profile).collect();
    let current = selected_account(ui);
    let wanted = select.or(current.as_deref());
    let index = accounts.iter().position(|a| if startup { a.default } else { Some(a.name.as_str()) == wanted });
    let names: Vec<SharedString> = accounts.iter().map(|a| a.name.as_str().into()).collect();
    let mut players = names.clone();
    players.push("Offline player".into());
    ui.set_accounts(ModelRc::new(VecModel::from(names)));
    ui.set_players(ModelRc::new(VecModel::from(players)));
    ui.set_player_index(index.unwrap_or(accounts.len()) as i32);
}

fn selected_account(ui: &MainWindow) -> Option<String> {
    ui.get_accounts().row_data(usize::try_from(ui.get_player_index()).ok()?).map(Into::into)
}

/// Who plays, as chosen in the selector, or the demo after "Launch Demo".
pub fn player(ui: &MainWindow) -> Player {
    let state = ui.global::<AccountsState>();
    if state.get_demo_next() {
        state.set_demo_next(false);
        return Player::Demo;
    }
    match selected_account(ui) {
        Some(name) => Player::Account(Some(name)),
        None => Player::Offline(ui.get_offline_name().trim().to_owned()),
    }
}

fn image(img: &image::RgbaImage) -> Image {
    Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(img.as_raw(), img.width(), img.height()))
}

/// Runs `job` on its own thread and hands the result to `done` in the event loop.
fn spawn<T: Send + 'static>(ui: &MainWindow, job: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(&MainWindow, T) + Send + 'static) {
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let result = job();
        let _ = weak.upgrade_in_event_loop(move |ui| done(&ui, result));
    });
}

/// The account being set up or dressed, with a fresh token.
type Shared = Arc<Mutex<Option<Online>>>;

/// The skin manager's state on the UI thread.
#[derive(Default)]
struct Skins {
    list: Option<SkinList>,
    /// Cape ids in the combo box order, "" = no cape.
    capes: Vec<String>,
    cape_files: Vec<Option<PathBuf>>,
}

pub fn setup(ui: &MainWindow, data: &Path) {
    refresh(ui, data, None, true);
    ui.set_offline_name(account::offline_name(Some(data)).unwrap_or_default().into());
    let state = ui.global::<AccountsState>();
    let online: Shared = Arc::default();
    let skins_state: Rc<RefCell<Skins>> = SKINS.with(Rc::clone);

    // Dropping the sender cancels the login.
    let cancel: Rc<RefCell<Option<oneshot::Sender<()>>>> = Rc::default();

    let weak = ui.as_weak();
    let dir: PathBuf = data.to_owned();
    let cancel_login = cancel.clone();
    let shared = online.clone();
    ui.on_login(move || {
        let Some(ui) = weak.upgrade() else { return };
        ui.set_account_error("".into());
        ui.set_login_code("".into());
        ui.set_account_busy(true);
        let (tx, rx) = oneshot::channel::<()>();
        *cancel_login.borrow_mut() = Some(tx);
        let (weak, dir, shared) = (weak.clone(), dir.clone(), shared.clone());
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
                    Ok(Some(a)) if a.has_profile => {
                        refresh(&ui, &dir, Some(&a.name), false);
                        ui.set_status_text(format!("Logged in as {}", a.name).into());
                        crate::setup_wizard::logged_in(&ui, &dir, &a.name);
                    }
                    // ProfileSetupDialog: the new account needs its Minecraft name first.
                    Ok(Some(a)) => {
                        refresh(&ui, &dir, None, false);
                        open_profile_setup(&ui, &dir, &a.id, &shared);
                    }
                    Ok(None) => {}
                    Err(e) => ui.set_account_error(format!("{e:#}").into()),
                }
            });
        });
    });

    ui.on_cancel_login(move || drop(cancel.borrow_mut().take()));

    let (weak, dir) = (ui.as_weak(), data.to_owned());
    ui.on_logout(move |id| {
        let Some(ui) = weak.upgrade() else { return };
        ui.set_account_error("".into());
        ui.set_account_busy(true);
        let dir2 = dir.clone();
        spawn(&ui, move || block_on(account::logout(Some(&dir2), &id)), {
            let dir = dir.clone();
            move |ui, result| {
                ui.set_account_busy(false);
                match result {
                    Ok(()) => refresh(ui, &dir, None, false),
                    Err(e) => ui.set_account_error(format!("{e:#}").into()),
                }
            }
        });
    });

    let (weak, dir) = (ui.as_weak(), data.to_owned());
    state.on_set_default(move |id| {
        let Some(ui) = weak.upgrade() else { return };
        let id = Some(id.to_string()).filter(|i| !i.is_empty());
        match block_on(account::set_default(Some(&dir), id.as_deref())) {
            Ok(()) => refresh(&ui, &dir, None, true),
            Err(e) => ui.set_account_error(format!("{e:#}").into()),
        }
    });

    let (weak, dir) = (ui.as_weak(), data.to_owned());
    state.on_add_offline(move |name| {
        let Some(ui) = weak.upgrade() else { return };
        ui.set_account_error("".into());
        match block_on(account::add_offline(Some(&dir), &name)) {
            Ok(a) => {
                ui.global::<AccountsState>().set_offline_name("".into());
                refresh(&ui, &dir, Some(&a.name), false);
            }
            Err(e) => ui.set_account_error(format!("{e:#}").into()),
        }
    });

    // ---- profile setup ----
    let (weak, dir, shared) = (ui.as_weak(), data.to_owned(), online.clone());
    state.on_setup_profile(move |id| {
        let Some(ui) = weak.upgrade() else { return };
        open_profile_setup(&ui, &dir, &id, &shared);
    });

    // ProfileSetupDialog::scheduleCheck: one second after the last edit.
    let timer = Rc::new(Timer::default());
    let (weak, shared) = (ui.as_weak(), online.clone());
    state.on_profile_edited(move |name| {
        let Some(ui) = weak.upgrade() else { return };
        let s = ui.global::<AccountsState>();
        s.set_profile_available(false);
        if !bora_engine::account::valid_profile_name(&name) {
            s.set_profile_message("Name is too short - must be between 3 and 16 characters long.".into());
            timer.stop();
            return;
        }
        s.set_profile_message("Checking…".into());
        let (weak, shared) = (weak.clone(), shared.clone());
        timer.start(slint::TimerMode::SingleShot, std::time::Duration::from_secs(1), move || {
            let Some(ui) = weak.upgrade() else { return };
            let (name, shared) = (name.to_string(), shared.clone());
            spawn(&ui, move || {
                let guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                guard.as_ref().map(|o| block_on(async { Ok(o.name_status(&name).await) }).unwrap_or(NameStatus::Error("Failed to check name availability.".into())))
            }, |ui, status| {
                let s = ui.global::<AccountsState>();
                match status {
                    Some(NameStatus::Available) => {
                        s.set_profile_available(true);
                        s.set_profile_message("".into());
                    }
                    Some(NameStatus::Exists(t) | NameStatus::Error(t)) => s.set_profile_message(t.into()),
                    None => s.set_profile_message("The account is not ready yet.".into()),
                }
            });
        });
    });

    let (weak, dir, shared) = (ui.as_weak(), data.to_owned(), online.clone());
    state.on_profile_accept(move || {
        let Some(ui) = weak.upgrade() else { return };
        let s = ui.global::<AccountsState>();
        let name = s.get_profile_name().trim().to_owned();
        s.set_profile_busy(true);
        let shared = shared.clone();
        let dir = dir.clone();
        spawn(&ui, move || {
            let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
            match guard.as_mut() {
                Some(o) => block_on(o.create_profile(&name)).map(|()| o.account().profile.name.clone()),
                None => Err(anyhow::anyhow!("The account is not ready yet.")),
            }
        }, move |ui, result| {
            let s = ui.global::<AccountsState>();
            s.set_profile_busy(false);
            match result {
                Ok(name) => {
                    s.set_profile_shown(false);
                    refresh(ui, &dir, Some(&name), false);
                    ui.set_status_text(format!("Profile {name} created").into());
                    crate::setup_wizard::logged_in(ui, &dir, &name);
                }
                Err(e) => {
                    s.set_profile_available(false);
                    s.set_profile_message(format!("{e:#}").into());
                }
            }
        });
    });

    // ---- skins ----
    let (weak, dir, shared) = (ui.as_weak(), data.to_owned(), online.clone());
    state.on_manage_skins(move |id| {
        let Some(ui) = weak.upgrade() else { return };
        let s = ui.global::<AccountsState>();
        s.set_skins_message("".into());
        s.set_skins_busy(true);
        s.set_skins_title("Manage Skins".into());
        s.set_skins(ModelRc::new(VecModel::from(Vec::<SkinRow>::new())));
        s.set_capes(ModelRc::new(VecModel::from(vec![SharedString::from("No Cape")])));
        s.set_cape_index(0);
        s.set_skin_index(-1);
        s.set_skins_shown(true);
        let (dir, shared) = (dir.clone(), shared.clone());
        spawn(&ui, move || -> anyhow::Result<_> {
            let skins_dir = skins::skins_dir(Some(&dir))?;
            let o = block_on(account::online(Some(&dir), &id))?;
            let list = SkinList::load(&skins_dir, o.account())?;
            let capes = block_on(async { Ok(o.capes(&skins_dir).await) })?;
            let title = format!("Skins of {}", o.account().profile.name);
            let current_cape = o.account().profile.current_cape.clone();
            let selected = list.account_skin(o.account());
            *shared.lock().unwrap_or_else(|e| e.into_inner()) = Some(o);
            Ok((list, capes, title, current_cape, selected))
        }, move |ui, result| {
            let sk = SKINS.with(Rc::clone);
            let s = ui.global::<AccountsState>();
            s.set_skins_busy(false);
            match result {
                Ok((list, capes, title, current, selected)) => {
                    s.set_skins_title(title.into());
                    let mut names = vec![SharedString::from("No Cape")];
                    names.extend(capes.iter().map(|c| SharedString::from(c.1.as_str())));
                    s.set_capes(ModelRc::new(VecModel::from(names)));
                    let mut state = sk.borrow_mut();
                    state.capes = std::iter::once(String::new()).chain(capes.iter().map(|c| c.0.clone())).collect();
                    state.cape_files = std::iter::once(None).chain(capes.into_iter().map(|c| c.2)).collect();
                    let cape = state.capes.iter().position(|c| *c == current).unwrap_or(0);
                    state.list = Some(list);
                    drop(state);
                    s.set_cape_index(cape as i32);
                    show_cape(ui, &sk.borrow(), cape);
                    show_skins(ui, &sk.borrow(), &selected);
                    if let Some(i) = selected {
                        select_skin(ui, &sk.borrow(), i);
                    }
                }
                Err(e) => s.set_skins_message(format!("{e:#}").into()),
            }
        });
    });

    let (weak, sk) = (ui.as_weak(), skins_state.clone());
    state.on_skin_selected(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        select_skin(&ui, &sk.borrow(), i as usize);
    });

    let (weak, sk) = (ui.as_weak(), skins_state.clone());
    state.on_skin_model_changed(move || {
        let Some(ui) = weak.upgrade() else { return };
        let s = ui.global::<AccountsState>();
        let slim = s.get_skin_slim();
        let Ok(i) = usize::try_from(s.get_skin_index()) else { return };
        if let Some(skin) = sk.borrow_mut().list.as_mut().and_then(|l| l.skins.get_mut(i)) {
            skin.model = if slim { Model::Slim } else { Model::Classic };
        }
        select_skin(&ui, &sk.borrow(), i);
    });

    let (weak, sk) = (ui.as_weak(), skins_state.clone());
    state.on_cape_changed(move |c| {
        let Some(ui) = weak.upgrade() else { return };
        let c = c.max(0) as usize;
        show_cape(&ui, &sk.borrow(), c);
        let id = sk.borrow().capes.get(c).cloned().unwrap_or_default();
        let s = ui.global::<AccountsState>();
        if let Ok(i) = usize::try_from(s.get_skin_index())
            && let Some(skin) = sk.borrow_mut().list.as_mut().and_then(|l| l.skins.get_mut(i))
        {
            skin.cape_id = id;
        }
    });

    let (weak, sk, shared) = (ui.as_weak(), skins_state.clone(), online.clone());
    let import = move |ui: &MainWindow, text: String| {
        let s = ui.global::<AccountsState>();
        s.set_skins_message("".into());
        let Some(dir) = sk.borrow().list.as_ref().map(|l| l.dir.clone()) else { return };
        let path = text.strip_prefix("file://").map(str::to_owned).unwrap_or(text.clone());
        let result = if text.starts_with("http://") || text.starts_with("https://") {
            let guard = shared.lock().unwrap_or_else(|e| e.into_inner());
            match guard.as_ref() {
                Some(o) => block_on(o.download_skin(&text, &dir)).map(drop),
                None => Err(anyhow::anyhow!("The account is not ready yet.")),
            }
        } else {
            sk.borrow().list.as_ref().map_or(Ok(()), |l| l.install(Path::new(&path)).map(drop))
        };
        match result {
            Ok(()) => {
                s.set_skin_import("".into());
                reload_skins(ui, &sk, &shared);
            }
            Err(e) => s.set_skins_message(format!("Selected file is not a valid skin: {e:#}").into()),
        }
    };
    let import = Rc::new(import);
    let (weak2, imp) = (weak.clone(), import.clone());
    state.on_skin_import_path(move |text| {
        let Some(ui) = weak2.upgrade() else { return };
        imp(&ui, text.to_string());
    });
    state.on_skin_browse(move || {
        let (weak, imp) = (weak.clone(), import.clone());
        let picked = rfd::AsyncFileDialog::new().set_title("Select Skin Texture").add_filter("PNG image", &["png"]).pick_file();
        let _ = slint::spawn_local(async move {
            let Some(file) = picked.await else { return };
            let Some(ui) = weak.upgrade() else { return };
            imp(&ui, file.path().display().to_string());
        });
    });

    let (weak, sk, shared) = (ui.as_weak(), skins_state.clone(), online.clone());
    state.on_skin_delete(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let s = ui.global::<AccountsState>();
        let guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        let Some(o) = guard.as_ref() else { return };
        let mut state = sk.borrow_mut();
        let Some(list) = state.list.as_mut() else { return };
        let Some(name) = list.skins.get(i as usize).map(|s| s.name()) else { return };
        let result = list.delete(&name, o.account());
        drop((state, guard));
        match result {
            Ok(()) => reload_skins(&ui, &sk, &shared),
            Err(e) => s.set_skins_message(format!("{e:#}").into()),
        }
    });

    let (weak, sk) = (ui.as_weak(), skins_state.clone());
    state.on_skin_open_folder(move || {
        let Some(ui) = weak.upgrade() else { return };
        if let Some(dir) = sk.borrow().list.as_ref().map(|l| l.dir.clone())
            && let Err(e) = crate::mods::open_folder(&dir)
        {
            ui.global::<AccountsState>().set_skins_message(format!("{e:#}").into());
        }
    });

    let (weak, sk, shared, dir) = (ui.as_weak(), skins_state.clone(), online.clone(), data.to_owned());
    state.on_skins_accept(move || {
        let Some(ui) = weak.upgrade() else { return };
        let s = ui.global::<AccountsState>();
        let Ok(i) = usize::try_from(s.get_skin_index()) else { return };
        let Some(skin) = sk.borrow().list.as_ref().and_then(|l| l.skins.get(i).cloned()) else { return };
        s.set_skins_busy(true);
        s.set_skins_message("".into());
        let (shared2, dir) = (shared.clone(), dir.clone());
        let upload = skin.clone();
        spawn(&ui, move || {
            let mut guard = shared2.lock().unwrap_or_else(|e| e.into_inner());
            match guard.as_mut() {
                Some(o) => block_on(o.upload_skin(&upload.path, upload.model.as_str(), &upload.cape_id)).map(|()| o.account().profile.skin.url.clone()),
                None => Err(anyhow::anyhow!("The account is not ready yet.")),
            }
        }, move |ui, result| {
            let sk = SKINS.with(Rc::clone);
            let s = ui.global::<AccountsState>();
            s.set_skins_busy(false);
            match result {
                // skin->setURL(...): the uploaded file is the account's skin now.
                Ok(url) => {
                    if let Some(list) = sk.borrow_mut().list.as_mut() {
                        if let Some(entry) = list.get_mut(&skin.name()) {
                            entry.url = url;
                        }
                        let _ = list.save();
                    }
                    s.set_skins_shown(false);
                    refresh(ui, &dir, None, false);
                    ui.set_status_text("Skin changed".into());
                }
                Err(e) => s.set_skins_message(format!("Failed to upload skin! {e:#}").into()),
            }
        });
    });

    let (weak, shared) = (ui.as_weak(), online.clone());
    state.on_skin_reset(move || {
        let Some(ui) = weak.upgrade() else { return };
        let s = ui.global::<AccountsState>();
        s.set_skins_busy(true);
        let shared = shared.clone();
        spawn(&ui, move || {
            let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
            match guard.as_mut() {
                Some(o) => block_on(o.reset_skin()),
                None => Err(anyhow::anyhow!("The account is not ready yet.")),
            }
        }, |ui, result| {
            let s = ui.global::<AccountsState>();
            s.set_skins_busy(false);
            match result {
                Ok(()) => {
                    s.set_skins_shown(false);
                    ui.set_status_text("Skin reset".into());
                }
                Err(e) => s.set_skins_message(format!("Failed to delete current skin! {e:#}").into()),
            }
        });
    });

    // ---- "Launch Demo" from the launch button's menu ----
    let weak = ui.as_weak();
    ui.global::<LifecycleState>().on_launch_demo(move || {
        let Some(ui) = weak.upgrade() else { return };
        ui.global::<AccountsState>().set_demo_next(true);
        ui.invoke_launch_selected();
    });

    // ---- the launch's name questions ----
    let weak = ui.as_weak();
    state.on_text_answer(move |ok| {
        let Some(ui) = weak.upgrade() else { return };
        let s = ui.global::<AccountsState>();
        s.set_text_shown(false);
        let value = s.get_text_value().trim().to_owned();
        if let Some(tx) = TEXT_REPLY.with(|r| r.borrow_mut().take()) {
            let _ = tx.send(ok.then_some(value).filter(|v| !v.is_empty()));
        }
    });
}

thread_local! {
    /// The skin manager's state; the event loop's thread only.
    static SKINS: Rc<RefCell<Skins>> = Rc::default();
    static TEXT_REPLY: RefCell<Option<oneshot::Sender<Option<String>>>> = const { RefCell::new(None) };
}

/// `EventSink::ask_text` of a launch: one question at a time; a newer one
/// cancels the older.
pub fn ask_text(ui: &MainWindow, q: TextQuestion, reply: oneshot::Sender<Option<String>>) {
    let s = ui.global::<AccountsState>();
    s.set_text_title(q.title.into());
    s.set_text_message(q.message.into());
    s.set_text_value(q.text.into());
    s.set_text_shown(true);
    let _ = ui.show();
    if let Some(old) = TEXT_REPLY.with(|r| r.borrow_mut().replace(reply)) {
        let _ = old.send(None);
    }
}

fn open_profile_setup(ui: &MainWindow, dir: &Path, id: &str, shared: &Shared) {
    let s = ui.global::<AccountsState>();
    s.set_profile_name("".into());
    s.set_profile_available(false);
    s.set_profile_message("Connecting…".into());
    s.set_profile_busy(true);
    s.set_profile_shown(true);
    let (dir, id, shared) = (dir.to_owned(), id.to_owned(), shared.clone());
    spawn(ui, move || {
        let result = block_on(account::online(Some(&dir), &id));
        result.map(|o| *shared.lock().unwrap_or_else(|e| e.into_inner()) = Some(o))
    }, |ui, result| {
        let s = ui.global::<AccountsState>();
        s.set_profile_busy(false);
        match result {
            Ok(()) => s.set_profile_message("".into()),
            Err(e) => s.set_profile_message(format!("{e:#}").into()),
        }
    });
}

fn show_skins(ui: &MainWindow, state: &Skins, in_use: &Option<usize>) {
    let Some(list) = &state.list else { return };
    let rows: Vec<SkinRow> = list
        .skins
        .iter()
        .enumerate()
        .map(|(i, s)| SkinRow { name: s.name().into(), preview: skins::preview_file(&s.path, s.model).map(|p| image(&p)).unwrap_or_default(), in_use: *in_use == Some(i) })
        .collect();
    ui.global::<AccountsState>().set_skins(ModelRc::new(VecModel::from(rows)));
}

fn select_skin(ui: &MainWindow, state: &Skins, i: usize) {
    let s = ui.global::<AccountsState>();
    let Some(skin) = state.list.as_ref().and_then(|l| l.skins.get(i)) else { return };
    s.set_skin_index(i as i32);
    s.set_skin_slim(skin.model == Model::Slim);
    s.set_skin_preview(skins::preview_file(&skin.path, skin.model).map(|p| image(&p)).unwrap_or_default());
    let cape = state.capes.iter().position(|c| *c == skin.cape_id).unwrap_or(0);
    s.set_cape_index(cape as i32);
    show_cape(ui, state, cape);
}

fn show_cape(ui: &MainWindow, state: &Skins, cape: usize) {
    let img = state.cape_files.get(cape).cloned().flatten().and_then(|p| skins::cape_preview(&p)).map(|p| image(&p)).unwrap_or_default();
    ui.global::<AccountsState>().set_cape_preview(img);
}

fn reload_skins(ui: &MainWindow, sk: &Rc<RefCell<Skins>>, shared: &Shared) {
    let guard = shared.lock().unwrap_or_else(|e| e.into_inner());
    let Some(o) = guard.as_ref() else { return };
    let dir = match sk.borrow().list.as_ref() {
        Some(l) => l.dir.clone(),
        None => return,
    };
    match SkinList::load(&dir, o.account()) {
        Ok(list) => {
            let selected = list.account_skin(o.account());
            sk.borrow_mut().list = Some(list);
            show_skins(ui, &sk.borrow(), &selected);
            ui.global::<AccountsState>().set_skin_index(-1);
        }
        Err(e) => ui.global::<AccountsState>().set_skins_message(format!("{e:#}").into()),
    }
}
