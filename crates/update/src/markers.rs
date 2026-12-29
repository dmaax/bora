//! The files an update leaves in the data dir, which the launcher checks at
//! start (`Application.cpp`, "check update locks") and the updater writes
//! (`PrismUpdater.cpp`: `readLockFile`, `writeLockFile`, `logUpdate`).
//!
//! Prism's names begin with `.prism_launcher_update`; Bora's with
//! `.bora_update`, so a data dir shared with Prism (open in place) never
//! shows one launcher the other's update (D-047).

use std::path::{Path, PathBuf};

use crate::Error;
use crate::settings::{iso, parse_iso};

/// The update lock: an update is (or was left) in progress.
pub const LOCK: &str = ".bora_update.lock";
/// The last update failed (a copy of the update log).
pub const FAIL: &str = ".bora_update.fail";
/// The last update succeeded (a copy of the update log).
pub const SUCCESS: &str = ".bora_update.success";
/// The release notes of the version being installed.
pub const CHANGELOG: &str = ".bora_update.changelog";
/// Where the backup of the installation went.
pub const BACKUP_PATH: &str = ".bora_update_backup_path.txt";
/// In an unpacked release: the installation it is for.
pub const UNPACK_MARKER: &str = ".bora_updater_unpack.marker";
/// Under the data dir: where a release is unpacked.
pub const RELEASE_DIR: &str = "bora_update_release";
/// Under the data dir: where assets are downloaded.
pub const DOWNLOAD_DIR: &str = "bora_update_download";

/// `logs/bora_update.log` (Prism: `logs/prism_launcher_update.log`).
pub fn update_log(data: &Path) -> PathBuf {
    data.join("logs").join("bora_update.log")
}

/// A marker in the data dir.
pub fn path(data: &Path, name: &str) -> PathBuf {
    data.join(name)
}

/// `TIMESTAMP=…\nFROM=…\nTO=…\nTARGET=…\nDATA_PATH=…\n`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Lock {
    pub timestamp: Option<jiff::civil::DateTime>,
    pub from: String,
    pub to: String,
    pub target: String,
    pub data_path: String,
}

impl Lock {
    /// `readLockFile`: `KEY=value` lines, keys in any case.
    pub fn parse(text: &str) -> Self {
        let mut lock = Lock::default();
        for line in text.split('\n') {
            let Some((key, value)) = line.split_once('=') else { continue };
            match key.to_lowercase().as_str() {
                "timestamp" => lock.timestamp = parse_iso(value),
                "from" => lock.from = value.to_owned(),
                "to" => lock.to = value.to_owned(),
                "target" => lock.target = value.to_owned(),
                "data_path" => lock.data_path = value.to_owned(),
                _ => {}
            }
        }
        lock
    }

    pub fn read(path: &Path) -> Result<Self, Error> {
        Ok(Self::parse(&std::fs::read_to_string(path)?))
    }

    /// `writeLockFile`.
    pub fn to_text(&self) -> String {
        format!(
            "TIMESTAMP={}\nFROM={}\nTO={}\nTARGET={}\nDATA_PATH={}\n",
            self.timestamp.map(iso).unwrap_or_default(),
            self.from,
            self.to,
            self.target,
            self.data_path
        )
    }

    pub fn write(&self, path: &Path) -> Result<(), Error> {
        std::fs::write(path, self.to_text())?;
        Ok(())
    }
}

/// What the launcher finds at start (in Prism's order: lock, fail, success).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// "Update In Progress": Ignore deletes the lock, Abort quits.
    Locked { lock: Lock, lock_path: PathBuf, log: String },
    /// "Update Failed": Ignore deletes the marker, Abort quits.
    Failed { log: String },
    /// "Update Succeeded": shown, and the marker is deleted.
    Succeeded { log: String },
}

/// The first marker present, with the update log (empty when unreadable;
/// Prism aborts with `qFatal` then).
pub fn find(data: &Path) -> Option<Found> {
    let log = || std::fs::read_to_string(update_log(data)).unwrap_or_default();
    let lock_path = path(data, LOCK);
    if lock_path.exists() {
        let lock = Lock::read(&lock_path).unwrap_or_default();
        return Some(Found::Locked { lock, lock_path, log: log() });
    }
    if path(data, FAIL).exists() {
        return Some(Found::Failed { log: log() });
    }
    if path(data, SUCCESS).exists() {
        return Some(Found::Succeeded { log: log() });
    }
    None
}

/// Removes the marker that `found` came from (Ignore / OK).
pub fn dismiss(data: &Path, found: &Found) -> Result<(), Error> {
    let name = match found {
        Found::Locked { .. } => LOCK,
        Found::Failed { .. } => FAIL,
        Found::Succeeded { .. } => SUCCESS,
    };
    match std::fs::remove_file(path(data, name)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// The message Prism shows for `found` (`Application.cpp`, with our names).
pub fn message(found: &Found, data: &Path, version: &str) -> (String, String) {
    let log = update_log(data).display().to_string();
    match found {
        Found::Locked { lock, lock_path, .. } => (
            "Update In Progress".into(),
            format!(
                "This installation has a update lock file present at: {}\n\nTimestamp: {}\nUpdating from version {} to {}\nTarget install path: {}\nData Path: {}\nThis likely means that a update attempt failed. Please ensure your installation is in working order before proceeding.\nCheck the Bora updater log at: \n{log}\nfor details on the last update attempt.\n\nTo delete this lock and proceed select \"Ignore\" below.",
                lock_path.display(),
                lock.timestamp.map(iso).unwrap_or_default(),
                lock.from,
                lock.to,
                lock.target,
                lock.data_path
            ),
        ),
        Found::Failed { .. } => (
            "Update Failed".into(),
            format!("An update attempt failed\n\nPlease ensure your installation is in working order before proceeding.\nCheck the Bora updater log at: \n{log}\nfor details on the last update attempt."),
        ),
        Found::Succeeded { .. } => {
            ("Update Succeeded".into(), format!("Update succeeded\n\nYou are now running {version} .\nCheck the Bora updater log at: \n{log}\nfor details."))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_file_like_prism() {
        let lock = Lock {
            timestamp: Some("2026-12-29T10:11:12".parse().unwrap()),
            from: "1.0.0".into(),
            to: "1.0.1".into(),
            target: "/opt/bora".into(),
            data_path: "/opt/bora".into(),
        };
        let text = lock.to_text();
        assert_eq!(text, "TIMESTAMP=2026-12-29T10:11:12\nFROM=1.0.0\nTO=1.0.1\nTARGET=/opt/bora\nDATA_PATH=/opt/bora\n");
        assert_eq!(Lock::parse(&text), lock);
        // keys in any case, unknown lines ignored, "=" in values kept
        let odd = Lock::parse("from=a\nnoise\nTarget=/x=y\n");
        assert_eq!((odd.from.as_str(), odd.target.as_str()), ("a", "/x=y"));
    }

    #[test]
    fn markers_in_prisms_order() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        assert_eq!(find(data), None);
        std::fs::create_dir_all(data.join("logs")).unwrap();
        std::fs::write(update_log(data), "the log\n").unwrap();
        std::fs::write(data.join(SUCCESS), "x").unwrap();
        assert_eq!(find(data), Some(Found::Succeeded { log: "the log\n".into() }));
        std::fs::write(data.join(FAIL), "x").unwrap();
        assert_eq!(find(data), Some(Found::Failed { log: "the log\n".into() }));
        Lock { from: "1".into(), ..Default::default() }.write(&data.join(LOCK)).unwrap();
        let found = find(data).unwrap();
        assert!(matches!(&found, Found::Locked { lock, .. } if lock.from == "1"));
        let (title, text) = message(&found, data, "1.0.1");
        assert_eq!(title, "Update In Progress");
        assert!(text.contains("Updating from version 1 to "), "{text}");
        dismiss(data, &found).unwrap();
        dismiss(data, &found).unwrap();
        assert!(matches!(find(data), Some(Found::Failed { .. })));
        assert!(message(&Found::Succeeded { log: String::new() }, data, "1.0.1").1.contains("You are now running 1.0.1 ."));
    }
}
