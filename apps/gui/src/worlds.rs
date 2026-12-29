//! The worlds tab, over `bora_engine::worlds`.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use bora_engine::worlds::{self, World};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::downloads::Selected;
use crate::{MainWindow, ManageAction, PackAction, ToolsState, WorldAction, WorldRow};

#[derive(Default)]
struct State {
    /// The instance whose worlds are shown.
    instance: String,
    worlds: Vec<World>,
    /// What the dialog asks about.
    action: Option<WorldAction>,
    folder: String,
    /// There is no trash; the next confirmation deletes for good.
    permanent: bool,
}

type Shared = Rc<RefCell<State>>;

fn size(bytes: u64) -> String {
    match bytes as f64 / 1024.0 / 1024.0 {
        mib if mib >= 1024.0 => format!("{:.1} GiB", mib / 1024.0),
        mib => format!("{mib:.1} MiB"),
    }
}

fn show(ui: &MainWindow, state: &Shared, worlds: Vec<World>) {
    let row = |w: &World| WorldRow {
        name: w.name.as_str().into(),
        details: format!("{} · last played {} · {}", w.game_mode, w.last_played(), size(w.size)).into(),
        seed: w.seed.map(|s| s.to_string()).unwrap_or_default().into(),
    };
    ui.set_world_selected(-1);
    ui.set_worlds(ModelRc::new(VecModel::from(worlds.iter().map(row).collect::<Vec<_>>())));
    state.borrow_mut().worlds = worlds;
}

/// Runs `work` in the background, then `done` with the window.
pub fn spawn<T: Send + 'static>(ui: &MainWindow, work: impl FnOnce() -> anyhow::Result<T> + Send + 'static, done: impl FnOnce(MainWindow, anyhow::Result<T>) + 'static) {
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || tx.send(work()));
    let weak = ui.as_weak();
    let _ = slint::spawn_local(async move {
        let (result, Some(ui)) = (rx.await, weak.upgrade()) else { return };
        done(ui, result.unwrap_or_else(|_| Err(anyhow::anyhow!("stopped unexpectedly"))));
    });
}

fn refresh(ui: &MainWindow, state: &Shared, dir: &Path, instance: Option<Selected>) {
    let id = instance.map(|i| i.id).unwrap_or_default();
    if state.borrow().instance != id {
        state.borrow_mut().instance = id.clone();
        show(ui, state, Vec::new());
    }
    ui.set_worlds_message("".into());
    if id.is_empty() {
        return;
    }
    let (dir, state, wanted) = (dir.to_owned(), state.clone(), id.clone());
    spawn(ui, move || worlds::list(Some(&dir), &id), move |ui, worlds| {
        // Another instance may have been selected since.
        if state.borrow().instance != wanted {
            return;
        }
        match worlds {
            Ok(worlds) => {
                ui.set_worlds_message(if worlds.is_empty() { "No worlds" } else { "" }.into());
                show(&ui, &state, worlds);
            }
            Err(e) => ui.set_worlds_message(format!("{e:#}").into()),
        }
    });
}

fn ask(ui: &MainWindow, state: &Shared, action: WorldAction) {
    let mut state = state.borrow_mut();
    let Some(world) = usize::try_from(ui.get_world_selected()).ok().and_then(|i| state.worlds.get(i)).cloned() else { return };
    let (title, confirm, message) = match action {
        WorldAction::Copy => ("Copy", "Copy", ""),
        WorldAction::Rename => ("Rename", "Rename", ""),
        WorldAction::BackUp => ("Back up", "Back up", "A zip file will be saved in the instance's backups folder. Import it to restore the world."),
        _ => ("Delete", "Move to trash", "The world will be moved to the trash."),
    };
    let names = matches!(action, WorldAction::Copy | WorldAction::Rename);
    ui.set_world_dialog_kind(if names { ManageAction::Rename } else { ManageAction::Delete });
    ui.set_world_dialog_title(format!("{title} {}", world.name).into());
    ui.set_world_dialog_confirm(confirm.into());
    ui.set_world_dialog_message(message.into());
    ui.set_world_dialog_name(world.name.into());
    ui.set_show_world_dialog(true);
    (state.action, state.folder, state.permanent) = (Some(action), world.folder, false);
}

/// Does what the dialog asked about, or imports `archive`.
fn run(ui: &MainWindow, state: &Shared, dir: &Path, archive: Option<PathBuf>) {
    let (action, id, folder, permanent) = {
        let state = state.borrow();
        let action = if archive.is_some() { Some(WorldAction::Import) } else { state.action };
        (action, state.instance.clone(), state.folder.clone(), state.permanent)
    };
    let Some(action) = action else { return };
    let (dir, name) = (dir.to_owned(), ui.get_world_dialog_name().to_string());
    ui.set_world_dialog_busy(true);
    ui.set_world_dialog_message("Working…".into());
    let work = move || {
        let dir = Some(dir.as_path());
        Ok(match action {
            WorldAction::Copy => worlds::copy(dir, &id, &folder, &name).map(|()| "World copied".to_owned())?,
            WorldAction::Rename => worlds::rename(dir, &id, &folder, &name).map(|()| "World renamed".to_owned())?,
            WorldAction::BackUp => format!("Saved {}", worlds::back_up(dir, &id, &folder)?.display()),
            WorldAction::Delete => worlds::delete(dir, &id, &folder, permanent).map(|()| "World deleted".to_owned())?,
            WorldAction::Import => worlds::import(dir, &id, &archive.unwrap_or_default()).map(|()| "World imported".to_owned())?,
            WorldAction::Refresh => String::new(),
        })
    };
    let state = state.clone();
    spawn(ui, work, move |ui, result| {
        ui.set_world_dialog_busy(false);
        // Even a failure may have changed something.
        ui.invoke_world_action(WorldAction::Refresh);
        ui.invoke_pack_action(PackAction::Refresh);
        match result {
            Ok(message) => {
                ui.set_show_world_dialog(false);
                ui.set_status_text(message.into());
            }
            Err(e) if action == WorldAction::Delete && !permanent => {
                state.borrow_mut().permanent = true;
                ui.set_world_dialog_confirm("Delete permanently".into());
                ui.set_world_dialog_message(format!("It could not be moved to the trash: {e:#}\nDeleting it permanently cannot be undone.").into());
            }
            Err(e) if action == WorldAction::Import => {
                ui.set_show_world_dialog(false);
                ui.set_status_text(format!("Not imported: {e:#}").into());
            }
            Err(e) => ui.set_world_dialog_message(format!("{e:#}").into()),
        }
    });
}

pub fn setup(ui: &MainWindow, data: &Path, selected: impl Fn() -> Option<Selected> + Clone + 'static) {
    let state = Shared::default();
    let picked = selected.clone();

    let (weak, shared, dir) = (ui.as_weak(), state.clone(), data.to_owned());
    ui.on_world_action(move |action| {
        let Some(ui) = weak.upgrade() else { return };
        let instance = selected();
        if action == WorldAction::Refresh {
            return refresh(&ui, &shared, &dir, instance);
        }
        if instance.is_none_or(|i| i.running) {
            ui.set_status_text("Close the game before changing its worlds".into());
            return;
        }
        if action != WorldAction::Import {
            return ask(&ui, &shared, action);
        }
        let (weak, shared, dir, selected) = (ui.as_weak(), shared.clone(), dir.clone(), selected.clone());
        let id = shared.borrow().instance.clone();
        let _ = slint::spawn_local(async move {
            let picked = rfd::AsyncFileDialog::new().set_title("Choose world").add_filter("Zip file", &["zip"]).pick_file().await;
            let (Some(file), Some(ui)) = (picked, weak.upgrade()) else { return };
            // Meanwhile, the window could be used.
            if !selected().is_some_and(|i| i.id == id && !i.running) || ui.get_show_world_dialog() {
                return;
            }
            ui.set_world_dialog_kind(ManageAction::Delete);
            ui.set_world_dialog_title("Import world".into());
            ui.set_world_dialog_confirm("Import".into());
            ui.set_show_world_dialog(true);
            run(&ui, &shared, &dir, Some(file.path().to_owned()));
        });
    });

    // WorldListPage::launchWorldTool
    let (weak, shared, dir) = (ui.as_weak(), state.clone(), data.to_owned());
    ui.global::<ToolsState>().on_launch_world_tool(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let state = shared.borrow();
        let Some(world) = usize::try_from(ui.get_world_selected()).ok().and_then(|w| state.worlds.get(w)) else { return };
        let Some((name, command)) = bora_engine::tools::world_tool_names(Some(&dir)).ok().and_then(|t| t.into_iter().nth(i as usize)) else { return };
        // worldSafetyNagQuestion: Prism asks; here a running game refuses (D-043).
        if picked().is_none_or(|p| p.running) {
            ui.set_status_text(format!("{name}: changing a world while Minecraft is running is potentially unsafe. Close the game first.").into());
            return;
        }
        let text = match bora_engine::tools::launch_world_tool(Some(&dir), &state.instance, &world.folder, &command) {
            Ok(()) => format!("Started {name}"),
            Err(e) => format!("Tool failed to start! {e:#}"),
        };
        ui.set_status_text(text.into());
    });

    let (weak, dir) = (ui.as_weak(), data.to_owned());
    ui.on_accept_world_dialog(move || {
        if let Some(ui) = weak.upgrade() {
            run(&ui, &state, &dir, None);
        }
    });
}
