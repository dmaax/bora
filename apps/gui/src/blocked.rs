//! The blocked mods dialog (`ui/dialogs/BlockedModsDialog.cpp`) shared by
//! the ATLauncher and FTB installs: a window over `bora_engine::blocked::Watch`,
//! which watches the folders and hashes on its own thread. As Prism's, it
//! accepts by itself once every file is found; OK reads "Skip" while some are
//! missing and still accepts; Cancel and closing the window reject.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use bora_engine::blocked::{BlockedMod, HashType, Session, Watch};
use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::{BlockedRow, BlockedWindow};

/// The answer: the mods with the files found, or `None` when cancelled.
type Done = Box<dyn FnOnce(Option<Vec<BlockedMod>>)>;

struct Dialog {
    window: BlockedWindow,
    watch: Watch,
    mods: Vec<BlockedMod>,
    done: Option<Done>,
    shown: bool,
}

thread_local! {
    /// Open dialogs by id; only the event loop's thread touches them.
    static DIALOGS: RefCell<HashMap<u64, Dialog>> = RefCell::default();
    static NEXT: RefCell<u64> = const { RefCell::new(0) };
}

fn rows(mods: &[BlockedMod]) -> Vec<BlockedRow> {
    mods.iter()
        .map(|m| BlockedRow {
            name: m.name.as_str().into(),
            url: m.website_url.as_str().into(),
            hash: m.hash.as_str().into(),
            found: m.matched(),
            local: m.local.as_deref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default().into(),
        })
        .collect()
}

/// `done(r)`: the window closes, the watcher stops, the caller is told.
fn finish(id: u64, accepted: bool) {
    let Some(dialog) = DIALOGS.with(|d| d.borrow_mut().remove(&id)) else { return };
    let Dialog { window, watch, mods, done, .. } = dialog;
    let _ = window.hide();
    drop(watch);
    // This may run in one of the window's own callbacks: it is dropped later.
    slint::Timer::single_shot(std::time::Duration::ZERO, move || drop(window));
    if let Some(done) = done {
        done(accepted.then_some(mods));
    }
}

/// `update`: the lists, and the dialog accepts itself once all are found.
fn update(id: u64, mods: Vec<BlockedMod>, watched: Vec<PathBuf>) {
    let all = mods.iter().all(BlockedMod::matched);
    let show = DIALOGS.with(|d| {
        let mut d = d.borrow_mut();
        let dialog = d.get_mut(&id)?;
        let w = &dialog.window;
        w.set_mods(ModelRc::new(VecModel::from(rows(&mods))));
        let dirs: Vec<SharedString> = watched.iter().map(|p| p.to_string_lossy().as_ref().into()).collect();
        w.set_watched(ModelRc::new(VecModel::from(dirs)));
        w.set_all_found(all);
        dialog.mods = mods;
        let show = !all && !dialog.shown;
        dialog.shown |= show;
        Some(show)
    });
    if all {
        finish(id, true);
    } else if show == Some(true) {
        // Shown once the first scan is done: a pack whose files are all in
        // the downloads folder never flashes the dialog.
        DIALOGS.with(|d| d.borrow().get(&id).map(|dialog| dialog.window.show()));
    }
}

fn open_link(link: &str) {
    if let Err(e) = crate::mods::open_folder(Path::new(link)) {
        eprintln!("[Blocked Mods Dialog] cannot open {link}: {e}");
    }
}

/// Opens the dialog for `mods` (`BlockedModsDialog(parent, title, text, mods,
/// hashType)`); `done` gets the answer on the event loop.
pub fn open(data: &Path, title: &str, text: &str, mods: Vec<BlockedMod>, hash: HashType, done: impl FnOnce(Option<Vec<BlockedMod>>) + 'static) {
    let settings = match bora_engine::blocked::settings(Some(data)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[Blocked Mods Dialog] {e:#}");
            Default::default()
        }
    };
    let window = match BlockedWindow::new() {
        Ok(w) => w,
        Err(e) => {
            eprintln!("[Blocked Mods Dialog] {e}");
            return done(None);
        }
    };
    crate::appearance::follow(&window);
    window.set_dialog_title(title.into());
    window.set_description(text.into());
    window.set_mods(ModelRc::new(VecModel::from(rows(&mods))));
    let id = NEXT.with(|n| {
        let mut n = n.borrow_mut();
        *n += 1;
        *n
    });

    let weak = window.as_weak();
    let watch = Watch::start(Session::new(mods.clone(), hash, settings), move |s: &Session| {
        let (mods, watched) = (s.mods.clone(), s.watched.clone());
        let _ = weak.upgrade_in_event_loop(move |_| update(id, mods, watched));
    });

    window.on_open_url(|url| open_link(&url));
    window.on_open_folder(|dir| open_link(&dir));
    window.on_open_missing(move || {
        // `openAll(true)`
        let urls: Vec<String> = DIALOGS.with(|d| d.borrow().get(&id).map(|x| x.mods.iter().filter(|m| !m.matched()).map(|m| m.website_url.clone()).collect()).unwrap_or_default());
        for url in urls {
            open_link(&url);
        }
    });
    window.on_add_folder(move || {
        let _ = slint::spawn_local(async move {
            let start = dirs_download();
            let mut dialog = rfd::AsyncFileDialog::new().set_title("Select directory where you downloaded the mods");
            if let Some(start) = start {
                dialog = dialog.set_directory(start);
            }
            if let Some(folder) = dialog.pick_folder().await {
                DIALOGS.with(|d| d.borrow().get(&id).map(|x| x.watch.add_folder(folder.path())));
            }
        });
    });
    window.on_accept(move || finish(id, true));
    window.on_cancel(move || finish(id, false));
    window.window().on_close_requested(move || {
        finish(id, false);
        slint::CloseRequestResponse::HideWindow
    });
    // `dropEvent`: dropped files are hashed whatever their names.
    window.window().on_winit_window_event(move |_, event| {
        if let winit::event::WindowEvent::DroppedFile(path) = event {
            let path = path.clone();
            let _ = slint::invoke_from_event_loop(move || {
                DIALOGS.with(|d| d.borrow().get(&id).map(|x| x.watch.add_files(vec![path])));
            });
        }
        EventResult::Propagate
    });

    DIALOGS.with(|d| d.borrow_mut().insert(id, Dialog { window, watch, mods, done: Some(Box::new(done)), shown: false }));
}

/// `QStandardPaths::DownloadLocation`, where "Add Download Folder" starts.
fn dirs_download() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    let dir = PathBuf::from(home).join("Downloads");
    dir.is_dir().then_some(dir)
}
