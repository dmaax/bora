//! The "New…" dialog, over `rl_engine::create`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use rl_engine::create::{self, LOADERS, MINECRAFT, VersionList};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::accounts::block_on;
use crate::{MainWindow, VersionRow};

/// Version lists by component; `Err` = why one could not be loaded.
type Lists = Rc<RefCell<HashMap<&'static str, Result<VersionList, String>>>>;

fn loader(ui: &MainWindow) -> Option<(&'static str, &'static str)> {
    LOADERS.get(usize::try_from(ui.get_create_loader() - 1).ok()?).copied()
}

fn show_versions(ui: &MainWindow, lists: &Lists) {
    let lists = lists.borrow();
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
fn show_loader(ui: &MainWindow, lists: &Lists) {
    let lists = lists.borrow();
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
            }
        }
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
fn load(ui: &MainWindow, lists: &Lists, dir: &Path, uid: &'static str) {
    if matches!(lists.borrow().get(uid), Some(Ok(_))) {
        return show_loader(ui, lists);
    }
    lists.borrow_mut().remove(uid);
    show_loader(ui, lists);
    let (tx, rx) = tokio::sync::oneshot::channel();
    let dir: PathBuf = dir.to_owned();
    std::thread::spawn(move || tx.send(block_on(create::versions(Some(&dir), uid))));
    let (weak, lists) = (ui.as_weak(), lists.clone());
    let _ = slint::spawn_local(async move {
        let (Ok(list), Some(ui)) = (rx.await, weak.upgrade()) else { return };
        if uid == MINECRAFT
            && let Ok(list) = &list
            && ui.get_create_version().is_empty()
        {
            let best = list.versions.iter().find(|v| v.recommended).or(list.recommended());
            ui.set_create_version(best.map(|v| v.version.as_str().into()).unwrap_or_default());
        }
        lists.borrow_mut().insert(uid, list.map_err(|e| format!("{e:#}")));
        if uid == MINECRAFT {
            show_versions(&ui, &lists);
        }
        show_loader(&ui, &lists);
    });
}

pub fn setup(ui: &MainWindow, data: &Path) {
    let lists = Lists::default();
    let loaders: Vec<SharedString> = std::iter::once("None").chain(LOADERS.map(|l| l.1)).map(Into::into).collect();
    ui.set_create_loaders(ModelRc::new(VecModel::from(loaders)));

    let (weak, shared, dir) = (ui.as_weak(), lists.clone(), data.to_owned());
    ui.on_open_create(move || {
        let Some(ui) = weak.upgrade() else { return };
        shared.borrow_mut().clear();
        ui.set_create_versions(ModelRc::default());
        ui.set_create_version("".into());
        ui.set_create_name("".into());
        ui.set_create_query("".into());
        ui.set_create_loader(0);
        ui.set_show_create(true);
        load(&ui, &shared, &dir, MINECRAFT);
    });

    let (weak, shared) = (ui.as_weak(), lists.clone());
    ui.on_create_filter(move || {
        if let Some(ui) = weak.upgrade() {
            show_versions(&ui, &shared);
        }
    });

    let (weak, shared) = (ui.as_weak(), lists.clone());
    ui.on_create_pick(move |version| {
        if let Some(ui) = weak.upgrade() {
            ui.set_create_version(version);
            show_loader(&ui, &shared);
        }
    });

    let (weak, dir) = (ui.as_weak(), data.to_owned());
    ui.on_create_loader_changed(move || {
        let Some(ui) = weak.upgrade() else { return };
        match loader(&ui) {
            Some((uid, _)) => load(&ui, &lists, &dir, uid),
            None => show_loader(&ui, &lists),
        }
    });

    let (weak, dir) = (ui.as_weak(), data.to_owned());
    ui.on_create_instance(move || {
        use slint::Model;
        let Some(ui) = weak.upgrade() else { return };
        let version = ui.get_create_loader_versions().row_data(ui.get_create_loader_version() as usize);
        let loader = loader(&ui).zip(version.as_deref()).map(|((uid, _), version)| (uid, version));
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
