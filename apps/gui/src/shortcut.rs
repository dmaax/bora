//! The "Create shortcut" dialog (`ui/dialogs/CreateShortcutDialog.cpp`), over
//! `bora_engine::shortcuts`.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use bora_engine::shortcuts::{self, Locations, Platform, Request, Target};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::downloads::Selected;
use crate::{MainWindow, ShortcutState};

#[derive(Default)]
struct State {
    id: String,
    instance_name: String,
    targets: Vec<Target>,
    world_names: Vec<String>,
    accounts: Vec<String>,
    locations: Option<Locations>,
}

fn strings(list: impl IntoIterator<Item = String>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(list.into_iter().map(SharedString::from).collect::<Vec<_>>()))
}

/// The dialog's "Save To" choices.
fn targets(locations: &Locations, flatpak: bool) -> Vec<Target> {
    let mut out = Vec::new();
    if !flatpak {
        if locations.desktop.is_some() {
            out.push(Target::Desktop);
        }
        if locations.applications.is_some() {
            out.push(Target::Applications);
        }
    }
    out.push(Target::Other);
    out
}

fn label(target: Target) -> &'static str {
    match target {
        Target::Desktop => "Desktop",
        Target::Applications => "Applications",
        Target::Other => "Other...",
    }
}

pub fn setup(ui: &MainWindow, data: &Path, selected: impl Fn() -> Option<Selected> + 'static, icons: crate::icons::Shared) {
    let state: Rc<RefCell<State>> = Rc::default();
    let global = ui.global::<ShortcutState>();

    let (weak, shared, dir) = (ui.as_weak(), state.clone(), data.to_owned());
    global.on_open(move || {
        let (Some(ui), Some(instance)) = (weak.upgrade(), selected()) else { return };
        let dialog = ui.global::<ShortcutState>();
        let locations = Locations::current();
        let targets = targets(&locations, shortcuts::is_flatpak());
        let key = bora_engine::instances::list(Some(&dir)).ok().and_then(|l| l.into_iter().find(|l| l.id == instance.id)).map(|l| l.icon_key).unwrap_or_default();
        dialog.set_icon(icons.borrow_mut().image(&key));
        dialog.set_instance_name(instance.name.as_str().into());
        dialog.set_places(strings(targets.iter().map(|t| label(*t).to_owned())));
        dialog.set_place(0);
        dialog.set_name("".into());
        // Populate accounts: the default one is selected.
        let accounts = bora_engine::account::accounts(Some(&dir)).unwrap_or_default();
        dialog.set_account(accounts.iter().position(|(_, default)| *default).unwrap_or(0) as i32);
        dialog.set_override_account(false);
        let names: Vec<String> = accounts.into_iter().map(|(n, _)| n).collect();
        dialog.set_accounts(strings(names.clone()));
        // Populate worlds: "World Name [Game Mode] - Last Played: DateTime".
        let worlds = if shortcuts::joins_worlds(Some(&dir), &instance.id) { bora_engine::worlds::list(Some(&dir), &instance.id).unwrap_or_default() } else { Vec::new() };
        dialog.set_worlds(strings(worlds.iter().map(|w| format!("{} [{}] - Last Played: {}", w.name, w.game_mode, w.last_played()))));
        dialog.set_world_names(strings(worlds.iter().map(|w| w.name.clone())));
        dialog.set_world(if worlds.is_empty() { -1 } else { 0 });
        dialog.set_join(false);
        dialog.set_join_world(!worlds.is_empty());
        dialog.set_server("".into());
        dialog.set_message("".into());
        dialog.set_show(true);
        *shared.borrow_mut() = State {
            id: instance.id,
            instance_name: instance.name,
            targets,
            world_names: worlds.into_iter().map(|w| w.name).collect(),
            accounts: names,
            locations: Some(locations),
        };
    });

    let (weak, dir) = (ui.as_weak(), data.to_owned());
    global.on_accept(move || {
        let Some(ui) = weak.upgrade() else { return };
        let dialog = ui.global::<ShortcutState>();
        let state = state.borrow();
        match create(&dialog, &state, &dir) {
            Ok(Some(message)) => {
                dialog.set_show(false);
                ui.set_status_text(message.into());
            }
            Ok(None) => {} // the file dialog was cancelled
            Err(e) => dialog.set_message(format!("{e:#}").into()),
        }
    });
}

/// `CreateShortcutDialog::createShortcut`; `None` when no file was chosen.
fn create(dialog: &ShortcutState, state: &State, dir: &Path) -> anyhow::Result<Option<String>> {
    let platform = Platform::current();
    let locations = state.locations.clone().unwrap_or_else(Locations::current);
    let mut what = "instance";
    let mut extra = Vec::new();
    let mut name = state.instance_name.clone();
    if dialog.get_join() {
        let world = usize::try_from(dialog.get_world()).ok().and_then(|i| state.world_names.get(i));
        if dialog.get_join_world() {
            let world = world.ok_or_else(|| anyhow::anyhow!("choose a world"))?;
            what = "world";
            extra = vec!["--world".to_owned(), world.clone()];
            name = format!("{name} - {world}");
        } else {
            let server = dialog.get_server().to_string();
            what = "server";
            name = format!("{name} - Server {server}");
            extra = vec!["--server".to_owned(), server];
        }
    }
    let typed = dialog.get_name().to_string();
    if !typed.is_empty() {
        name = typed;
    }
    if dialog.get_override_account()
        && let Some(account) = usize::try_from(dialog.get_account()).ok().and_then(|i| state.accounts.get(i))
    {
        extra.extend(["--profile".to_owned(), account.clone()]);
    }
    let target = usize::try_from(dialog.get_place()).ok().and_then(|i| state.targets.get(i).copied()).unwrap_or(Target::Other);
    let file: PathBuf = match target {
        Target::Other => {
            let suggested = shortcuts::suggested_other(platform, &locations, &name);
            let mut picker = rfd::FileDialog::new().set_title("Create Shortcut");
            if let Some(folder) = suggested.parent() {
                picker = picker.set_directory(folder);
            }
            if let Some(file) = suggested.file_name() {
                picker = picker.set_file_name(file.to_string_lossy());
            }
            let ext = platform.extension().trim_start_matches('.');
            if !ext.is_empty() {
                picker = picker.add_filter("Desktop Entries", &[ext]);
            }
            let Some(chosen) = picker.save_file() else { return Ok(None) };
            shortcuts::strip_extension(platform, &chosen)
        }
        _ => shortcuts::file_path(platform, &locations, target, &name)?,
    };
    let env = |k: &str| std::env::var(k).ok();
    let app = shortcuts::launcher_path(&std::env::current_exe()?, &env)?;
    let request = Request { name, icon_key: String::new(), extra_args: extra, target };
    shortcuts::create(Some(dir), &state.id, &request, &file, &app)?;
    Ok(Some(match target {
        Target::Desktop => format!("Created a shortcut to this {what} on your desktop!"),
        Target::Applications => format!("Created a shortcut to this {what} in your applications folder!"),
        Target::Other => format!("Created a shortcut to this {what}!"),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_targets_like_prism() {
        let all = Locations { desktop: Some("/d".into()), applications: Some("/a".into()) };
        assert_eq!(targets(&all, false), [Target::Desktop, Target::Applications, Target::Other]);
        assert_eq!(targets(&all, true), [Target::Other]);
        assert_eq!(targets(&Locations { desktop: None, applications: Some("/a".into()) }, false), [Target::Applications, Target::Other]);
    }
}
