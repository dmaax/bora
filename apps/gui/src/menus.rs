//! The Folders menu and the instance actions of `ui/MainWindow.cpp` that have
//! no dialog of their own: open the instance's folder, kill it, change its
//! group. Over `rl_engine::folders` and `rl_engine::groups`.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use rl_engine::CancellationToken;
use rl_engine::folders::Folder;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::downloads::Selected;
use crate::{FolderEntry, MainWindow, MenusState};

/// The running game's kill switch, set by the launch.
pub type Kill = Rc<RefCell<Option<CancellationToken>>>;

/// `refresh` reloads the list after a group change.
pub fn setup(ui: &MainWindow, data: &Path, selected: impl Fn() -> Option<Selected> + 'static, kill: Kill, refresh: Rc<dyn Fn()>) {
    let menus = ui.global::<MenusState>();
    let entries: Vec<FolderEntry> = Folder::ALL.iter().map(|f| FolderEntry { label: f.label().into(), separator_after: f.separator_after() }).collect();
    menus.set_folders(ModelRc::new(VecModel::from(entries)));
    let selected = Rc::new(selected);

    let (weak, dir) = (ui.as_weak(), data.to_owned());
    menus.on_open_folder(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let Some(folder) = usize::try_from(i).ok().and_then(|i| Folder::ALL.get(i).copied()) else { return };
        let result = rl_engine::folders::prepare(Some(&dir), folder).and_then(|p| crate::mods::open_folder(&p).map_err(Into::into));
        if let Err(e) = result {
            ui.set_status_text(format!("{e:#}").into());
        }
    });

    let (weak, dir, picked) = (ui.as_weak(), data.to_owned(), selected.clone());
    menus.on_open_instance_folder(move || {
        let (Some(ui), Some(instance)) = (weak.upgrade(), picked()) else { return };
        let result = rl_engine::folders::instance(Some(&dir), &instance.id).and_then(|p| crate::mods::open_folder(&p).map_err(Into::into));
        if let Err(e) = result {
            ui.set_status_text(format!("{e:#}").into());
        }
    });

    let weak = ui.as_weak();
    menus.on_kill(move || {
        // Application::kill: the launch task is aborted.
        if let Some(token) = kill.borrow().as_ref() {
            token.cancel();
            if let Some(ui) = weak.upgrade() {
                ui.set_status_text("Killing the game…".into());
            }
        }
    });

    // The instance "Change Group…" is about.
    let current: Rc<RefCell<String>> = Rc::default();
    let (weak, dir, picked, shared) = (ui.as_weak(), data.to_owned(), selected, current.clone());
    menus.on_open_group(move || {
        let (Some(ui), Some(instance)) = (weak.upgrade(), picked()) else { return };
        let menus = ui.global::<MenusState>();
        let groups = rl_engine::groups::choices(Some(&dir)).unwrap_or_default();
        let group = rl_engine::manage::group(Some(&dir), &instance.id).ok().flatten().unwrap_or_default();
        menus.set_group_title(format!("Group of {}", instance.name).into());
        menus.set_groups(ModelRc::new(VecModel::from(groups.into_iter().filter(|g| !g.is_empty()).map(SharedString::from).collect::<Vec<_>>())));
        menus.set_group(group.into());
        menus.set_show_group(true);
        *shared.borrow_mut() = instance.id;
    });

    let (weak, dir) = (ui.as_weak(), data.to_owned());
    menus.on_accept_group(move || {
        let Some(ui) = weak.upgrade() else { return };
        let menus = ui.global::<MenusState>();
        let name = rl_engine::groups::simplified(&menus.get_group());
        match rl_engine::groups::set_group(Some(&dir), &current.borrow(), &name) {
            Ok(()) => {
                menus.set_show_group(false);
                refresh();
                ui.set_status_text(if name.is_empty() { "Moved to no group".to_owned() } else { format!("Moved to the group {name}") }.into());
            }
            Err(e) => ui.set_status_text(format!("{e:#}").into()),
        }
    });
}
