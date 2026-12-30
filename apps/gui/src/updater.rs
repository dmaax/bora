//! The updater in the launcher (UPD-02): `PrismExternalUpdater` (check via
//! `bora-updater --check-only`, the automatic-check timer, skipped
//! versions, starting the install), `UpdateAvailableDialog`, the "Updater"
//! box of the launcher settings, and the update messages `Application.cpp`
//! shows at start (lock present, update failed, update succeeded).
//! The logic is `bora_update::check`; this file only drives the UI.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use bora_update::check::{self, CheckResult, Choice};
use bora_update::markers::{self, Found};
use bora_update::settings::{UpdateSettings, now};
use slint::ComponentHandle;

use crate::{MainWindow, UpdaterState};

const VERSION: &str = env!("CARGO_PKG_VERSION");

struct Updater {
    ui: slint::Weak<MainWindow>,
    data: PathBuf,
    exe_dir: PathBuf,
    timer: slint::Timer,
    /// The tag the update dialog offers.
    offered: RefCell<Option<String>>,
    /// What the open message box is about (a start-up marker).
    marker: RefCell<Option<Found>>,
}

/// A `QMessageBox`: OK only, or Ignore/Abort.
fn message(ui: &MainWindow, title: &str, text: &str, details: &str, ignore_abort: bool) {
    let s = ui.global::<UpdaterState>();
    s.set_message_title(title.into());
    s.set_message_text(text.into());
    s.set_message_details(details.into());
    s.set_message_buttons(i32::from(ignore_abort));
    s.set_message_shown(true);
}

impl Updater {
    fn settings(&self) -> UpdateSettings {
        UpdateSettings::load(&self.data)
    }

    /// `checkForUpdates(triggeredByUser)`, off the UI thread.
    fn check(self: &Rc<Self>, by_user: bool) {
        let Some(ui) = self.ui.upgrade() else { return };
        let state = ui.global::<UpdaterState>();
        if state.get_checking() {
            return;
        }
        state.set_checking(true);
        if by_user {
            ui.set_status_text("Checking for updates...".into());
        }
        let (updater, data, allow_beta) = (check::updater_path(&self.exe_dir), self.data.clone(), self.settings().allow_beta());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(check::run(&updater, &data, allow_beta));
        });
        // the answer is polled from the event loop (the closure below is not Send)
        let this = self.clone();
        let poll = Rc::new(slint::Timer::default());
        let keep = poll.clone();
        poll.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(100), move || {
            let Ok(result) = rx.try_recv() else { return };
            keep.stop();
            this.checked(result, by_user);
        });
        std::mem::forget(poll);
    }

    fn checked(self: &Rc<Self>, result: CheckResult, by_user: bool) {
        let Some(ui) = self.ui.upgrade() else { return };
        ui.global::<UpdaterState>().set_checking(false);
        if by_user {
            ui.set_status_text("".into());
        }
        match result {
            CheckResult::NoUpdate => {
                if by_user {
                    message(&ui, "No Update Available", "You are running the latest version.", "", false);
                }
            }
            CheckResult::Error { details } => message(&ui, "Update Check Error", "There was an error running the update check.", &details, false),
            CheckResult::Failed { reason } => message(&ui, "Update Check Failed", &reason, "", false),
            CheckResult::Unknown { code, stdout, stderr } => message(
                &ui,
                "Unknown Update Error",
                &format!("The updater exited with an unknown condition.\nExit Code: {code}"),
                &format!("StdOut: {stdout}\nStdErr: {stderr}"),
                false,
            ),
            CheckResult::Available { name, tag, notes, .. } => self.offer(&ui, &name, &tag, &notes, by_user),
        }
        let mut s = self.settings();
        s.set_last_check(now());
        let _ = s.save();
        self.reset_timer();
    }

    /// `offerUpdate`.
    fn offer(&self, ui: &MainWindow, name: &str, tag: &str, notes: &str, by_user: bool) {
        if !check::should_offer(&self.settings(), tag, by_user) {
            return;
        }
        let (header, version) = check::dialog_texts(VERSION, name);
        let s = ui.global::<UpdaterState>();
        s.set_offer_header(header.into());
        s.set_offer_version(version.into());
        s.set_offer_notes(notes.into());
        s.set_offer_shown(true);
        *self.offered.borrow_mut() = Some(tag.to_owned());
    }

    fn answered(&self, choice: Choice) {
        let Some(ui) = self.ui.upgrade() else { return };
        ui.global::<UpdaterState>().set_offer_shown(false);
        let Some(tag) = self.offered.borrow_mut().take() else { return };
        let mut s = self.settings();
        check::apply_choice(&mut s, &tag, choice);
        let _ = s.save();
        if choice != Choice::Install {
            return;
        }
        // updatesAreAllowed: not while an instance runs
        if ui.get_busy() {
            return message(&ui, "Update Failed", "Updates cannot be installed while an instance is running. Please try again when it has exited.", "", false);
        }
        // performUpdate: the updater runs on its own; the launcher quits
        let args = check::install_args(&self.data, &tag, s.allow_beta());
        let spawned = std::process::Command::new(check::updater_path(&self.exe_dir))
            .args(&args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        match spawned {
            Ok(_) => {
                let _ = slint::quit_event_loop();
            }
            Err(e) => message(&ui, "Update Failed", &format!("Failed to start updater: {e}"), "", false),
        }
    }

    /// `resetAutoCheckTimer`.
    fn reset_timer(self: &Rc<Self>) {
        self.timer.stop();
        if let Some(delay) = check::next_check_in(&self.settings(), now()) {
            let this = Rc::downgrade(self);
            self.timer.start(slint::TimerMode::SingleShot, delay, move || {
                if let Some(this) = this.upgrade() {
                    this.check(false);
                }
            });
        }
    }

    /// The start-up messages (`Application.cpp`, "check update locks").
    fn startup_markers(&self, ui: &MainWindow) {
        let Some(found) = markers::find(&self.data) else { return };
        let (title, text) = markers::message(&found, &self.data, VERSION);
        let log = match &found {
            Found::Locked { log, .. } | Found::Failed { log } | Found::Succeeded { log } => log.clone(),
        };
        let ignore_abort = !matches!(found, Found::Succeeded { .. });
        if !ignore_abort {
            // shown, and removed at once
            let _ = markers::dismiss(&self.data, &found);
        }
        message(ui, &title, &text, &log, ignore_abort);
        *self.marker.borrow_mut() = Some(found);
    }

    fn message_answered(&self, answer: i32) {
        let Some(ui) = self.ui.upgrade() else { return };
        ui.global::<UpdaterState>().set_message_shown(false);
        let Some(found) = self.marker.borrow_mut().take() else { return };
        match answer {
            // Ignore: the lock or marker goes
            1 => {
                if let Err(e) = markers::dismiss(&self.data, &found) {
                    ui.set_status_text(format!("{e}").into());
                }
            }
            // Abort: "Exiting because update lockfile is present"
            2 => {
                let _ = slint::quit_event_loop();
            }
            _ => {}
        }
    }
}

/// Wires the updater into the window: start-up messages, the check action,
/// the dialogs, the settings box and the automatic checks.
pub fn setup(ui: &MainWindow, data: &Path) {
    let exe_dir = std::env::current_exe().ok().and_then(|e| bora_paths::canonical(&e).ok()).and_then(|e| e.parent().map(Path::to_owned)).unwrap_or_default();
    let this = Rc::new(Updater {
        ui: ui.as_weak(),
        data: data.to_owned(),
        exe_dir,
        timer: slint::Timer::default(),
        offered: RefCell::default(),
        marker: RefCell::default(),
    });
    // the markers are checked whether or not this build can update
    this.startup_markers(ui);
    let state = ui.global::<UpdaterState>();
    {
        let this = this.clone();
        state.on_message_answer(move |a| this.message_answered(a));
    }
    let enabled = check::enabled(&this.exe_dir, data);
    state.set_enabled(enabled);
    if !enabled {
        return;
    }
    {
        let this = this.clone();
        state.on_check_now(move || this.check(true));
    }
    {
        let this = this.clone();
        state.on_offer_answer(move |a| this.answered(match a {
            0 => Choice::Skip,
            2 => Choice::Install,
            _ => Choice::Later,
        }));
    }
    let s = this.settings();
    state.set_auto_check(s.auto_check());
    state.set_interval_hours((s.update_interval() / 3600) as i32);
    {
        let this = this.clone();
        state.on_settings_save(move || {
            let Some(ui) = this.ui.upgrade() else { return };
            let st = ui.global::<UpdaterState>();
            let mut s = this.settings();
            s.set_auto_check(st.get_auto_check());
            s.set_update_interval(i64::from(st.get_interval_hours().max(0)) * 3600);
            if let Err(e) = s.save() {
                ui.set_status_text(format!("{e}").into());
            }
            st.set_settings_shown(false);
            this.reset_timer();
        });
    }
    this.reset_timer();
    if check::check_on_launch(&this.settings()) {
        this.check(false);
    }
    // the timer lives as long as the window
    std::mem::forget(this);
}
