//! The live side of `ui/dialogs/BlockedModsDialog.cpp` over
//! `bora_modplatform::blocked`: the settings it reads (`DownloadsDir`,
//! `DownloadsDirWatchRecursive`, `CentralModsDir`, `MoveModsFromDownloadsDir`)
//! and its `QFileSystemWatcher` — a `notify` watcher on every watched folder
//! (not their subfolders, as Qt's) driving a [`Session`] on a thread of its
//! own, so hashing never blocks the window. If no watcher can be made the
//! folders are scanned every few seconds instead.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

use anyhow::Result;
use notify::{EventKind, RecursiveMode, Watcher};

pub use bora_modplatform::blocked::{BlockedMod, HashType, Session, Settings};

/// The dialog's settings, folders made absolute against the data folder
/// (Prism's working directory).
pub fn settings(dir: Option<&Path>) -> Result<Settings> {
    let data = crate::open_data(dir)?;
    let path = |id: &str| -> Result<PathBuf> { Ok(data.path.join(data.global.get(id)?.to_qstring())) };
    Ok(Settings {
        downloads_dir: path("DownloadsDir")?,
        downloads_recursive: data.global.get("DownloadsDirWatchRecursive")?.to_bool(),
        mods_dir: path("CentralModsDir")?,
        move_files: data.global.get("MoveModsFromDownloadsDir")?.to_bool(),
    })
}

enum Message {
    /// Paths a filesystem event named.
    Changed(Vec<PathBuf>),
    AddFolder(PathBuf),
    AddFiles(Vec<PathBuf>),
}

/// How long events are gathered before the folders are scanned.
const SETTLE: Duration = Duration::from_millis(250);
/// The rescan period when there is no watcher.
const POLL: Duration = Duration::from_secs(3);

/// A running dialog session; dropping it stops the thread (`done`).
pub struct Watch {
    tx: Sender<Message>,
}

impl Watch {
    /// Starts watching and scanning (`setupWatch`, `scanPaths`); `update` is
    /// called on the thread after every change with the current state.
    pub fn start(session: Session, update: impl Fn(&Session) + Send + 'static) -> Watch {
        let (tx, rx) = channel();
        let events = tx.clone();
        std::thread::spawn(move || run(session, rx, events, update));
        Watch { tx }
    }

    /// "Add Download Folder".
    pub fn add_folder(&self, folder: &Path) {
        let _ = self.tx.send(Message::AddFolder(folder.to_owned()));
    }

    /// Files dropped on the dialog.
    pub fn add_files(&self, files: Vec<PathBuf>) {
        let _ = self.tx.send(Message::AddFiles(files));
    }
}

/// The folders events in `paths` concern, among the watched ones.
fn changed_dirs(session: &Session, paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for path in paths {
        let dir = if session.watched.contains(path) { Some(path.as_path()) } else { path.parent().filter(|p| session.watched.iter().any(|w| w == p)) };
        if let Some(dir) = dir
            && !dirs.iter().any(|d: &PathBuf| d == dir)
        {
            dirs.push(dir.to_owned());
        }
    }
    dirs
}

fn run(mut session: Session, rx: Receiver<Message>, events: Sender<Message>, update: impl Fn(&Session)) {
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if let Ok(event) = event
            && !matches!(event.kind, EventKind::Access(notify::event::AccessKind::Open(_) | notify::event::AccessKind::Read))
        {
            let _ = events.send(Message::Changed(event.paths));
        }
    })
    .ok();
    let mut watching: Vec<PathBuf> = Vec::new();
    let mut sync = |session: &Session, watcher: &mut Option<notify::RecommendedWatcher>| {
        for dir in &session.watched {
            if !watching.contains(dir) {
                watching.push(dir.clone());
                // A folder that cannot be watched is still scanned on request.
                if let Some(w) = watcher.as_mut() {
                    let _ = w.watch(dir, RecursiveMode::NonRecursive);
                }
            }
        }
    };
    session.start();
    sync(&session, &mut watcher);
    update(&session);
    loop {
        let first = match rx.recv_timeout(if watcher.is_some() { Duration::from_secs(3600) } else { POLL }) {
            Ok(m) => Some(m),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let mut batch: Vec<Message> = first.into_iter().collect();
        match batch.first() {
            // Without a watcher: every folder, as if it changed.
            None if watcher.is_none() => batch.push(Message::Changed(session.watched.clone())),
            None => continue,
            Some(Message::Changed(_)) => {
                std::thread::sleep(SETTLE);
                batch.extend(rx.try_iter());
            }
            Some(_) => {}
        }
        let mut changed = Vec::new();
        for message in batch {
            match message {
                Message::Changed(paths) => changed.extend(paths),
                Message::AddFolder(dir) => session.add_folder(&dir),
                Message::AddFiles(files) => session.add_files(&files),
            }
        }
        for dir in changed_dirs(&session, &changed) {
            session.directory_changed(&dir);
        }
        sync(&session, &mut watcher);
        update(&session);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    fn sha1(data: &[u8]) -> String {
        bora_net::checksum::digest_hex(bora_net::Algorithm::Sha1, data)
    }

    fn wait_for(state: &Arc<Mutex<Option<Session>>>, what: impl Fn(&Session) -> bool) -> bool {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(10) {
            if state.lock().unwrap().as_ref().is_some_and(&what) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    #[test]
    fn settings_come_from_the_launcher_config() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("prismlauncher.cfg"), "DownloadsDir=dl\nDownloadsDirWatchRecursive=true\nMoveModsFromDownloadsDir=true\n").unwrap();
        let s = settings(Some(tmp.path())).unwrap();
        let root = bora_paths::canonical(tmp.path()).unwrap();
        assert_eq!(s.downloads_dir, root.join("dl"));
        assert!(s.downloads_recursive && s.move_files);
        assert_eq!(s.mods_dir, root.join("mods"));
    }

    #[test]
    fn a_file_downloaded_while_watching_is_found() {
        let downloads = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let mods = vec![
            BlockedMod { name: "cool.jar".into(), hash: sha1(b"cool"), ..Default::default() },
            BlockedMod { name: "two.jar".into(), hash: sha1(b"two"), ..Default::default() },
        ];
        let settings = Settings { downloads_dir: downloads.path().to_owned(), mods_dir: downloads.path().join("none"), ..Default::default() };
        let state = Arc::new(Mutex::new(None));
        let shared = state.clone();
        let watch = Watch::start(Session::new(mods, HashType::Sha1, settings), move |s| *shared.lock().unwrap() = Some(s.clone()));
        assert!(wait_for(&state, |s| s.watched.len() == 1 && !s.mods[0].matched()));
        // Downloaded as a partial file, then renamed, as browsers do.
        std::fs::write(downloads.path().join("cool.jar.part"), b"cool").unwrap();
        std::fs::rename(downloads.path().join("cool.jar.part"), downloads.path().join("cool.jar")).unwrap();
        assert!(wait_for(&state, |s| s.mods[0].matched()), "the watcher did not find the new file");
        std::fs::write(other.path().join("two.jar"), b"two").unwrap();
        watch.add_folder(other.path());
        assert!(wait_for(&state, |s| s.all_matched() && s.watched.len() == 2));
    }
}
