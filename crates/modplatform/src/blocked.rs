//! Files a pack needs that the user must download by hand: port of Prism
//! 12.0.0 `ui/dialogs/BlockedModsDialog.cpp` without its widgets — the
//! `BlockedMod` struct, which folders are watched (`setupWatch`, `watchPath`),
//! which files are hashed (`scanPath`, `checkValidPath`), the hash match
//! (`checkMatchHash`), files that vanished (`validateMatchedMods`), dropped
//! files (`dropEvent`) and "Add Download Folder" (`addDownloadFolder`).
//!
//! [`Session`] holds what the dialog holds; it is synchronous. The watcher and
//! the thread that drives it live in `bora_engine::blocked`. Used by the
//! ATLauncher (`ATLPackInstallTask::downloadMods`, md5) and FTB
//! (`FTBPackInstallTask::onResolveModsSucceeded`, sha1) installs.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use bora_net::Algorithm;

/// `BlockedMod`
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BlockedMod {
    /// The file name the pack expects.
    pub name: String,
    /// Where the user can download it.
    pub website_url: String,
    /// In the dialog's hash type; empty = matched by its exact name.
    pub hash: String,
    /// Where it goes, relative to the game folder (FTB, CurseForge).
    pub target_folder: String,
    /// `matched` + `localPath`.
    pub local: Option<PathBuf>,
    pub disabled: bool,
    /// `MoveModsFromDownloadsDir` and the file is in the downloads folder.
    pub move_file: bool,
}

impl BlockedMod {
    pub fn matched(&self) -> bool {
        self.local.is_some()
    }
}

/// The dialog's `hashType` (`"sha1"` unless told otherwise).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HashType {
    #[default]
    Sha1,
    Md5,
}

impl HashType {
    fn algorithm(self) -> Algorithm {
        match self {
            HashType::Sha1 => Algorithm::Sha1,
            HashType::Md5 => Algorithm::Md5,
        }
    }
}

/// The settings the dialog reads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settings {
    /// `DownloadsDir`, absolute.
    pub downloads_dir: PathBuf,
    /// `DownloadsDirWatchRecursive`
    pub downloads_recursive: bool,
    /// `CentralModsDir`, absolute (always watched with its subfolders).
    pub mods_dir: PathBuf,
    /// `MoveModsFromDownloadsDir`
    pub move_files: bool,
}

/// `checkValidPath`'s `laxCompare`: lower case, the separators `-+._` as
/// spaces, whitespace simplified.
pub fn lax(name: &str) -> String {
    let lower: String = name.to_lowercase().chars().map(|c| if "-+._".contains(c) { ' ' } else { c }).collect();
    lower.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// `QFileInfo::canonicalFilePath`, `None` when it does not exist.
fn canonical(path: &Path) -> Option<PathBuf> {
    path.canonicalize().ok()
}

/// What the dialog holds: the mods, the watched folders, the settings.
#[derive(Debug, Clone, Default)]
pub struct Session {
    pub mods: Vec<BlockedMod>,
    /// `m_watcher.directories()`, in the order they were added.
    pub watched: Vec<PathBuf>,
    pub hash: HashType,
    pub settings: Settings,
}

impl Session {
    pub fn new(mods: Vec<BlockedMod>, hash: HashType, settings: Settings) -> Session {
        Session { mods, watched: Vec::new(), hash, settings }
    }

    /// `update`'s test: every file found (the dialog then accepts itself).
    pub fn all_matched(&self) -> bool {
        self.mods.iter().all(BlockedMod::matched)
    }

    /// `setupWatch` then `scanPaths`, as the dialog does once it is shown.
    pub fn start(&mut self) {
        let s = self.settings.clone();
        self.watch_path(&s.downloads_dir, s.downloads_recursive);
        self.watch_path(&s.mods_dir, true);
        self.scan_paths();
    }

    /// `watchPath`: a readable folder (canonical), once, and its subfolders
    /// when `recursive`.
    pub fn watch_path(&mut self, path: &Path, recursive: bool) {
        // `isReadable` is false for what does not exist.
        if std::fs::metadata(path).is_err() {
            return;
        }
        let Some(real) = canonical(path) else { return };
        if self.watched.contains(&real) {
            return; // "don't watch the same path twice (no loops!)"
        }
        self.watched.push(real.clone());
        if !real.is_dir() || !recursive {
            return;
        }
        let Ok(entries) = std::fs::read_dir(&real) else { return };
        let mut dirs: Vec<PathBuf> = entries.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.is_dir()).collect();
        dirs.sort();
        for dir in dirs {
            if let Some(dir) = canonical(&dir) {
                self.watch_path(&dir, recursive);
            }
        }
    }

    /// `m_watcher.addPath`: one folder, without its subfolders.
    fn add_path(&mut self, path: &Path) -> bool {
        let Some(real) = canonical(path).filter(|p| p.is_dir()) else { return false };
        if !self.watched.contains(&real) {
            self.watched.push(real);
        }
        true
    }

    /// `scanPaths`: every watched folder.
    pub fn scan_paths(&mut self) {
        let mut pending = BTreeSet::new();
        for dir in self.watched.clone() {
            self.scan_path(&dir, &mut pending);
        }
        self.run_hashes(pending);
    }

    /// `directoryChanged`: files that vanished are lost, then the folder is scanned.
    pub fn directory_changed(&mut self, dir: &Path) {
        self.validate_matched_mods();
        let mut pending = BTreeSet::new();
        self.scan_path(dir, &mut pending);
        self.run_hashes(pending);
    }

    /// `addDownloadFolder`: watched (not its subfolders) and scanned.
    pub fn add_folder(&mut self, dir: &Path) {
        if !self.add_path(dir) {
            return;
        }
        let mut pending = BTreeSet::new();
        self.scan_path(dir, &mut pending);
        self.run_hashes(pending);
    }

    /// `dropEvent`: the files are hashed whatever their names, their folders
    /// watched, then every folder is scanned.
    pub fn add_files(&mut self, files: &[PathBuf]) {
        let mut pending: BTreeSet<PathBuf> = files.iter().filter(|f| f.is_file()).cloned().collect();
        for file in files {
            if let Some(parent) = file.parent() {
                self.add_path(parent);
            }
        }
        for dir in self.watched.clone() {
            self.scan_path(&dir, &mut pending);
        }
        self.run_hashes(pending);
    }

    /// `scanPath`: the folder's files (not its subfolders', hidden ones too,
    /// links followed) whose names look like a blocked mod's.
    fn scan_path(&mut self, dir: &Path, pending: &mut BTreeSet<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        let mut files: Vec<PathBuf> = entries.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.is_file()).collect();
        files.sort();
        for file in files {
            if self.check_valid_path(&file) {
                pending.insert(file);
            }
        }
    }

    fn should_move(&self, path: &Path) -> bool {
        // `absoluteFilePath().startsWith(downloadDir)`: a string prefix.
        self.settings.move_files && path.to_string_lossy().starts_with(&*self.settings.downloads_dir.to_string_lossy())
    }

    /// `checkValidPath`: whether to hash the file. A mod without a hash is
    /// matched here by its exact name (case aside).
    pub fn check_valid_path(&mut self, path: &Path) -> bool {
        let file_name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let move_file = self.should_move(path);
        for m in &mut self.mods {
            if same_name(&file_name, &m.name) {
                if m.local.is_none() && m.hash.is_empty() {
                    m.local = Some(path.to_owned());
                    m.move_file = move_file;
                    return false;
                }
                return true;
            }
            if lax(&file_name) == lax(&m.name) {
                return true;
            }
        }
        false
    }

    /// `checkMatchHash`: the first unmatched mod with this hash gets the file.
    pub fn check_match_hash(&mut self, hash: &str, path: &Path) -> bool {
        let move_file = self.should_move(path);
        match self.mods.iter_mut().find(|m| m.local.is_none() && m.hash.eq_ignore_ascii_case(hash)) {
            Some(m) => {
                m.local = Some(path.to_owned());
                m.move_file = move_file;
                true
            }
            None => false,
        }
    }

    /// `validateMatchedMods`: found files that are gone are not found any more.
    pub fn validate_matched_mods(&mut self) -> bool {
        let mut changed = false;
        for m in &mut self.mods {
            if m.local.as_ref().is_some_and(|p| !p.is_file()) {
                m.local = None;
                changed = true;
            }
        }
        changed
    }

    /// `runHashTask`: hash the files (a failed read is skipped) and match them.
    fn run_hashes(&mut self, pending: BTreeSet<PathBuf>) {
        for path in pending {
            let Ok(data) = std::fs::read(&path) else { continue };
            let hash = bora_net::checksum::digest_hex(self.hash.algorithm(), &data);
            self.check_match_hash(&hash, &path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha1(data: &[u8]) -> String {
        bora_net::checksum::digest_hex(Algorithm::Sha1, data)
    }

    fn md5(data: &[u8]) -> String {
        bora_net::checksum::digest_hex(Algorithm::Md5, data)
    }

    fn blocked(name: &str, hash: &str) -> BlockedMod {
        BlockedMod { name: name.into(), website_url: format!("https://example.invalid/{name}"), hash: hash.into(), ..Default::default() }
    }

    fn session(mods: Vec<BlockedMod>, hash: HashType, downloads: &Path, recursive: bool) -> Session {
        Session::new(mods, hash, Settings { downloads_dir: downloads.to_owned(), downloads_recursive: recursive, mods_dir: downloads.join("no-such-mods"), move_files: false })
    }

    #[test]
    fn lax_compare_ignores_case_and_separators() {
        assert_eq!(lax("Cool-Mod_1.0+fabric.JAR"), "cool mod 1 0 fabric jar");
        assert_eq!(lax(" a--b  c "), "a b c");
        assert_eq!(lax("cool mod 1.0.jar"), lax("COOL_MOD-1-0.jar"));
    }

    #[test]
    fn names_decide_what_is_hashed() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = session(vec![blocked("Cool-Mod-1.0.jar", "aa"), blocked("plain.jar", "")], HashType::Sha1, dir.path(), false);
        // Exact name (case aside): hashed.
        assert!(s.check_valid_path(&dir.path().join("cool-mod-1.0.JAR")));
        // Lax name: hashed.
        assert!(s.check_valid_path(&dir.path().join("cool_mod_1_0.jar")));
        // Unrelated: not hashed.
        assert!(!s.check_valid_path(&dir.path().join("other.jar")));
        // No hash and the exact name: matched without hashing.
        assert!(!s.check_valid_path(&dir.path().join("PLAIN.jar")));
        assert_eq!(s.mods[1].local.as_deref(), Some(dir.path().join("PLAIN.jar").as_path()));
        // Matched already: the same name is hashed (and then finds nothing).
        assert!(s.check_valid_path(&dir.path().join("plain.jar")));
    }

    #[test]
    fn hashes_match_the_first_unmatched_mod() {
        let mut s = Session::new(vec![blocked("a.jar", "ABCD"), blocked("b.jar", "abcd")], HashType::Sha1, Settings::default());
        assert!(s.check_match_hash("abcd", Path::new("/x/1")));
        assert!(s.check_match_hash("AbCd", Path::new("/x/2")));
        assert!(!s.check_match_hash("abcd", Path::new("/x/3")));
        assert_eq!(s.mods[0].local.as_deref(), Some(Path::new("/x/1")));
        assert_eq!(s.mods[1].local.as_deref(), Some(Path::new("/x/2")));
    }

    #[test]
    fn scan_finds_by_hash_md5_or_sha1() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Cool Mod 1.0.jar"), b"cool").unwrap();
        std::fs::write(dir.path().join("wrong.jar"), b"not it").unwrap();
        let mods = vec![blocked("cool-mod-1.0.jar", &md5(b"cool")), blocked("wrong.jar", &md5(b"other"))];
        let mut s = session(mods, HashType::Md5, dir.path(), false);
        s.start();
        assert!(s.mods[0].matched());
        assert!(!s.mods[1].matched());
        assert!(!s.all_matched());

        // The same file under sha1.
        let mut s = session(vec![blocked("cool-mod-1.0.jar", &sha1(b"cool"))], HashType::Sha1, dir.path(), false);
        s.start();
        assert!(s.all_matched());
    }

    #[test]
    fn the_right_hash_under_another_name_is_not_found() {
        // Prism hashes only files whose names look like the mod's.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("renamed.jar"), b"cool").unwrap();
        let mut s = session(vec![blocked("cool.jar", &sha1(b"cool"))], HashType::Sha1, dir.path(), false);
        s.start();
        assert!(!s.all_matched());
        // A dropped file is hashed whatever its name.
        s.add_files(&[dir.path().join("renamed.jar")]);
        assert!(s.all_matched());
    }

    #[test]
    fn subfolders_follow_downloads_dir_watch_recursive() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("sub/deeper")).unwrap();
        std::fs::write(dir.path().join("sub/deeper/cool.jar"), b"cool").unwrap();
        let mods = || vec![blocked("cool.jar", &sha1(b"cool"))];
        let mut flat = session(mods(), HashType::Sha1, dir.path(), false);
        flat.start();
        assert_eq!(flat.watched, vec![dir.path().canonicalize().unwrap()]);
        assert!(!flat.all_matched());
        let mut deep = session(mods(), HashType::Sha1, dir.path(), true);
        deep.start();
        assert_eq!(deep.watched.len(), 3);
        assert!(deep.all_matched());
    }

    #[test]
    fn central_mods_folder_is_always_recursive_and_missing_folders_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("mods/sub")).unwrap();
        std::fs::write(dir.path().join("mods/sub/cool.jar"), b"cool").unwrap();
        let settings = Settings { downloads_dir: dir.path().join("missing"), downloads_recursive: false, mods_dir: dir.path().join("mods"), move_files: false };
        let mut s = Session::new(vec![blocked("cool.jar", &sha1(b"cool"))], HashType::Sha1, settings);
        s.start();
        assert_eq!(s.watched.len(), 2);
        assert!(s.all_matched());
    }

    #[test]
    fn add_folder_and_directory_changes() {
        let (dl, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut s = session(vec![blocked("cool.jar", &sha1(b"cool"))], HashType::Sha1, dl.path(), false);
        s.start();
        assert!(!s.all_matched());
        // A file arrives in a watched folder.
        std::fs::write(dl.path().join("cool.jar"), b"cool").unwrap();
        s.directory_changed(&dl.path().canonicalize().unwrap());
        assert!(s.all_matched());
        // It vanishes.
        std::fs::remove_file(dl.path().join("cool.jar")).unwrap();
        s.directory_changed(&dl.path().canonicalize().unwrap());
        assert!(!s.all_matched());
        // Another folder.
        std::fs::write(other.path().join("COOL.jar"), b"cool").unwrap();
        s.add_folder(other.path());
        assert!(s.all_matched());
        assert_eq!(s.watched.len(), 2);
        s.add_folder(other.path());
        assert_eq!(s.watched.len(), 2);
    }

    #[test]
    fn files_from_the_downloads_folder_are_moved_when_asked() {
        let dir = tempfile::tempdir().unwrap();
        let downloads = dir.path().canonicalize().unwrap();
        std::fs::write(downloads.join("cool.jar"), b"cool").unwrap();
        let settings = Settings { downloads_dir: downloads.clone(), downloads_recursive: false, mods_dir: downloads.join("none"), move_files: true };
        let mut s = Session::new(vec![blocked("cool.jar", &sha1(b"cool"))], HashType::Sha1, settings);
        s.start();
        assert!(s.mods[0].move_file);
    }
}
