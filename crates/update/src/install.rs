//! Installing a downloaded (and verified) release.
//!
//! Port of `PrismUpdaterApp::backupAppDir`, `unpackArchive`,
//! `unpackAndInstall` and `moveAndFinishUpdate`
//! (`updater/prismupdater/PrismUpdater.cpp`): the files of the installation
//! (from `manifest.txt`, else a best guess) are copied into
//! `backup_<version>` and removed, the archive is unpacked under the data
//! dir, and the updater from the unpacked release copies it over the
//! installation. Beyond Prism (D-047): a failed copy, unpack or hand-over
//! restores the backup (rollback), archives are unpacked without leaving the
//! target folder, and an AppImage is replaced in place instead of running
//! AppImageUpdate.

use std::io::Write as _;
use std::path::{Component, Path, PathBuf};

use crate::Error;
use crate::markers::{self, BACKUP_PATH, RELEASE_DIR, UNPACK_MARKER};

/// `logUpdate`: the update log (`logs/bora_update.log`), and the updater's
/// own log through `debug`.
pub struct UpdateLog {
    path: PathBuf,
    /// The updater's own log (and stderr with `--debug`).
    pub debug: Box<dyn Fn(&str) + Send + Sync>,
}

impl UpdateLog {
    pub fn new(data: &Path, debug: Box<dyn Fn(&str) + Send + Sync>) -> Self {
        UpdateLog { path: markers::update_log(data), debug }
    }

    /// A log that only writes the update log.
    pub fn quiet(data: &Path) -> Self {
        Self::new(data, Box::new(|_| {}))
    }

    pub fn log(&self, msg: &str) {
        (self.debug)(msg);
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let res = std::fs::OpenOptions::new().create(true).append(true).open(&self.path).and_then(|mut f| writeln!(f, "{msg}"));
        if let Err(e) = res {
            (self.debug)(&format!("Failed to write update log: {e}"));
        }
    }

    /// `clearUpdateLog`.
    pub fn clear(&self) {
        let _ = std::fs::remove_file(&self.path);
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// `manifest.txt` in `root`: one name or glob per line.
fn read_manifest(root: &Path, log: &UpdateLog) -> Vec<String> {
    let path = root.join("manifest.txt");
    if !path.is_file() {
        return Vec::new();
    }
    log.log(&format!("Reading manifest from {}", path.display()));
    match std::fs::read_to_string(&path) {
        Ok(text) => text.split('\n').map(|l| l.trim().to_owned()).filter(|l| !l.is_empty()).collect(),
        Err(e) => {
            log.log(&format!("Could not read manifest: {e}"));
            Vec::new()
        }
    }
}

/// The files of a Bora installation when there is no `manifest.txt`
/// (Prism's best guess lists its own Linux and Windows files).
pub fn best_guess() -> Vec<String> {
    let exe = if cfg!(windows) { ".exe" } else { "" };
    let mut list: Vec<String> = ["bora", "bora-cli", "bora-updater"].iter().map(|n| format!("{n}{exe}")).collect();
    list.extend(["jars", "lib", "share", "manifest.txt"].map(String::from));
    list
}

/// `QDir` name filters: `*` and `?`, case-sensitive.
fn glob(pattern: &[char], name: &[char]) -> bool {
    match (pattern.first(), name.first()) {
        (None, None) => true,
        (Some('*'), _) => glob(&pattern[1..], name) || (!name.is_empty() && glob(pattern, &name[1..])),
        (Some('?'), Some(_)) => glob(&pattern[1..], &name[1..]),
        (Some(p), Some(n)) if p == n => glob(&pattern[1..], &name[1..]),
        _ => false,
    }
}

/// A path relative to `root` that stays inside it.
fn inside(root: &Path, rel: &str) -> Option<PathBuf> {
    let rel = Path::new(rel);
    if rel.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir)) { Some(root.join(rel)) } else { None }
}

/// The entries of `root` a manifest line names (`QDirListing` with the line
/// as a name filter, or the relative path itself).
fn matches(root: &Path, line: &str) -> Vec<PathBuf> {
    if line.contains(['*', '?']) && !line.contains(['/', '\\']) {
        let pattern: Vec<char> = line.chars().collect();
        let mut out: Vec<PathBuf> = std::fs::read_dir(root)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| glob(&pattern, &e.file_name().to_string_lossy().chars().collect::<Vec<_>>()))
            .map(|e| e.path())
            .collect();
        out.sort();
        return out;
    }
    inside(root, line).filter(|p| p.exists() || p.is_symlink()).into_iter().collect()
}

/// `FS::copy(...).overwrite(true)`: files and folders.
fn copy_all(from: &Path, to: &Path) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(from)?;
    if meta.is_dir() {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            copy_all(&e.path(), &to.join(e.file_name()))?;
        }
        Ok(())
    } else {
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        #[cfg(unix)]
        if meta.file_type().is_symlink() {
            let target = std::fs::read_link(from)?;
            let _ = std::fs::remove_file(to);
            return std::os::unix::fs::symlink(target, to);
        }
        // a running program cannot be overwritten on Linux ("Text file busy"),
        // but it can be replaced
        let tmp = to.with_file_name(format!(".{}.bora-new", to.file_name().unwrap_or_default().to_string_lossy()));
        std::fs::copy(from, &tmp)?;
        std::fs::rename(&tmp, to).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
    }
}

fn remove_all(p: &Path) -> std::io::Result<()> {
    if std::fs::symlink_metadata(p)?.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) }
}

/// `backup_<version>` with Prism's forbidden characters replaced.
pub fn backup_dir_name(version: &str, commit: &str) -> String {
    let clean: String = version.chars().map(|c| if "\\/:*?\"<>|".contains(c) { '_' } else { c }).collect();
    if commit.is_empty() { format!("backup_{clean}") } else { format!("backup_{clean}-{commit}") }
}

/// `backupAppDir`: copies the installation's files into `root/backup_…` and
/// removes them; the backup's path goes into `.bora_update_backup_path.txt`.
pub fn backup_app_dir(root: &Path, data: &Path, version: &str, commit: &str, log: &UpdateLog) -> Result<PathBuf, Error> {
    let mut list = read_manifest(root, log);
    if list.is_empty() {
        list = best_guess();
        log.log("manifest.txt empty or missing. making best guess at files to back up.");
    }
    log.log(&format!("Backing up:\n  {}", list.join(",\n  ")));
    let backup = root.join(backup_dir_name(version, commit));
    if backup.exists() {
        // an earlier attempt for the same version
        remove_all(&backup)?;
    }
    std::fs::create_dir_all(&backup)?;
    std::fs::write(data.join(BACKUP_PATH), backup.to_string_lossy().as_bytes())?;
    log.log(&format!("Backing up install at {}", root.display()));
    for line in &list {
        let found = matches(root, line);
        if found.is_empty() {
            log.log(&format!("File doesn't exist, ignoring: {}", root.join(line).display()));
        }
        for path in found {
            if path == backup || path.file_name().is_some_and(|n| n.to_string_lossy().starts_with("backup_")) {
                continue;
            }
            let rel = path.strip_prefix(root).unwrap_or(&path);
            log.log(&format!("Backing up and then removing {}", path.display()));
            if let Err(e) = copy_all(&path, &backup.join(rel)) {
                // nothing is removed that is not backed up; give up before touching more
                log.log(&format!("Failed to backup {} to {}: {e}", path.display(), backup.join(rel).display()));
                restore_backup(&backup, root, log);
                return Err(Error::Io(format!("backing up {}: {e}", path.display())));
            }
            if let Err(e) = remove_all(&path) {
                log.log(&format!("Failed to remove {}: {e}", path.display()));
            }
        }
    }
    Ok(backup)
}

/// Rollback (Bora): the backup is copied back over the installation.
pub fn restore_backup(backup: &Path, root: &Path, log: &UpdateLog) -> bool {
    log.log(&format!("Restoring the backup {} to {}", backup.display(), root.display()));
    let mut ok = true;
    for e in std::fs::read_dir(backup).into_iter().flatten().flatten() {
        if let Err(err) = copy_all(&e.path(), &root.join(e.file_name())) {
            log.log(&format!("Failed to restore {}: {err}", e.path().display()));
            ok = false;
        }
    }
    ok
}

/// The backup the last [`backup_app_dir`] made.
pub fn recorded_backup(data: &Path) -> Option<PathBuf> {
    std::fs::read_to_string(data.join(BACKUP_PATH)).ok().map(|s| PathBuf::from(s.trim())).filter(|p| p.is_dir())
}

/// `unpackArchive`: a `.zip` or `.tar.gz` into `<data>/bora_update_release`
/// (emptied first). No entry may leave that folder.
pub fn unpack_archive(archive: &Path, data: &Path, log: &UpdateLog) -> Result<PathBuf, Error> {
    let out = data.join(RELEASE_DIR);
    if out.exists() {
        remove_all(&out)?;
    }
    std::fs::create_dir_all(&out)?;
    let name = archive.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    let result = if name.ends_with(".zip") {
        unzip(archive, &out)
    } else if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        untar(archive, &out)
    } else {
        Err(Error::Refused(format!("{name} is not a .zip or .tar.gz archive")))
    };
    match result {
        Ok(files) => {
            log.log(&format!("Extracted the following to \"{}\":\n  {}", out.display(), files.join("\n  ")));
            Ok(out)
        }
        Err(e) => {
            log.log(&format!("Failed to extract {} to {}: {e}", archive.display(), out.display()));
            Err(e)
        }
    }
}

fn unzip(archive: &Path, out: &Path) -> Result<Vec<String>, Error> {
    let file = std::fs::File::open(archive)?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| Error::Format(e.to_string()))?;
    let mut names = Vec::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| Error::Format(e.to_string()))?;
        let Some(rel) = entry.enclosed_name() else { return Err(Error::Refused(format!("the archive has an unsafe path: {}", entry.name()))) };
        let dest = out.join(&rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&dest)?;
            continue;
        }
        if entry.is_symlink() {
            return Err(Error::Refused(format!("the archive has a symbolic link: {}", entry.name())));
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut f = std::fs::File::create(&dest)?;
        std::io::copy(&mut entry, &mut f)?;
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(mode & 0o777))?;
        }
        names.push(rel.to_string_lossy().into_owned());
    }
    Ok(names)
}

fn untar(archive: &Path, out: &Path) -> Result<Vec<String>, Error> {
    let file = std::fs::File::open(archive)?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
    let mut names = Vec::new();
    for entry in tar.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        let kind = entry.header().entry_type();
        if kind.is_symlink() || kind.is_hard_link() {
            let target = entry.link_name()?.unwrap_or_default().into_owned();
            // a link may only point to a sibling path inside the release
            let base = path.parent().unwrap_or(Path::new(""));
            let depth_ok = {
                let mut depth: i64 = base.components().filter(|c| matches!(c, Component::Normal(_))).count() as i64;
                let mut ok = !target.is_absolute();
                for c in target.components() {
                    match c {
                        Component::ParentDir => depth -= 1,
                        Component::Normal(_) => depth += 1,
                        Component::CurDir => {}
                        _ => ok = false,
                    }
                    ok &= depth >= 0;
                }
                ok
            };
            if !depth_ok || kind.is_hard_link() {
                return Err(Error::Refused(format!("the archive has a link out of the release: {}", path.display())));
            }
        }
        if !entry.unpack_in(out)? {
            return Err(Error::Refused(format!("the archive has an unsafe path: {}", path.display())));
        }
        if !kind.is_dir() {
            names.push(path.to_string_lossy().into_owned());
        }
    }
    Ok(names)
}

/// Writes the unpack marker: the installation the unpacked release is for.
pub fn write_unpack_marker(release: &Path, target: &Path) -> Result<(), Error> {
    std::fs::write(release.join(UNPACK_MARKER), target.to_string_lossy().as_bytes())?;
    Ok(())
}

/// The installation an unpacked release (`root`) is for; `None` when `root`
/// is not one. An empty marker means the parent folder (Prism's guess).
pub fn read_unpack_marker(root: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(root.join(UNPACK_MARKER)).ok()?;
    let target = text.trim();
    Some(if target.is_empty() { root.join("..") } else { PathBuf::from(target) })
}

/// `moveAndFinishUpdate`: copies the unpacked release in `root` into
/// `target`; writes the success or fail marker (a copy of the update log)
/// and removes the lock. On failure the backup is restored (Bora). Returns
/// whether it all went well.
pub fn finish(root: &Path, target: &Path, data: &Path, log: &UpdateLog) -> bool {
    log.log("Finishing update process");
    let mut list = read_manifest(root, log);
    if list.is_empty() {
        // Prism lists the target here; the release's own files are what is installed
        log.log(&format!("Manifest empty, making best guess of the directory contents of {}", root.display()));
        let mut names: Vec<String> = std::fs::read_dir(root).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        list = names;
    }
    list.retain(|l| l != UNPACK_MARKER);
    log.log(&format!("Installing the following to {} :\n {}", target.display(), list.join(",\n  ")));
    log.log(&format!("Installing from {}", root.display()));
    let mut error = false;
    for line in &list {
        let found = matches(root, line);
        if found.is_empty() {
            log.log(&format!("File doesn't exist, ignoring: {}", root.join(line).display()));
        }
        for path in found {
            if path.file_name().is_some_and(|n| n == UNPACK_MARKER) {
                continue;
            }
            let rel = path.strip_prefix(root).unwrap_or(&path);
            let dest = target.join(rel);
            log.log(&format!("Installing {} from {}", dest.display(), path.display()));
            if let Err(e) = copy_all(&path, &dest) {
                log.log(&format!("Failed copy {} to {}: {e}", path.display(), dest.display()));
                error = true;
            }
        }
    }
    if error {
        log.log("There were errors installing the update.");
        if let Some(backup) = recorded_backup(data) {
            restore_backup(&backup, target, log);
        }
        let _ = std::fs::copy(log.path(), data.join(markers::FAIL));
    } else {
        log.log("Update succeed.");
        let _ = std::fs::copy(log.path(), data.join(markers::SUCCESS));
    }
    let _ = std::fs::remove_file(data.join(markers::LOCK));
    !error
}

/// Bora's AppImage update (Prism starts `AppImageUpdate`): the verified
/// AppImage replaces `$APPIMAGE`; the old one stays as `<name>.backup` until
/// the new one is in place, and comes back if that fails.
pub fn replace_appimage(new: &Path, appimage: &Path, log: &UpdateLog) -> Result<(), Error> {
    let name = appimage.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let staged = appimage.with_file_name(format!(".{name}.bora-new"));
    let backup = appimage.with_file_name(format!("{name}.backup"));
    std::fs::copy(new, &staged)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))?;
    }
    log.log(&format!("Replacing {}", appimage.display()));
    let _ = std::fs::remove_file(&backup);
    std::fs::rename(appimage, &backup).inspect_err(|_| {
        let _ = std::fs::remove_file(&staged);
    })?;
    if let Err(e) = std::fs::rename(&staged, appimage) {
        log.log(&format!("Failed to replace {}: {e}; restoring it", appimage.display()));
        let _ = std::fs::rename(&backup, appimage);
        let _ = std::fs::remove_file(&staged);
        return Err(e.into());
    }
    let _ = std::fs::remove_file(&backup);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(p: &Path, text: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    #[test]
    fn globs_like_qdir_filters() {
        let g = |p: &str, n: &str| glob(&p.chars().collect::<Vec<_>>(), &n.chars().collect::<Vec<_>>());
        assert!(g("Qt*.dll", "Qt6Core.dll"));
        assert!(g("*", "anything"));
        assert!(g("a?c", "abc"));
        assert!(!g("Qt*.dll", "qt6core.dll"));
        assert!(!g("a?c", "ac"));
        assert!(inside(Path::new("/r"), "../x").is_none());
        assert!(inside(Path::new("/r"), "/etc").is_none());
        assert_eq!(inside(Path::new("/r"), "lib/x").unwrap(), Path::new("/r/lib/x"));
    }

    #[test]
    fn backup_then_finish_then_rollback() {
        let dir = tempfile::tempdir().unwrap();
        let (root, data) = (dir.path().join("app"), dir.path().join("app"));
        write(&root.join(crate::LAUNCHER_BINARY), "old gui");
        write(&root.join(crate::UPDATER_BINARY), "old updater");
        write(&root.join("lib/libx.so"), "old lib");
        write(&root.join("portable.txt"), "");
        write(&root.join("instances/a/instance.cfg"), "user data");
        let log = UpdateLog::quiet(&data);
        let backup = backup_app_dir(&root, &data, "1.0.0", "", &log).unwrap();
        assert_eq!(backup, root.join("backup_1.0.0"));
        assert!(!root.join(crate::LAUNCHER_BINARY).exists() && !root.join("lib").exists());
        assert_eq!(std::fs::read_to_string(backup.join("lib/libx.so")).unwrap(), "old lib");
        // user data is not part of the installation
        assert!(root.join("instances/a/instance.cfg").exists() && root.join("portable.txt").exists());
        assert_eq!(recorded_backup(&data).unwrap(), backup);

        let release = dir.path().join("release");
        write(&release.join(crate::LAUNCHER_BINARY), "new gui");
        write(&release.join(crate::UPDATER_BINARY), "new updater");
        write(&release.join("lib/libx.so"), "new lib");
        write_unpack_marker(&release, &root).unwrap();
        assert_eq!(read_unpack_marker(&release).unwrap(), root);
        markers::Lock::default().write(&data.join(markers::LOCK)).unwrap();
        assert!(finish(&release, &root, &data, &log));
        assert_eq!(std::fs::read_to_string(root.join(crate::LAUNCHER_BINARY)).unwrap(), "new gui");
        assert_eq!(std::fs::read_to_string(root.join("lib/libx.so")).unwrap(), "new lib");
        // the marker is not installed (the next updater would think it is unpacked)
        assert!(!root.join(UNPACK_MARKER).exists());
        assert!(data.join(markers::SUCCESS).exists() && !data.join(markers::LOCK).exists());
        assert!(std::fs::read_to_string(data.join(markers::SUCCESS)).unwrap().contains("Update succeed."));

        // a release with a manifest naming a file that cannot be written: rollback
        std::fs::remove_file(data.join(markers::SUCCESS)).unwrap();
        let bad = dir.path().join("bad");
        write(&bad.join("manifest.txt"), "bora\nlib\n");
        write(&bad.join(crate::LAUNCHER_BINARY), "broken gui");
        write(&bad.join("lib"), "a file where the target has a folder");
        assert!(!finish(&bad, &root, &data, &log));
        assert!(data.join(markers::FAIL).exists());
        assert_eq!(std::fs::read_to_string(root.join(crate::LAUNCHER_BINARY)).unwrap(), "old gui");
        assert_eq!(std::fs::read_to_string(root.join("lib/libx.so")).unwrap(), "old lib");
    }

    #[test]
    fn manifest_globs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(&root.join("manifest.txt"), "Qt*.dll\nbora.exe\n\nmissing\n");
        write(&root.join("Qt6Core.dll"), "");
        write(&root.join("Qt6Gui.dll"), "");
        write(&root.join("bora.exe"), "");
        write(&root.join("keep.txt"), "");
        let log = UpdateLog::quiet(root);
        let backup = backup_app_dir(root, root, "1.0/beta", "abc", &log).unwrap();
        assert_eq!(backup.file_name().unwrap(), "backup_1.0_beta-abc");
        assert!(backup.join("Qt6Core.dll").exists() && backup.join("Qt6Gui.dll").exists() && backup.join("bora.exe").exists());
        assert!(root.join("keep.txt").exists() && !root.join("bora.exe").exists());
        assert!(std::fs::read_to_string(log.path()).unwrap().contains("File doesn't exist, ignoring"));
    }

    fn tar_gz(path: &Path, entries: &[(&str, &[u8])], links: &[(&str, &str)]) {
        let f = std::fs::File::create(path).unwrap();
        let mut b = tar::Builder::new(flate2::write::GzEncoder::new(f, flate2::Compression::fast()));
        for (name, data) in entries {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o755);
            h.set_entry_type(tar::EntryType::Regular);
            // set_path refuses "..": write the raw name
            let raw = &mut h.as_old_mut().name;
            raw[..name.len()].copy_from_slice(name.as_bytes());
            h.set_cksum();
            b.append(&h, *data).unwrap();
        }
        for (name, target) in links {
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(tar::EntryType::Symlink);
            h.set_size(0);
            b.append_link(&mut h, name, target).unwrap();
        }
        b.into_inner().unwrap().finish().unwrap();
    }

    #[test]
    fn unpacks_safely() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let log = UpdateLog::quiet(&data);
        let good = dir.path().join("Bora-portable.tar.gz");
        // a link inside the release is fine (Windows needs a privilege to make one)
        let links: &[(&str, &str)] = if cfg!(unix) { &[("lib/liby.so", "libx.so")] } else { &[] };
        tar_gz(&good, &[(crate::LAUNCHER_BINARY, b"gui"), ("lib/libx.so", b"lib")], links);
        let out = unpack_archive(&good, &data, &log).unwrap();
        assert_eq!(std::fs::read(out.join(crate::LAUNCHER_BINARY)).unwrap(), b"gui");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(std::fs::metadata(out.join(crate::LAUNCHER_BINARY)).unwrap().permissions().mode() & 0o111, 0o111);
        }
        let evil = dir.path().join("evil.tar.gz");
        tar_gz(&evil, &[("../escaped", b"x")], &[]);
        assert!(unpack_archive(&evil, &data, &log).is_err());
        assert!(!data.join("escaped").exists() && !dir.path().join("escaped").exists());
        let link = dir.path().join("link.tar.gz");
        tar_gz(&link, &[], &[("lib/etc", "../../../etc")]);
        assert!(matches!(unpack_archive(&link, &data, &log), Err(Error::Refused(_))));

        let zip_path = dir.path().join("Bora-portable.zip");
        {
            let mut z = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
            let opts = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
            z.start_file("bora.exe", opts).unwrap();
            z.write_all(b"exe").unwrap();
            z.start_file("../../evil.dll", opts).unwrap();
            z.write_all(b"x").unwrap();
            z.finish().unwrap();
        }
        assert!(matches!(unpack_archive(&zip_path, &data, &log), Err(Error::Refused(_))));
        assert!(unpack_archive(&dir.path().join("setup.exe"), &data, &log).is_err());
    }

    #[test]
    fn appimage_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("Bora.AppImage");
        let new = dir.path().join("download/Bora-1.0.1.AppImage");
        write(&app, "old");
        write(&new, "new");
        replace_appimage(&new, &app, &UpdateLog::quiet(dir.path())).unwrap();
        assert_eq!(std::fs::read_to_string(&app).unwrap(), "new");
        assert!(!dir.path().join("Bora.AppImage.backup").exists());
    }
}
