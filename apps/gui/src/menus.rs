//! The Folders menu and the instance actions of `ui/MainWindow.cpp` that have
//! no dialog of their own: open the instance's folder, kill it, change its
//! group. Over `bora_engine::folders` and `bora_engine::groups`.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use bora_engine::CancellationToken;
use bora_engine::folders::Folder;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::downloads::Selected;
use crate::{FolderEntry, MainWindow, MenusState};

/// The running game's kill switch, set by the launch.
pub type Kill = Rc<RefCell<Option<CancellationToken>>>;

/// The Folders entries' source texts in `ui/MainWindow.ui` (with mnemonics),
/// for the translations.
fn prism_text(folder: Folder) -> &'static str {
    match folder {
        Folder::LauncherData => "Launcher &Data",
        Folder::Logs => "Launcher &Logs",
        Folder::Instances => "I&nstances",
        Folder::Template => "Instance &Template",
        Folder::Icons => "Instance &Icons",
        Folder::CentralMods => "&Mods (Quick Access)",
        Folder::Skins => "&Skins",
        Folder::Java => "&Auto Downloaded Java",
        Folder::WidgetThemes => "&Widget Themes",
        Folder::IconThemes => "I&con Themes",
        Folder::CatPacks => "&Cat Packs",
    }
}

/// Sets the Folders entries in the language in use.
pub fn relabel(ui: &MainWindow) {
    let entries: Vec<FolderEntry> = Folder::ALL.iter().map(|f| FolderEntry { label: crate::i18n::tr("MainWindow", prism_text(*f)).into(), separator_after: f.separator_after() }).collect();
    ui.global::<MenusState>().set_folders(ModelRc::new(VecModel::from(entries)));
}

/// `refresh` reloads the list after a group change.
pub fn setup(ui: &MainWindow, data: &Path, selected: impl Fn() -> Option<Selected> + 'static, kill: Kill, refresh: Rc<dyn Fn()>) {
    let menus = ui.global::<MenusState>();
    relabel(ui);
    let selected = Rc::new(selected);

    let (weak, dir) = (ui.as_weak(), data.to_owned());
    menus.on_open_folder(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let Some(folder) = usize::try_from(i).ok().and_then(|i| Folder::ALL.get(i).copied()) else { return };
        let result = bora_engine::folders::prepare(Some(&dir), folder).and_then(|p| crate::mods::open_folder(&p).map_err(Into::into));
        if let Err(e) = result {
            ui.set_status_text(format!("{e:#}").into());
        }
    });

    let (weak, dir, picked) = (ui.as_weak(), data.to_owned(), selected.clone());
    menus.on_open_instance_folder(move || {
        let (Some(ui), Some(instance)) = (weak.upgrade(), picked()) else { return };
        let result = bora_engine::folders::instance(Some(&dir), &instance.id).and_then(|p| crate::mods::open_folder(&p).map_err(Into::into));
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
        let groups = bora_engine::groups::choices(Some(&dir)).unwrap_or_default();
        let group = bora_engine::manage::group(Some(&dir), &instance.id).ok().flatten().unwrap_or_default();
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
        let name = bora_engine::groups::simplified(&menus.get_group());
        match bora_engine::groups::set_group(Some(&dir), &current.borrow(), &name) {
            Ok(()) => {
                menus.set_show_group(false);
                refresh();
                ui.set_status_text(if name.is_empty() { "Moved to no group".to_owned() } else { format!("Moved to the group {name}") }.into());
            }
            Err(e) => ui.set_status_text(format!("{e:#}").into()),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_texts_are_prisms_with_mnemonics() {
        for f in Folder::ALL {
            assert_eq!(bora_qm::strip_mnemonics(prism_text(f)), f.label());
        }
    }
}
