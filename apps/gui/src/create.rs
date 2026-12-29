//! The "New…" and "Version…" dialogs, over `bora_engine::create`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use bora_engine::create::{self, LOADERS, MINECRAFT, VersionList};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::accounts::block_on;
use crate::downloads::Selected;
use crate::{MainWindow, VersionRow};

/// Component and version.
type Loader = (&'static str, String);

#[derive(Default)]
struct State {
    /// Version lists by component; `Err` = why one could not be loaded.
    lists: HashMap<&'static str, Result<VersionList, String>>,
    /// The instance to change, with its version and loader.
    instance: Option<(String, String, Option<Loader>)>,
}

type Shared = Rc<RefCell<State>>;

fn loader(ui: &MainWindow) -> Option<(&'static str, &'static str)> {
    LOADERS.get(usize::try_from(ui.get_create_loader() - 1).ok()?).copied()
}

fn show_versions(ui: &MainWindow, state: &Shared) {
    let lists = &state.borrow().lists;
    let Some(Ok(list)) = lists.get(MINECRAFT) else { return };
    // `CustomPage::filterChanged`; "snapshot" includes "old_snapshot".
    let kinds = [
        ("release", ui.get_create_releases()),
        ("snapshot", ui.get_create_snapshots()),
        ("beta", ui.get_create_betas()),
        ("alpha", ui.get_create_alphas()),
        ("experiment", ui.get_create_experiments()),
    ];
    let query = ui.get_create_query().trim().to_lowercase();
    let shown = list.versions.iter().filter(|v| kinds.iter().any(|(kind, on)| *on && v.type_.contains(kind)) && v.version.to_lowercase().contains(&query));
    let rows: Vec<VersionRow> = shown
        .map(|v| VersionRow { version: v.version.as_str().into(), kind: if v.recommended { "recommended".into() } else { v.type_.replace('_', " ").into() } })
        .collect();
    ui.set_create_versions(ModelRc::new(VecModel::from(rows)));
}

/// Offers the loader's versions for the chosen Minecraft, and a name.
fn show_loader(ui: &MainWindow, state: &Shared) {
    let State { lists, instance } = &*state.borrow();
    let minecraft = ui.get_create_version();
    let (mut versions, mut selected, mut message) = (Vec::new(), 0, String::new());
    if let Some(Err(e)) = lists.get(MINECRAFT) {
        message = format!("Could not load the Minecraft versions: {e}");
    } else if !lists.contains_key(MINECRAFT) {
        message = "Loading versions…".into();
    } else if let Some((uid, name)) = loader(ui) {
        match lists.get(uid) {
            None => message = format!("Loading {name} versions…"),
            Some(Err(e)) => message = format!("Could not load the {name} versions: {e}"),
            Some(Ok(list)) => {
                let found = create::compatible(list, &minecraft);
                if found.is_empty() {
                    message = format!("{name} is not available for Minecraft {minecraft}");
                }
                selected = found.iter().position(|v| v.recommended).unwrap_or(0);
                versions = found.iter().map(|v| SharedString::from(&v.version)).collect();
                // What is installed stays, unless another is chosen.
                if let Some((_, current, Some((installed, version)))) = instance
                    && (*installed, current.as_str()) == (uid, minecraft.as_str())
                {
                    selected = versions.iter().position(|v| v == version).unwrap_or_else(|| {
                        versions.insert(0, version.into());
                        0
                    });
                    message.clear();
                }
            }
        }
    }
    if let (Some((_, current, _)), Some(Ok(list)), true) = (instance, lists.get(MINECRAFT), message.is_empty())
        && *current != minecraft.as_str()
    {
        let age = |version: &str| list.versions.iter().position(|v| v.version == version);
        message = if age(&minecraft) > age(current) {
            "This version is older: it may damage worlds. Copy the instance first.".into()
        } else {
            format!("Mods for {current} may not work. Update them afterwards.")
        };
    }
    ui.set_create_suggested_name(match loader(ui) {
        Some((_, name)) => format!("{minecraft} {name}").into(),
        None => minecraft,
    });
    ui.set_create_loader_versions(ModelRc::new(VecModel::from(versions)));
    ui.set_create_loader_version(selected as i32);
    ui.set_create_message(message.into());
}

/// Loads a version list, unless that was done since the dialog was opened.
fn load(ui: &MainWindow, state: &Shared, dir: &Path, uid: &'static str) {
    if matches!(state.borrow().lists.get(uid), Some(Ok(_))) {
        return show_loader(ui, state);
    }
    state.borrow_mut().lists.remove(uid);
    show_loader(ui, state);
    let (tx, rx) = tokio::sync::oneshot::channel();
    let dir: PathBuf = dir.to_owned();
    std::thread::spawn(move || tx.send(block_on(create::versions(Some(&dir), uid))));
    let (weak, state) = (ui.as_weak(), state.clone());
    let _ = slint::spawn_local(async move {
        let (Ok(list), Some(ui)) = (rx.await, weak.upgrade()) else { return };
        if uid == MINECRAFT
            && let Ok(list) = &list
            && ui.get_create_version().is_empty()
        {
            let best = list.versions.iter().find(|v| v.recommended).or(list.recommended());
            ui.set_create_version(best.map(|v| v.version.as_str().into()).unwrap_or_default());
        }
        state.borrow_mut().lists.insert(uid, list.map_err(|e| format!("{e:#}")));
        if uid == MINECRAFT {
            show_versions(&ui, &state);
        }
        show_loader(&ui, &state);
    });
}

pub fn setup(ui: &MainWindow, data: &Path, selected: impl Fn() -> Option<Selected> + 'static) {
    let state = Shared::default();
    let loaders: Vec<SharedString> = std::iter::once("None").chain(LOADERS.map(|l| l.1)).map(Into::into).collect();
    ui.set_create_loaders(ModelRc::new(VecModel::from(loaders)));

    let (weak, shared, dir) = (ui.as_weak(), state.clone(), data.to_owned());
    ui.on_open_create(move |new| {
        let Some(ui) = weak.upgrade() else { return };
        let mut instance = None;
        if !new {
            let Some(Selected { id, name, running }) = selected() else { return };
            if running || ui.get_download_busy() {
                ui.set_status_text(if running { "Close the game first" } else { "Wait for the download to finish first" }.into());
                return;
            }
            match create::current(Some(&dir), &id) {
                Ok((minecraft, loader)) => {
                    let loader_name = loader.as_ref().and_then(|(uid, version)| Some(format!(" {} {version}", LOADERS.iter().find(|l| l.0 == *uid)?.1)));
                    ui.set_create_title(format!("Version of {name}: {minecraft}{}", loader_name.unwrap_or_default()).into());
                    instance = Some((id, minecraft, loader));
                }
                Err(e) => return ui.set_status_text(format!("{e:#}").into()),
            }
        } else {
            ui.set_create_title("Create instance".into());
        }
        ui.set_create_changing(!new);
        ui.set_create_versions(ModelRc::default());
        ui.set_create_version(instance.as_ref().map(|i| i.1.as_str().into()).unwrap_or_default());
        ui.set_create_name("".into());
        ui.set_create_query("".into());
        let uid = instance.as_ref().and_then(|i| Some(i.2.as_ref()?.0));
        ui.set_create_loader(LOADERS.iter().position(|l| Some(l.0) == uid).map_or(0, |i| i as i32 + 1));
        *shared.borrow_mut() = State { instance, ..Default::default() };
        ui.set_show_create(true);
        load(&ui, &shared, &dir, MINECRAFT);
        if let Some(uid) = uid {
            load(&ui, &shared, &dir, uid);
        }
    });

    let (weak, shared) = (ui.as_weak(), state.clone());
    ui.on_create_filter(move || {
        if let Some(ui) = weak.upgrade() {
            show_versions(&ui, &shared);
        }
    });

    let (weak, shared) = (ui.as_weak(), state.clone());
    ui.on_create_pick(move |version| {
        if let Some(ui) = weak.upgrade() {
            ui.set_create_version(version);
            show_loader(&ui, &shared);
        }
    });

    let (weak, shared, dir) = (ui.as_weak(), state.clone(), data.to_owned());
    ui.on_create_loader_changed(move || {
        let Some(ui) = weak.upgrade() else { return };
        match loader(&ui) {
            Some((uid, _)) => load(&ui, &shared, &dir, uid),
            None => show_loader(&ui, &shared),
        }
    });

    let (weak, dir) = (ui.as_weak(), data.to_owned());
    ui.on_create_instance(move || {
        use slint::Model;
        let Some(ui) = weak.upgrade() else { return };
        let version = ui.get_create_loader_versions().row_data(ui.get_create_loader_version() as usize);
        let loader = loader(&ui).zip(version.as_deref()).map(|((uid, _), version)| (uid, version));
        let instance = state.borrow().instance.as_ref().map(|i| i.0.clone());
        if let Some(id) = instance {
            return change(&ui, &dir, id, loader.map(|(uid, version)| (uid, version.to_owned())));
        }
        let mut name = ui.get_create_name();
        if name.trim().is_empty() {
            name = ui.get_create_suggested_name();
        }
        match create::create(Some(&dir), &name, &ui.get_create_group(), &ui.get_create_version(), loader) {
            Ok(_) => {
                ui.set_show_create(false);
                ui.invoke_refresh();
                ui.set_status_text(format!("Created {}", name.trim()).into());
            }
            Err(e) => ui.set_create_message(format!("Not created: {e:#}").into()),
        }
    });
}

fn change(ui: &MainWindow, dir: &Path, id: String, loader: Option<Loader>) {
    let minecraft = ui.get_create_version().to_string();
    ui.set_create_busy(true);
    ui.set_create_message("Changing the version…".into());
    let (tx, rx) = tokio::sync::oneshot::channel();
    let dir: PathBuf = dir.to_owned();
    std::thread::spawn(move || {
        let loader = loader.as_ref().map(|(uid, version)| (*uid, version.as_str()));
        tx.send(block_on(create::change(Some(&dir), &id, &minecraft, loader)))
    });
    let weak = ui.as_weak();
    let _ = slint::spawn_local(async move {
        let (result, Some(ui)) = (rx.await, weak.upgrade()) else { return };
        ui.set_create_busy(false);
        match result.unwrap_or_else(|_| Err(anyhow::anyhow!("stopped unexpectedly"))) {
            Ok(()) => {
                ui.set_show_create(false);
                ui.invoke_refresh();
                ui.set_status_text(format!("Changed to {}", ui.get_create_suggested_name()).into());
            }
            Err(e) => ui.set_create_message(format!("Not changed: {e:#}").into()),
        }
    });
}
