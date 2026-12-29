//! The "Java…" dialog of an instance, over `bora_engine::java`.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use bora_engine::java::{Installation, JavaSettings};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::accounts::block_on;
use crate::downloads::Selected;
use crate::{JavaRow, MainWindow};

#[derive(Default)]
struct State {
    instance: String,
    found: Vec<Installation>,
}

type Shared = Rc<RefCell<State>>;

/// Runs `change` on the instance's settings, then shows them.
fn update(ui: &MainWindow, data: &Path, state: &Shared, change: impl FnOnce(&mut JavaSettings) -> anyhow::Result<()>) {
    let state = state.borrow();
    let result = (|| {
        let mut settings = JavaSettings::open(Some(data), &state.instance)?;
        change(&mut settings)?;
        let automatic = settings.automatic()?;
        let default = if automatic {
            JavaRow { name: "Automatic".into(), path: "The version this Minecraft needs".into() }
        } else {
            JavaRow { name: "Default".into(), path: "The launcher's Java".into() }
        };
        let mut rows = vec![default];
        rows.extend(state.found.iter().map(|j| JavaRow {
            name: format!("Java {} · {} · {}", j.version.string, j.arch, j.vendor).into(),
            path: j.path.display().to_string().into(),
        }));
        let selected = match settings.chosen()? {
            None => 0,
            Some(path) => rows.iter().skip(1).position(|r| r.path == path.as_str()).map(|i| i + 1).unwrap_or_else(|| {
                rows.push(JavaRow { name: "Chosen by you".into(), path: path.into() });
                rows.len() - 1
            }),
        };
        ui.set_java_automatic(automatic);
        ui.set_java_rows(ModelRc::new(VecModel::from(rows)));
        ui.set_java_selected(selected as i32);
        anyhow::Ok(())
    })();
    ui.set_java_message(result.err().map(|e| format!("{e:#}")).unwrap_or_default().into());
}

pub fn setup(ui: &MainWindow, data: &Path, selected: impl Fn() -> Option<Selected> + 'static) {
    let state = Shared::default();

    let (weak, shared, dir) = (ui.as_weak(), state.clone(), data.to_owned());
    ui.on_open_java(move || {
        let (Some(ui), Some(instance)) = (weak.upgrade(), selected()) else { return };
        if instance.running {
            ui.set_status_text("Close the game before changing its Java".into());
            return;
        }
        *shared.borrow_mut() = State { instance: instance.id.clone(), found: Vec::new() };
        ui.set_java_title(format!("Java for {}", instance.name).into());
        ui.set_java_busy(true);
        update(&ui, &dir, &shared, |_| Ok(()));
        ui.set_show_java(true);

        let (tx, rx) = tokio::sync::oneshot::channel();
        let (thread_dir, id) = (dir.clone(), instance.id.clone());
        std::thread::spawn(move || tx.send(block_on(async { JavaSettings::open(Some(&thread_dir), &id)?.installations().await })));
        let (weak, shared, dir) = (ui.as_weak(), shared.clone(), dir.clone());
        let _ = slint::spawn_local(async move {
            let (Ok(found), Some(ui)) = (rx.await, weak.upgrade()) else { return };
            if shared.borrow().instance != instance.id {
                return;
            }
            ui.set_java_busy(false);
            match found {
                Ok(found) => {
                    shared.borrow_mut().found = found;
                    update(&ui, &dir, &shared, |_| Ok(()));
                }
                Err(e) => ui.set_java_message(format!("{e:#}").into()),
            }
        });
    });

    let (weak, shared, dir) = (ui.as_weak(), state.clone(), data.to_owned());
    ui.on_java_pick(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let path = i.checked_sub(1).and_then(|i| shared.borrow().found.get(i as usize).map(|j| j.path.display().to_string()));
        // The last row can be a Java that was not found: it is already chosen.
        if i == 0 || path.is_some() {
            update(&ui, &dir, &shared, |s| s.choose(path.as_deref()));
        }
    });

    let (weak, shared, dir) = (ui.as_weak(), state.clone(), data.to_owned());
    ui.on_java_set_automatic(move |on| {
        if let Some(ui) = weak.upgrade() {
            update(&ui, &dir, &shared, |s| s.set_automatic(on));
        }
    });

    let (weak, dir): (_, PathBuf) = (ui.as_weak(), data.to_owned());
    ui.on_java_browse(move || {
        let (weak, shared, dir) = (weak.clone(), state.clone(), dir.clone());
        let instance = shared.borrow().instance.clone();
        let _ = slint::spawn_local(async move {
            let picked = rfd::AsyncFileDialog::new().set_title("Choose the Java executable").pick_file().await;
            if let (Some(file), Some(ui)) = (picked, weak.upgrade())
                && shared.borrow().instance == instance
            {
                update(&ui, &dir, &shared, |s| s.choose(Some(&file.path().to_string_lossy())));
            }
        });
    });
}
