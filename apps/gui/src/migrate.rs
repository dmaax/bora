//! The "From another launcher…" window: Prism, PolyMC and MultiMC data on
//! this computer, what it holds, and migrating it or opening it in place
//! (MIG-01 … MIG-04, `bora_engine::migration`).

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use bora_engine::migration::{self, Install, Location, Preview};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::{MainWindow, MigrateRow, MigrateWindow};

#[derive(Default)]
struct State {
    window: Option<MigrateWindow>,
    installs: Vec<Install>,
    /// Folders the user added.
    chosen: Vec<PathBuf>,
    /// Increased with every pick: late previews of an earlier one are dropped.
    session: Arc<AtomicU64>,
}

type Shared = Rc<RefCell<State>>;

fn size(bytes: u64) -> String {
    let units = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < units.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 { format!("{bytes} B") } else { format!("{value:.1} {}", units[unit]) }
}

fn label(install: &Install) -> String {
    let location = match install.location {
        Location::Standard => "",
        Location::Flatpak => " (Flatpak)",
        Location::Environment => " (environment variable)",
        Location::Portable => " (portable)",
        Location::Chosen => " (chosen folder)",
    };
    let opened = if migration::opened_in_place().as_deref() == Some(install.path.as_path()) { ", opened in place" } else { "" };
    format!("{}{location}{opened}", install.launcher.name())
}

fn summary(preview: &Preview) -> String {
    let accounts = match preview.accounts {
        None => "no accounts file".to_owned(),
        Some(n) => format!("{n} account(s) in accounts.json"),
    };
    let javas = if preview.javas.is_empty() { "none".to_owned() } else { preview.javas.join(", ") };
    format!(
        "{} instance(s), {} in all\nSettings: {}\nAccounts: {accounts}\nJava: {javas}",
        preview.instances.len(),
        size(preview.size()),
        preview.settings.display()
    )
}

fn rows(items: impl Iterator<Item = (String, String)>) -> ModelRc<MigrateRow> {
    let rows: Vec<MigrateRow> = items.map(|(name, path)| MigrateRow { name: name.into(), path: path.into() }).collect();
    ModelRc::new(VecModel::from(rows))
}

fn refresh(window: &MigrateWindow, state: &Shared, data: &Path) {
    let mut s = state.borrow_mut();
    s.installs = migration::detect(&s.chosen, data);
    s.session.fetch_add(1, Ordering::SeqCst);
    window.set_installs(rows(s.installs.iter().map(|i| (label(i), i.path.display().to_string()))));
    window.set_selected(-1);
    window.set_instances(rows(std::iter::empty()));
    window.set_confirming("".into());
}

fn pick(window: &MigrateWindow, state: &Shared, index: i32) {
    let (install, session, counter) = {
        let s = state.borrow();
        let session = s.session.fetch_add(1, Ordering::SeqCst) + 1;
        let Some(install) = usize::try_from(index).ok().and_then(|i| s.installs.get(i)).cloned() else { return };
        (install, session, s.session.clone())
    };
    window.set_selected(index);
    window.set_summary("Looking at it…".into());
    window.set_instances(rows(std::iter::empty()));
    let weak = window.as_weak();
    // Sizes of big instances take a while; the window stays usable.
    std::thread::spawn(move || {
        let preview = migration::preview(&install);
        let _ = weak.upgrade_in_event_loop(move |w| {
            if counter.load(Ordering::SeqCst) == session {
                w.set_summary(summary(&preview).into());
                w.set_instances(rows(preview.instances.iter().map(|i| (i.name.clone(), size(i.size)))));
            }
        });
    });
}

fn confirm(window: &MigrateWindow, main: &MainWindow, state: &Shared, data: &Path) {
    let Some(install) = usize::try_from(window.get_selected()).ok().and_then(|i| state.borrow().installs.get(i).cloned()) else { return };
    let what = window.get_confirming().to_string();
    window.set_busy(true);
    window.set_message("".into());
    let (weak, main_weak, target) = (window.as_weak(), main.as_weak(), data.to_owned());
    std::thread::spawn(move || {
        let report = |text: String| {
            let _ = weak.upgrade_in_event_loop(move |w| w.set_message(text.into()));
        };
        let result = if what == "migrate" {
            migration::migrate(&install, &target, &mut |done, total| report(format!("Copying {done} of {total} files…"))).map(|n| {
                format!("Copied {n} files from {} into {}.", install.path.display(), target.display())
            })
        } else {
            migration::open_in_place(&install).map(|backup| {
                format!(
                    "From the next start (without --dir), the launcher uses {}. Its settings and instance files were backed up to {}.",
                    install.path.display(),
                    backup.display()
                )
            })
        };
        let _ = weak.upgrade_in_event_loop(move |w| {
            w.set_busy(false);
            w.set_confirming("".into());
            w.set_message(match result {
                Ok(text) => text.into(),
                Err(e) => SharedString::from(format!("Nothing was changed: {e:#}")),
            });
            if let Some(main) = main_weak.upgrade() {
                main.invoke_refresh();
            }
        });
    });
}

pub fn setup(ui: &MainWindow, data: &Path) {
    let state = Shared::default();
    let (main, data) = (ui.as_weak(), data.to_owned());
    ui.on_open_migrate(move || {
        let Some(main) = main.upgrade() else { return };
        let existing = state.borrow().window.as_ref().map(|w| w.as_weak());
        let window = match existing.and_then(|w| w.upgrade()) {
            Some(window) => window,
            None => match MigrateWindow::new() {
                Ok(window) => {
                    wire(&window, &main, &state, &data);
                    crate::appearance::follow(&window);
                    state.borrow_mut().window = Some(window.clone_strong());
                    window
                }
                Err(e) => {
                    main.set_status_text(format!("{e}").into());
                    return;
                }
            },
        };
        window.set_current(data.display().to_string().into());
        window.set_message("".into());
        window.set_busy(false);
        refresh(&window, &state, &data);
        let _ = window.show();
    });
}

fn wire(window: &MigrateWindow, main: &MainWindow, state: &Shared, data: &Path) {
    let (weak, s) = (window.as_weak(), state.clone());
    window.on_pick(move |i| {
        if let Some(w) = weak.upgrade() {
            pick(&w, &s, i);
        }
    });

    let weak = window.as_weak();
    window.on_ask(move |what| {
        if let Some(w) = weak.upgrade() {
            w.set_message("".into());
            w.set_confirming(what);
        }
    });

    let weak = window.as_weak();
    window.on_cancel(move || {
        if let Some(w) = weak.upgrade() {
            w.set_confirming("".into());
        }
    });

    let (weak, main_weak, s, dir) = (window.as_weak(), main.as_weak(), state.clone(), data.to_owned());
    window.on_confirm(move || {
        if let (Some(w), Some(main)) = (weak.upgrade(), main_weak.upgrade()) {
            confirm(&w, &main, &s, &dir);
        }
    });

    let weak = window.as_weak();
    window.on_use_own(move || {
        if let Some(w) = weak.upgrade() {
            w.set_message(match migration::close_in_place() {
                Ok(()) => format!("From the next start, the launcher uses its own data folder, {}.", migration::own_dir().display()).into(),
                Err(e) => format!("{e:#}").into(),
            });
        }
    });

    let (weak, s, dir) = (window.as_weak(), state.clone(), data.to_owned());
    window.on_add_folder(move || {
        let (weak, s, dir) = (weak.clone(), s.clone(), dir.clone());
        let _ = slint::spawn_local(async move {
            let picked = rfd::AsyncFileDialog::new().set_title("Choose a launcher's data folder").pick_folder().await;
            let (Some(folder), Some(w)) = (picked, weak.upgrade()) else { return };
            let folder = folder.path().to_owned();
            s.borrow_mut().chosen.push(folder.clone());
            refresh(&w, &s, &dir);
            let found = s.borrow().installs.iter().position(|i| i.path == folder || i.path.parent() == Some(folder.as_path()));
            match found {
                Some(i) => pick(&w, &s, i as i32),
                None => w.set_message(format!("No Prism Launcher, PolyMC or MultiMC data in {} (or it is our own).", folder.display()).into()),
            }
        });
    });

    let weak = window.as_weak();
    window.on_close(move || {
        if let Some(w) = weak.upgrade() {
            let _ = w.hide();
        }
    });
}
