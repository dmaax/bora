//! The mods tab, over `bora_engine::mods`.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use bora_engine::mods::{self, Folder, Mod};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::downloads::Selected;
use crate::{MainWindow, ModAction, ModRow};

#[derive(Default)]
struct State {
    /// The instance whose mods are shown.
    instance: String,
    folders: Vec<Folder>,
    folder: Option<Folder>,
    mods: Vec<Mod>,
    /// The file the dialog asks about.
    asked: String,
    /// There is no trash; the next confirmation deletes for good.
    permanent: bool,
}

type Shared = Rc<RefCell<State>>;

fn provider(id: &str) -> &str {
    match id {
        "modrinth" => "Modrinth",
        "curseforge" => "CurseForge",
        other => other,
    }
}

fn refresh(ui: &MainWindow, state: &mut State, dir: &Path, instance: Option<Selected>) {
    let id = instance.map(|i| i.id).unwrap_or_default();
    let chosen = usize::try_from(ui.get_mod_folder()).ok().and_then(|i| state.folders.get(i)).copied().or(state.folder);
    let mut error = None;
    let folders = if id.is_empty() { Ok(Vec::new()) } else { mods::folders(Some(dir), &id) };
    let folders = folders.unwrap_or_else(|e| {
        error = Some(e);
        Vec::new()
    });
    let index = folders.iter().position(|f| Some(*f) == chosen).unwrap_or(0);
    if folders != state.folders {
        let labels: Vec<SharedString> = folders.iter().map(|f| f.label().into()).collect();
        ui.set_mod_folders(ModelRc::new(VecModel::from(labels)));
    }
    ui.set_mod_folder(index as i32);
    let folder = folders.get(index).copied();
    let found = folder.map_or(Ok(Vec::new()), |f| mods::list(Some(dir), &id, f));
    let found = found.unwrap_or_else(|e| {
        error = Some(e);
        Vec::new()
    });
    if (&id, &folder, &found) != (&state.instance, &state.folder, &state.mods) {
        ui.set_mod_selected(-1);
    }
    let row = |m: &Mod| ModRow {
        name: m.name.as_str().into(),
        file_name: m.file_name.as_str().into(),
        version: m.version.as_str().into(),
        provider: provider(&m.provider).into(),
        enabled: m.enabled,
        is_folder: m.is_folder,
    };
    ui.set_mods(ModelRc::new(VecModel::from(found.iter().map(row).collect::<Vec<_>>())));
    // Downloads and updates go into the mods folder.
    ui.set_mods_can_download(folder == Some(Folder::Mods));
    let empty = match folder {
        Some(f) if found.is_empty() => format!("No {}", f.label().to_lowercase()),
        _ => String::new(),
    };
    ui.set_mods_message(error.map_or(empty, |e| format!("{e:#}")).into());
    (state.instance, state.folders, state.folder, state.mods) = (id, folders, folder, found);
}

/// Opens a folder in the system's file manager.
pub(crate) fn open_folder(path: &Path) -> std::io::Result<()> {
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let mut child = std::process::Command::new(program).arg(path).spawn()?;
    // Reaps it; the file manager may keep running.
    std::thread::spawn(move || child.wait());
    Ok(())
}

fn add(ui: &MainWindow, state: &Shared, dir: &Path, files: Vec<PathBuf>) {
    let (instance, folder) = {
        let state = state.borrow();
        (state.instance.clone(), state.folder)
    };
    let Some(folder) = folder.filter(|_| !instance.is_empty()) else { return };
    let text = match mods::add(Some(dir), &instance, folder, &files) {
        Ok(failed) if failed.is_empty() => format!("Added {} file(s)", files.len()),
        Ok(failed) => {
            let names: Vec<String> = failed.iter().map(|(f, e)| format!("{}: {e}", f.file_name().unwrap_or_default().to_string_lossy())).collect();
            format!("Could not add {}", names.join("; "))
        }
        Err(e) => format!("{e:#}"),
    };
    ui.invoke_mod_action(ModAction::Refresh);
    ui.set_status_text(text.into());
}

pub fn setup(ui: &MainWindow, data: &Path, selected: impl Fn() -> Option<Selected> + Clone + 'static) {
    let state = Shared::default();

    let (weak, shared, dir, current) = (ui.as_weak(), state.clone(), data.to_owned(), selected.clone());
    ui.on_mod_action(move |action| {
        let Some(ui) = weak.upgrade() else { return };
        match action {
            ModAction::Refresh => refresh(&ui, &mut shared.borrow_mut(), &dir, current()),
            ModAction::Download => ui.invoke_open_download(true),
            ModAction::Update => ui.invoke_open_updates(true),
            ModAction::OpenFolder => {
                let state = shared.borrow();
                let Some(folder) = state.folder else { return };
                // `DesktopServices::openPath(dir, true)` creates it first.
                let result = mods::path(Some(&dir), &state.instance, folder)
                    .and_then(|path| {
                        std::fs::create_dir_all(&path)?;
                        Ok(path)
                    })
                    .and_then(|path| Ok(open_folder(&path)?));
                if let Err(e) = result {
                    ui.set_status_text(format!("Could not open the folder: {e:#}").into());
                }
            }
            ModAction::Add => {
                let Some(folder) = shared.borrow().folder else { return };
                let (weak, shared, dir) = (ui.as_weak(), shared.clone(), dir.clone());
                let title = format!("Select {}", folder.label());
                slint::spawn_local(async move {
                    let picked = rfd::AsyncFileDialog::new().set_title(title).pick_files().await;
                    let files: Vec<PathBuf> = picked.unwrap_or_default().iter().map(|f| f.path().to_owned()).collect();
                    if let Some(ui) = weak.upgrade()
                        && !files.is_empty()
                    {
                        add(&ui, &shared, &dir, files);
                    }
                })
                .ok();
            }
            ModAction::Delete => {
                let mut state = shared.borrow_mut();
                let Some(m) = usize::try_from(ui.get_mod_selected()).ok().and_then(|i| state.mods.get(i)).cloned() else { return };
                let running = current().is_some_and(|i| i.running);
                let mut message = "The mod will be moved to the trash.".to_owned();
                if running {
                    // `ExternalResourcesPage::removeItems`
                    message.push_str("\nThe game is running: removing a mod while it runs may crash it.");
                }
                ui.set_mod_dialog_title(format!("Delete {}", m.name).into());
                ui.set_mod_dialog_confirm("Move to trash".into());
                ui.set_mod_dialog_message(message.into());
                ui.set_show_mod_dialog(true);
                (state.asked, state.permanent) = (m.file_name, false);
            }
        }
    });

    let (weak, shared, dir, current) = (ui.as_weak(), state.clone(), data.to_owned(), selected);
    ui.on_toggle_mod(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        {
            let state = shared.borrow();
            if let (Some(folder), Some(m)) = (state.folder, state.mods.get(i as usize))
                && let Err(e) = mods::toggle(Some(&dir), &state.instance, folder, &m.file_name)
            {
                ui.set_status_text(format!("{e:#}").into());
            }
        }
        // Also resets the check box after a failure.
        refresh(&ui, &mut shared.borrow_mut(), &dir, current());
    });

    let (weak, shared, dir) = (ui.as_weak(), state, data.to_owned());
    ui.on_accept_mod_dialog(move || {
        let Some(ui) = weak.upgrade() else { return };
        let mut state = shared.borrow_mut();
        let Some(folder) = state.folder else { return };
        match mods::delete(Some(&dir), &state.instance, folder, std::slice::from_ref(&state.asked), state.permanent) {
            Ok(()) => {
                drop(state);
                ui.set_show_mod_dialog(false);
                ui.invoke_mod_action(ModAction::Refresh);
            }
            Err(e) if !state.permanent => {
                state.permanent = true;
                ui.set_mod_dialog_confirm("Delete permanently".into());
                ui.set_mod_dialog_message(format!("It could not be moved to the trash: {e:#}\nDeleting it permanently cannot be undone.").into());
            }
            Err(e) => ui.set_mod_dialog_message(format!("{e:#}").into()),
        }
    });
}
