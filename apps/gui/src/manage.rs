//! Copying, renaming and deleting the selected instance, over `bora_engine::manage`.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use bora_engine::manage::{self, COPY_OPTIONS, Trashed};
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::downloads::Selected;
use crate::{MainWindow, ManageAction, ManageOption};

/// Shows the instance with this id, or none.
pub type Select = Rc<dyn Fn(Option<&str>)>;

#[derive(Default)]
struct State {
    /// The instance the dialog is about.
    id: String,
    /// There is no trash; the next confirmation deletes for good.
    permanent: bool,
    trashed: Vec<Trashed>,
}

fn open(ui: &MainWindow, dir: &Path, instance: &Selected, action: ManageAction) -> anyhow::Result<()> {
    let (title, confirm) = match action {
        ManageAction::Copy => ("Copy", "Copy"),
        ManageAction::Rename => ("Rename", "Rename"),
        ManageAction::Delete => ("Delete", "Move to trash"),
    };
    let options: Vec<ManageOption> = match action {
        ManageAction::Copy => COPY_OPTIONS.iter().map(|o| ManageOption { label: o.0.into(), checked: true }).collect(),
        ManageAction::Rename => vec![ManageOption { label: "Also rename the folder".into(), checked: manage::renames_folder(Some(dir))? }],
        ManageAction::Delete => Vec::new(),
    };
    let mut message = String::new();
    if action == ManageAction::Delete {
        message = "The instance will be moved to the trash, with its worlds.".into();
        // on_actionDeleteInstance_triggered: " and its %n registered shortcut(s)"
        match manage::shortcut_count(Some(dir), &instance.id)? {
            0 => {}
            1 => message += "\nIts registered shortcut goes too.",
            n => message += &format!("\nIts {n} registered shortcuts go too."),
        }
        let linked = manage::linked(Some(dir), &instance.id)?;
        if !linked.is_empty() {
            message += &format!("\nThese instances may use its files and could break: {}", linked.join(", "));
        }
    }
    ui.set_manage_action(action);
    ui.set_manage_title(format!("{title} {}", instance.name).into());
    ui.set_manage_confirm(confirm.into());
    ui.set_manage_message(message.into());
    ui.set_manage_options(ModelRc::new(VecModel::from(options)));
    ui.set_manage_name(instance.name.as_str().into());
    ui.set_manage_group(manage::group(Some(dir), &instance.id)?.unwrap_or_default().into());
    ui.set_show_manage(true);
    Ok(())
}

/// `select` takes the id of the instance to show, and reloads the list.
pub fn setup(ui: &MainWindow, data: &Path, selected: impl Fn() -> Option<Selected> + 'static, select: Select) {
    let state: Rc<RefCell<State>> = Rc::default();

    let (weak, shared, dir) = (ui.as_weak(), state.clone(), data.to_owned());
    ui.on_open_manage(move |action| {
        let (Some(ui), Some(instance)) = (weak.upgrade(), selected()) else { return };
        if instance.running || ui.get_download_busy() {
            ui.set_status_text(if instance.running { "Close the game first" } else { "Wait for the download to finish first" }.into());
            return;
        }
        if let Err(e) = open(&ui, &dir, &instance, action) {
            ui.set_status_text(format!("{e:#}").into());
        }
        let mut state = shared.borrow_mut();
        (state.id, state.permanent) = (instance.id, false);
    });

    let (weak, shared, dir, show) = (ui.as_weak(), state.clone(), data.to_owned(), select.clone());
    ui.on_accept_manage(move || {
        let Some(ui) = weak.upgrade() else { return };
        let id = shared.borrow().id.clone();
        let options: Vec<bool> = ui.get_manage_options().iter().map(|o| o.checked).collect();
        let name = ui.get_manage_name();
        // The instance to show, and what happened.
        let result = match ui.get_manage_action() {
            ManageAction::Copy => return copy(&ui, &dir, id, options, show.clone()),
            ManageAction::Rename => manage::rename(Some(&dir), &id, &name, options[0]).map(|id| (Some(id), format!("Renamed to {}", name.trim()))),
            ManageAction::Delete if shared.borrow().permanent => manage::delete(Some(&dir), &id).map(|()| (None, "Instance deleted".to_owned())),
            ManageAction::Delete => match manage::trash(Some(&dir), &id) {
                Ok(trashed) => {
                    shared.borrow_mut().trashed.push(trashed);
                    ui.set_can_undo_delete(manage::CAN_RESTORE);
                    Ok((None, "Instance moved to the trash".to_owned()))
                }
                Err(e) => {
                    shared.borrow_mut().permanent = true;
                    ui.set_manage_confirm("Delete permanently".into());
                    ui.set_manage_message(format!("It could not be moved to the trash: {e:#}\nDeleting it permanently cannot be undone.").into());
                    return;
                }
            },
        };
        finish(&ui, result, &*show);
    });

    let (weak, dir) = (ui.as_weak(), data.to_owned());
    ui.on_undo_delete(move || {
        let Some(ui) = weak.upgrade() else { return };
        let mut state = state.borrow_mut();
        let Some(trashed) = state.trashed.pop() else { return };
        match manage::restore(Some(&dir), &trashed) {
            Ok(()) => {
                select(Some(&trashed.id));
                ui.set_status_text("Instance restored".into());
            }
            Err(e) => {
                ui.set_status_text(format!("Not restored: {e:#}").into());
                state.trashed.push(trashed);
            }
        }
        ui.set_can_undo_delete(!state.trashed.is_empty());
    });
}

fn finish(ui: &MainWindow, result: anyhow::Result<(Option<String>, String)>, select: &dyn Fn(Option<&str>)) {
    match result {
        Ok((id, message)) => {
            ui.set_show_manage(false);
            select(id.as_deref());
            ui.set_status_text(message.into());
        }
        Err(e) => ui.set_manage_message(format!("{e:#}").into()),
    }
}

fn copy(ui: &MainWindow, dir: &Path, id: String, options: Vec<bool>, select: Select) {
    let Ok(keep) = options.try_into() else { return };
    let (name, group) = (ui.get_manage_name().to_string(), ui.get_manage_group().to_string());
    ui.set_manage_busy(true);
    ui.set_manage_message("Copying…".into());
    let (tx, rx) = tokio::sync::oneshot::channel();
    let (weak, dir): (_, PathBuf) = (ui.as_weak(), dir.to_owned());
    std::thread::spawn(move || {
        let mut files = 0;
        let mut copied = || {
            files += 1;
            if files % 100 == 0 {
                let _ = weak.upgrade_in_event_loop(move |ui| ui.set_manage_message(format!("Copying… {files} files").into()));
            }
        };
        tx.send(manage::copy(Some(&dir), &id, &name, &group, keep, &mut copied).map(|id| (Some(id), format!("Created {}", name.trim()))))
    });
    let weak = ui.as_weak();
    let _ = slint::spawn_local(async move {
        let (result, Some(ui)) = (rx.await, weak.upgrade()) else { return };
        ui.set_manage_busy(false);
        finish(&ui, result.unwrap_or_else(|_| Err(anyhow::anyhow!("copying stopped unexpectedly"))), &*select);
    });
}
