//! The "Components…" dialog of an instance (Prism's version page), over
//! `bora_engine::components`.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use bora_engine::components::{self, Component, ProblemSeverity};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::downloads::Selected;
use crate::{ComponentAction, ComponentRow, ComponentsState, MainWindow};

#[derive(Default)]
struct State {
    instance: String,
    rows: Vec<Component>,
    /// What the question asks about: the uid, and whether it is a revert.
    asked: Option<(String, bool)>,
}

type Shared = Rc<RefCell<State>>;

fn row(c: &Component) -> ComponentRow {
    // `VersionPage::packageCurrent`
    let problem_title = match c.severity {
        ProblemSeverity::Warning => format!("{} possibly has issues.", c.name),
        ProblemSeverity::Error => format!("{} has issues!", c.name),
        ProblemSeverity::None => String::new(),
    };
    let problems: String = c
        .problems
        .iter()
        .map(|p| {
            let prefix = match p.severity {
                ProblemSeverity::Error => "Error: ",
                ProblemSeverity::Warning => "Warning: ",
                ProblemSeverity::None => "",
            };
            format!("{prefix}{}\n", p.message)
        })
        .collect();
    ComponentRow {
        name: c.name.as_str().into(),
        version: c.version.as_str().into(),
        enabled: c.enabled,
        can_disable: c.can_be_disabled,
        removable: c.removable,
        customizable: c.customizable,
        revertible: c.revertible,
        custom: c.custom,
        severity: c.severity as i32,
        problem_title: problem_title.into(),
        problems: problems.trim_end().into(),
    }
}

/// Shows the components again, keeping the selection on `keep` when given.
fn refresh(ui: &MainWindow, data: &Path, state: &mut State, keep: Option<&str>) {
    let g = ui.global::<ComponentsState>();
    let selected = keep.map(str::to_owned).or_else(|| usize::try_from(g.get_selected()).ok().and_then(|i| state.rows.get(i)).map(|c| c.uid.clone()));
    match components::list(Some(data), &state.instance) {
        Ok(rows) => state.rows = rows,
        Err(e) => {
            state.rows.clear();
            g.set_message(format!("{e:#}").into());
        }
    }
    g.set_rows(ModelRc::new(VecModel::from(state.rows.iter().map(row).collect::<Vec<_>>())));
    let index = selected.and_then(|uid| state.rows.iter().position(|c| c.uid == uid));
    g.set_selected(index.map_or(-1, |i| i as i32));
}

/// Runs `work` on its own thread while the dialog is busy, then shows the
/// components again. `say` shows progress.
fn run_busy(
    ui: &MainWindow,
    state: &Shared,
    data: &Path,
    work: impl FnOnce(PathBuf, String, Box<dyn Fn(String) + Send + Sync>) -> anyhow::Result<String> + Send + 'static,
) {
    let g = ui.global::<ComponentsState>();
    g.set_busy(true);
    g.set_message("".into());
    let instance = state.borrow().instance.clone();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let weak = ui.as_weak();
    let say: Box<dyn Fn(String) + Send + Sync> = Box::new(move |text| {
        let _ = weak.upgrade_in_event_loop(move |ui| ui.global::<ComponentsState>().set_message(text.into()));
    });
    let dir = data.to_owned();
    std::thread::spawn(move || tx.send(work(dir, instance, say)));
    let (weak, state, dir) = (ui.as_weak(), state.clone(), data.to_owned());
    let _ = slint::spawn_local(async move {
        let (result, Some(ui)) = (rx.await, weak.upgrade()) else { return };
        let g = ui.global::<ComponentsState>();
        g.set_busy(false);
        let result = result.unwrap_or_else(|_| Err(anyhow::anyhow!("stopped unexpectedly")));
        g.set_message(result.unwrap_or_else(|e| format!("{e:#}")).into());
        let message = g.get_message();
        refresh(&ui, &dir, &mut state.borrow_mut(), None);
        // `refresh` only reports its own failure.
        if g.get_message().is_empty() {
            g.set_message(message);
        }
    });
}

/// `Application::openJsonEditor`: the `JsonEditor` program, or the system's choice.
fn open_json(dir: &Path, file: &Path) -> anyhow::Result<()> {
    match components::json_editor(Some(dir))? {
        Some(editor) => {
            let mut child = std::process::Command::new(editor).arg(file).spawn()?;
            std::thread::spawn(move || child.wait());
        }
        None => crate::mods::open_folder(file)?,
    }
    Ok(())
}

fn report(ui: &MainWindow, result: anyhow::Result<()>) {
    ui.global::<ComponentsState>().set_message(result.err().map(|e| format!("{e:#}")).unwrap_or_default().into());
}

pub fn setup(ui: &MainWindow, data: &Path, selected: impl Fn() -> Option<Selected> + 'static) {
    let state = Shared::default();
    let g = ui.global::<ComponentsState>();

    let (weak, shared, dir) = (ui.as_weak(), state.clone(), data.to_owned());
    g.on_action(move |action| {
        let Some(ui) = weak.upgrade() else { return };
        let g = ui.global::<ComponentsState>();
        let current = || {
            let state = shared.borrow();
            usize::try_from(g.get_selected()).ok().and_then(|i| state.rows.get(i)).cloned()
        };
        let instance = shared.borrow().instance.clone();
        let d = Some(dir.as_path());
        match action {
            ComponentAction::Open => {
                let Some(instance) = selected() else { return };
                if instance.running {
                    ui.set_status_text("Close the game before changing its components".into());
                    return;
                }
                *shared.borrow_mut() = State { instance: instance.id.clone(), ..Default::default() };
                g.set_title(format!("Components of {}", instance.name).into());
                g.set_message("".into());
                g.set_question("".into());
                g.set_adding(false);
                g.set_selected(0);
                refresh(&ui, &dir, &mut shared.borrow_mut(), None);
                g.set_shown(true);
                return;
            }
            ComponentAction::Close => {
                g.set_shown(false);
                ui.invoke_refresh();
                return;
            }
            ComponentAction::Refresh => {
                // `on_actionReload_triggered`: `reload(Net::Mode::Online)`
                return run_busy(&ui, &shared, &dir, |dir, instance, _| {
                    crate::accounts::block_on(components::reload(Some(&dir), &instance))?;
                    Ok(String::new())
                });
            }
            ComponentAction::DownloadAll => {
                return run_busy(&ui, &shared, &dir, |dir, instance, say| {
                    crate::accounts::block_on(components::download_all(Some(&dir), &instance, &*say))?;
                    Ok("Downloaded everything".into())
                });
            }
            ComponentAction::InstallLoader => {
                // The version dialog changes the loader (D-024); it is drawn below this one.
                g.set_shown(false);
                ui.invoke_refresh();
                ui.invoke_open_create(false);
                return;
            }
            ComponentAction::Edit => {
                let Some(c) = current() else { return };
                let result = components::patch_file(d, &instance, &c.uid).and_then(|file| match file {
                    Some(file) => open_json(&dir, &file),
                    None => anyhow::bail!("{} has no file of its own", c.name),
                });
                return report(&ui, result);
            }
            ComponentAction::MoveUp | ComponentAction::MoveDown => {
                let Some(c) = current() else { return };
                report(&ui, components::move_component(d, &instance, &c.uid, action == ComponentAction::MoveUp));
                return refresh(&ui, &dir, &mut shared.borrow_mut(), Some(&c.uid));
            }
            ComponentAction::Remove | ComponentAction::Revert => {
                let Some(c) = current() else { return };
                let revert = action == ComponentAction::Revert;
                // `on_actionRemove_triggered` asks only for custom components.
                if revert || c.custom {
                    let question = if revert {
                        format!("You are about to revert \"{}\". This is permanent and will completely revert your customizations. Are you sure?", c.name)
                    } else {
                        format!("You are about to remove \"{}\". This is permanent and will completely remove the custom component. Are you sure?", c.name)
                    };
                    g.set_question(question.into());
                    shared.borrow_mut().asked = Some((c.uid, revert));
                    return;
                }
                report(&ui, components::remove(d, &instance, &c.uid));
            }
            ComponentAction::Confirm => {
                g.set_question("".into());
                let Some((uid, revert)) = shared.borrow_mut().asked.take() else { return };
                report(&ui, if revert { components::revert(d, &instance, &uid) } else { components::remove(d, &instance, &uid) });
                return refresh(&ui, &dir, &mut shared.borrow_mut(), Some(&uid));
            }
            ComponentAction::Cancel => {
                g.set_question("".into());
                g.set_adding(false);
                shared.borrow_mut().asked = None;
                return;
            }
            ComponentAction::Customize => {
                let Some(c) = current() else { return };
                report(&ui, components::customize(d, &instance, &c.uid));
                return refresh(&ui, &dir, &mut shared.borrow_mut(), Some(&c.uid));
            }
            ComponentAction::AddEmpty => {
                g.set_new_name("".into());
                g.set_new_uid("".into());
                g.set_suggested_uid("".into());
                g.set_adding(true);
                return;
            }
            ComponentAction::AcceptEmpty => {
                let result = components::add_empty(d, &instance, &g.get_new_uid(), &g.get_new_name());
                if result.is_ok() {
                    g.set_adding(false);
                }
                report(&ui, result);
            }
            ComponentAction::AddJarMods | ComponentAction::ReplaceJar | ComponentAction::AddAgents | ComponentAction::ImportComponents => {
                let (weak, shared, dir) = (ui.as_weak(), shared.clone(), dir.clone());
                let _ = slint::spawn_local(async move {
                    // `GuiUtil::browseForFiles` / `browseForFile` with Prism's filters
                    let dialog = rfd::AsyncFileDialog::new();
                    let picked: Vec<PathBuf> = match action {
                        ComponentAction::AddJarMods => dialog.set_title("Select jar mods").add_filter("Minecraft.jar mods", &["zip", "jar"]).pick_files().await.unwrap_or_default(),
                        ComponentAction::AddAgents => dialog.set_title("Select agents").add_filter("Java agents", &["jar"]).pick_files().await.unwrap_or_default(),
                        ComponentAction::ImportComponents => dialog.set_title("Select components").add_filter("Components", &["json"]).pick_files().await.unwrap_or_default(),
                        _ => dialog.set_title("Select jar").add_filter("Minecraft.jar replacement", &["jar"]).pick_file().await.into_iter().collect(),
                    }
                    .iter()
                    .map(|f| f.path().to_owned())
                    .collect();
                    let Some(ui) = weak.upgrade() else { return };
                    if picked.is_empty() || shared.borrow().instance != instance {
                        return;
                    }
                    let d = Some(dir.as_path());
                    report(&ui, match action {
                        ComponentAction::AddJarMods => components::add_jar_mods(d, &instance, &picked),
                        ComponentAction::AddAgents => components::add_agents(d, &instance, &picked),
                        // `on_actionImport_Components_triggered`
                        ComponentAction::ImportComponents => components::import_components(d, &instance, &picked).and_then(|failed| {
                            anyhow::ensure!(failed.is_empty(), "Some components could not be imported: {}", failed.join("; "));
                            Ok(())
                        }),
                        _ => components::replace_jar(d, &instance, &picked[0]),
                    });
                    refresh(&ui, &dir, &mut shared.borrow_mut(), None);
                });
                return;
            }
        }
        refresh(&ui, &dir, &mut shared.borrow_mut(), None);
    });

    let (weak, shared, dir) = (ui.as_weak(), state.clone(), data.to_owned());
    g.on_toggle(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let c = shared.borrow().rows.get(i as usize).cloned();
        if let Some(c) = c {
            let instance = shared.borrow().instance.clone();
            report(&ui, components::set_enabled(Some(&dir), &instance, &c.uid, !c.enabled));
        }
        // Also resets the check box after a failure.
        refresh(&ui, &dir, &mut shared.borrow_mut(), None);
    });

    let weak = ui.as_weak();
    g.on_name_edited(move |name| {
        if let Some(ui) = weak.upgrade() {
            ui.global::<ComponentsState>().set_suggested_uid(components::suggested_uid(&name).into());
        }
    });
}
