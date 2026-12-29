//! Importing an instance: port of Prism 12.0.0's `InstanceImportTask.cpp`
//! (type detection in `processZipPack`, `processMultiMC`, `installIcon`),
//! `archive/ExtractZipTask.cpp` (extracting one folder of the archive) and
//! `icons/IconUtils.cpp` (`findBestIconIn`).
//!
//! Only the parts that need no network live here: what an archive or a folder
//! is, extracting or copying it safely into a staging folder, and finishing a
//! Prism/MultiMC instance. Downloading and the Modrinth route are in the engine.
//!
//! Differences from Prism (D-034): folders can be imported as well as archives;
//! the nested root is matched as a whole folder name (Prism's `startsWith`
//! also takes `Foobar/` for the root `Foo`); entries that are links, or paths
//! that would leave the instance, fail the import instead of being written.

use std::path::{Component, Path, PathBuf};

use crate::create::{CreateError, Staging};

/// `InstanceImportTask::ModpackType`
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackType {
    /// A Prism/MultiMC instance; `root` is the folder holding `instance.cfg`
    /// (`/`-separated, empty = the top).
    MultiMc { root: String },
    Modrinth,
    Technic,
    /// CurseForge (`manifest.json`).
    Flame,
}

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("Unable to open supplied modpack zip file: {0}")]
    Open(String),
    #[error("Archive does not contain a recognized modpack type.")]
    Unknown,
    #[error("{0} would be outside of the instance")]
    Outside(String),
    #[error("{0} is a symbolic link, which is not imported")]
    Link(String),
    #[error(transparent)]
    Create(#[from] CreateError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Settings(#[from] bora_config::SettingsError),
    #[error(transparent)]
    Ini(#[from] bora_config::IniError),
}

/// `cleanPath` in `InstanceImportTask.cpp`.
fn clean_path(path: &str) -> String {
    match path {
        "." => String::new(),
        path => path.strip_prefix("./").unwrap_or(path).to_owned(),
    }
}

/// `QFileInfo(name).path()`: the folder part, `.` without one.
fn folder_of(name: &str) -> &str {
    match name.rsplit_once('/') {
        Some(("", _)) => "/",
        Some((folder, _)) => folder,
        None => ".",
    }
}

/// The `detectInstance` callback for one archive entry; `None` = keep looking.
/// Modrinth, Technic and CurseForge files only count at the top; `instance.cfg`
/// anywhere, and its folder is the instance.
fn detect_name(name: &str) -> Option<PackType> {
    match name {
        "modrinth.index.json" => Some(PackType::Modrinth),
        "bin/modpack.jar" | "bin/version.json" => Some(PackType::Technic),
        "manifest.json" => Some(PackType::Flame),
        _ if name.rsplit('/').next() == Some("instance.cfg") => Some(PackType::MultiMc { root: clean_path(folder_of(name)) }),
        _ => None,
    }
}

fn open_zip(archive: &Path) -> Result<zip::ZipArchive<std::fs::File>, ImportError> {
    let file = std::fs::File::open(archive).map_err(|e| ImportError::Open(format!("{}: {e}", archive.display())))?;
    zip::ZipArchive::new(file).map_err(|e| ImportError::Open(format!("{}: {e}", archive.display())))
}

/// `processZipPack`: the first entry, in archive order, that says what it is.
pub fn detect_archive(archive: &Path) -> Result<PackType, ImportError> {
    let zip = open_zip(archive)?;
    // Central directory order, which is the order the entries were written in.
    (0..zip.len()).filter_map(|i| zip.name_for_index(i)).find_map(detect_name).ok_or(ImportError::Unknown)
}

/// The same for a folder: the files at the top first, then the nearest
/// `instance.cfg` below (folders in name order, links not followed).
pub fn detect_folder(folder: &Path) -> Result<PackType, ImportError> {
    for name in ["modrinth.index.json", "bin/modpack.jar", "bin/version.json", "manifest.json", "instance.cfg"] {
        if folder.join(name).is_file() {
            return detect_name(name).ok_or(ImportError::Unknown);
        }
    }
    let mut level = vec![PathBuf::new()];
    while !level.is_empty() {
        let mut next = Vec::new();
        for rel in level {
            let mut entries: Vec<_> = std::fs::read_dir(folder.join(&rel))?.filter_map(Result::ok).collect();
            entries.sort_by_key(|e| e.file_name());
            for entry in entries {
                if entry.file_type()?.is_dir() {
                    let sub = rel.join(entry.file_name());
                    if folder.join(&sub).join("instance.cfg").is_file() {
                        return Ok(PackType::MultiMc { root: slashed(&sub) });
                    }
                    next.push(sub);
                }
            }
        }
        level = next;
    }
    Err(ImportError::Unknown)
}

fn slashed(path: &Path) -> String {
    path.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")
}

/// A relative path made only of plain names; anything else would leave the target.
fn inside(name: &str) -> Option<PathBuf> {
    let path = Path::new(name);
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(out)
}

/// `ExtractZipTask::extractZip`: the entries below `root` (all of them when it
/// is empty) into `target`. Fails on paths outside `target` and on links; what
/// was written stays, the caller drops the staging folder.
pub fn extract(archive: &Path, root: &str, target: &Path, progress: &mut dyn FnMut(usize, usize)) -> Result<usize, ImportError> {
    let mut zip = open_zip(archive)?;
    let prefix = if root.is_empty() { String::new() } else { format!("{}/", root.trim_end_matches('/')) };
    let total = zip.len();
    let mut written = 0;
    for i in 0..total {
        progress(i + 1, total);
        let mut entry = zip.by_index(i).map_err(|e| ImportError::Open(e.to_string()))?;
        let raw = entry.name().to_owned();
        let name = raw.strip_prefix("./").unwrap_or(&raw);
        let Some(relative) = name.strip_prefix(prefix.as_str()) else { continue };
        let relative = relative.trim_start_matches('/');
        if relative.is_empty() {
            continue;
        }
        let path = inside(relative).filter(|p| !p.as_os_str().is_empty()).ok_or_else(|| ImportError::Outside(raw.clone()))?;
        if entry.is_symlink() {
            return Err(ImportError::Link(raw));
        }
        let out = target.join(&path);
        if entry.is_dir() {
            std::fs::create_dir_all(&out)?;
            continue;
        }
        std::fs::create_dir_all(out.parent().unwrap_or(target))?;
        let mut file = std::fs::File::create(&out)?;
        std::io::copy(&mut entry, &mut file)?;
        // `extractFinished` makes everything readable and writable for the user;
        // files created here already are.
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&out, std::fs::Permissions::from_mode((mode & 0o777) | 0o600))?;
        }
        written += 1;
    }
    Ok(written)
}

/// Copies the folder below `root` into `target`. Links are followed only when
/// they point into the folder (a loop is not followed twice); others fail.
pub fn copy_folder(folder: &Path, root: &str, target: &Path, progress: &mut dyn FnMut(usize)) -> Result<usize, ImportError> {
    let source = folder.join(root);
    let real_root = source.canonicalize()?;
    let mut done = 0;
    let mut parents = Vec::new();
    copy_into(&source, &real_root, target, &mut parents, &mut done, progress)?;
    Ok(done)
}

fn copy_into(dir: &Path, real_root: &Path, target: &Path, parents: &mut Vec<PathBuf>, done: &mut usize, progress: &mut dyn FnMut(usize)) -> Result<(), ImportError> {
    let real = dir.canonicalize()?;
    if parents.contains(&real) {
        return Ok(());
    }
    parents.push(real);
    std::fs::create_dir_all(target)?;
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        if entry.file_type()?.is_symlink() {
            let shown = path.strip_prefix(real_root).unwrap_or(&path).display().to_string();
            match path.canonicalize() {
                Ok(to) if to.starts_with(real_root) => {}
                _ => return Err(ImportError::Link(shown)),
            }
        }
        let out = target.join(entry.file_name());
        let meta = std::fs::metadata(&path)?;
        if meta.is_dir() {
            copy_into(&path, real_root, &out, parents, done, progress)?;
        } else if meta.is_file() {
            std::fs::copy(&path, &out)?;
            *done += 1;
            progress(*done);
        }
    }
    parents.pop();
    Ok(())
}

/// `IconUtils::isIconSuffix`
pub const ICON_SUFFIXES: [&str; 7] = ["svg", "png", "ico", "gif", "jpg", "jpeg", "webp"];

/// `QFileInfo::completeBaseName` and `suffix`.
fn split_name(name: &str) -> (&str, &str) {
    name.rsplit_once('.').unwrap_or((name, ""))
}

/// `IconUtils::findBestIconIn`: a file directly in `folder` named `key` or
/// `key.<icon suffix>`.
pub fn find_best_icon(folder: &Path, key: &str) -> Option<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder).ok()?.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.is_file()).collect();
    files.sort();
    files.into_iter().find(|p| {
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let (base, suffix) = split_name(&name);
        (base == key || name == key) && ICON_SUFFIXES.contains(&suffix)
    })
}

/// `installIcon` in `InstanceImportTask.cpp`: the pack's icon becomes the
/// icon `key` (`IconList::installIcon`, replacing the one of that key).
/// Returns whether an icon was installed.
///
/// D-034: the `icon.png` fallbacks are not used for the built-in key
/// `default`, which Prism would replace for every instance.
pub fn install_icon(root: &Path, key: &str, icons: &Path) -> std::io::Result<bool> {
    // `FS::getSafePathInRoot`: the key is a file name, nothing more.
    if inside(key).is_none_or(|p| p.components().count() != 1) {
        return Ok(false);
    }
    let mut found = find_best_icon(root, key);
    if found.is_none() && key != "default" {
        found = find_best_icon(root, "icon.png").or_else(|| find_best_icon(&root.join("overrides"), "icon.png"));
    }
    let Some(icon) = found else { return Ok(false) };
    let suffix = icon.extension().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    std::fs::create_dir_all(icons)?;
    // `iconFileExists` + `deleteIcon`
    for entry in std::fs::read_dir(icons)?.filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        let (base, s) = split_name(&name);
        if base == key && ICON_SUFFIXES.contains(&s) && entry.path().is_file() {
            std::fs::remove_file(entry.path())?;
        }
    }
    std::fs::copy(&icon, icons.join(format!("{key}.{suffix}")))?;
    Ok(true)
}

/// `processMultiMC`: the time played is reset, the instance gets its own
/// uuid and the new name, and its icon is installed. Returns the icon key.
pub fn finish_multimc(root: &Path, name: &str, icons: &Path) -> Result<String, ImportError> {
    use bora_config::{Flavor, InstanceSettings, SettingsFile};
    let mut inst = InstanceSettings::new(SettingsFile::load(&root.join("instance.cfg"), Flavor::native())?);
    let mut global = crate::create::default_global(root)?;
    inst.reset("totalTimePlayed", &mut global)?;
    inst.reset("lastTimePlayed", &mut global)?;
    let uuid = bora_config::create_instance_uuid().map_err(std::io::Error::other)?;
    inst.set("uuid", uuid.as_str(), &mut global)?;
    inst.set("name", name, &mut global)?;
    let key = inst.get("iconKey", &global)?.to_qstring();
    install_icon(root, &key, icons)?;
    Ok(key)
}

/// Where a Prism/MultiMC instance comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Archive(PathBuf),
    Folder(PathBuf),
}

/// What [`import_multimc`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Imported {
    /// Folder name of the new instance.
    pub id: String,
    pub path: PathBuf,
    pub icon_key: String,
}

/// Stages, finishes and commits a Prism/MultiMC instance found below `root`
/// of `source` (from [`detect_archive`] / [`detect_folder`]). Nothing stays
/// behind when it fails.
pub fn import_multimc(
    data_root: &Path,
    source: &Source,
    root: &str,
    name: &str,
    group: Option<&str>,
    icons: &Path,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<Imported, ImportError> {
    let staging = Staging::new(data_root)?;
    match source {
        Source::Archive(archive) => {
            extract(archive, root, staging.path(), progress)?;
        }
        Source::Folder(folder) => {
            copy_folder(folder, root, staging.path(), &mut |done| progress(done, 0))?;
        }
    }
    if !staging.path().join("instance.cfg").is_file() {
        return Err(ImportError::Unknown);
    }
    let icon_key = finish_multimc(staging.path(), name, icons)?;
    let id = staging.free_id(name);
    let path = staging.place(&id, group)?;
    Ok(Imported { id, path, icon_key })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zip(path: &Path, entries: &[(&str, &str)]) {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (name, data) in entries {
            if let Some(dir) = name.strip_suffix('/') {
                zip.add_directory(dir, zip::write::SimpleFileOptions::default()).unwrap();
            } else {
                zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
                zip.write_all(data.as_bytes()).unwrap();
            }
        }
        zip.finish().unwrap();
    }

    #[test]
    fn detects_like_prism() {
        assert_eq!(detect_name("modrinth.index.json"), Some(PackType::Modrinth));
        assert_eq!(detect_name("overrides/modrinth.index.json"), None);
        assert_eq!(detect_name("bin/modpack.jar"), Some(PackType::Technic));
        assert_eq!(detect_name("bin/version.json"), Some(PackType::Technic));
        assert_eq!(detect_name("manifest.json"), Some(PackType::Flame));
        assert_eq!(detect_name("overrides/manifest.json"), None);
        assert_eq!(detect_name("instance.cfg"), Some(PackType::MultiMc { root: String::new() }));
        assert_eq!(detect_name("./instance.cfg"), Some(PackType::MultiMc { root: String::new() }));
        assert_eq!(detect_name("My Pack/instance.cfg"), Some(PackType::MultiMc { root: "My Pack".into() }));
        assert_eq!(detect_name("./a/b/instance.cfg"), Some(PackType::MultiMc { root: "a/b".into() }));
        assert_eq!(detect_name("a/instance.cfg.bak"), None);

        let dir = tempfile::tempdir().unwrap();
        // The first entry that tells wins, even a nested instance before a manifest.
        let first = dir.path().join("first.zip");
        zip(&first, &[("x/readme.txt", ""), ("x/instance.cfg", ""), ("manifest.json", "{}")]);
        assert_eq!(detect_archive(&first).unwrap(), PackType::MultiMc { root: "x".into() });
        let flame = dir.path().join("flame.zip");
        zip(&flame, &[("manifest.json", "{}"), ("overrides/a/instance.cfg", "")]);
        assert_eq!(detect_archive(&flame).unwrap(), PackType::Flame);
        let none = dir.path().join("none.zip");
        zip(&none, &[("readme.txt", "")]);
        assert!(matches!(detect_archive(&none), Err(ImportError::Unknown)));
        std::fs::write(dir.path().join("bad.zip"), "not a zip").unwrap();
        assert!(matches!(detect_archive(&dir.path().join("bad.zip")), Err(ImportError::Open(_))));
    }

    #[test]
    fn detects_folders() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().join("top");
        std::fs::create_dir_all(top.join("a/b")).unwrap();
        std::fs::write(top.join("a/b/instance.cfg"), "").unwrap();
        assert_eq!(detect_folder(&top).unwrap(), PackType::MultiMc { root: "a/b".into() });
        std::fs::create_dir_all(top.join("c")).unwrap();
        std::fs::write(top.join("c/instance.cfg"), "").unwrap();
        // The nearest one.
        assert_eq!(detect_folder(&top).unwrap(), PackType::MultiMc { root: "c".into() });
        std::fs::write(top.join("instance.cfg"), "").unwrap();
        assert_eq!(detect_folder(&top).unwrap(), PackType::MultiMc { root: String::new() });
        std::fs::write(top.join("modrinth.index.json"), "").unwrap();
        assert_eq!(detect_folder(&top).unwrap(), PackType::Modrinth);
        std::fs::create_dir_all(dir.path().join("empty/x")).unwrap();
        assert!(matches!(detect_folder(&dir.path().join("empty")), Err(ImportError::Unknown)));
    }

    #[test]
    fn extracts_only_the_instance_and_stays_inside() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("p.zip");
        zip(&archive, &[("Pack/", ""), ("Pack/instance.cfg", "name=x\n"), ("Pack/.minecraft/options.txt", "o"), ("Packed/other.txt", "no"), ("readme.txt", "no")]);
        let out = dir.path().join("out");
        std::fs::create_dir(&out).unwrap();
        assert_eq!(extract(&archive, "Pack", &out, &mut |_, _| {}).unwrap(), 2);
        assert_eq!(std::fs::read_to_string(out.join(".minecraft/options.txt")).unwrap(), "o");
        assert!(!out.join("other.txt").exists() && !out.join("ed").exists() && !out.join("readme.txt").exists());

        for evil in ["../evil.txt", "a/../../evil.txt"] {
            let archive = dir.path().join("evil.zip");
            let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
            zip.start_file("instance.cfg", zip::write::SimpleFileOptions::default()).unwrap();
            zip.start_file(evil, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(b"x").unwrap();
            zip.finish().unwrap();
            let out = dir.path().join("evil-out");
            std::fs::create_dir_all(&out).unwrap();
            let result = extract(&archive, "", &out, &mut |_, _| {});
            assert!(matches!(result, Err(ImportError::Outside(_))), "{evil}: {result:?}");
            assert!(!dir.path().join("evil.txt").exists());
        }

        // As in Prism, a leading slash is dropped.
        let archive = dir.path().join("abs.zip");
        zip(&archive, &[("instance.cfg", ""), ("/abs/file.txt", "x")]);
        let out = dir.path().join("abs-out");
        std::fs::create_dir_all(&out).unwrap();
        extract(&archive, "", &out, &mut |_, _| {}).unwrap();
        assert!(out.join("abs/file.txt").is_file());

        let archive = dir.path().join("link.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
        zip.start_file("instance.cfg", zip::write::SimpleFileOptions::default()).unwrap();
        zip.add_symlink("mods", "/etc", zip::write::SimpleFileOptions::default()).unwrap();
        zip.finish().unwrap();
        let out = dir.path().join("link-out");
        std::fs::create_dir_all(&out).unwrap();
        assert!(matches!(extract(&archive, "", &out, &mut |_, _| {}), Err(ImportError::Link(_))));
        assert!(!out.join("mods").exists());
    }

    #[cfg(unix)]
    #[test]
    fn copies_folders_without_leaving_them() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(src.join("mods")).unwrap();
        std::fs::write(src.join("instance.cfg"), "").unwrap();
        std::fs::write(src.join("mods/a.jar"), "a").unwrap();
        std::os::unix::fs::symlink(src.join("mods/a.jar"), src.join("b.jar")).unwrap();
        std::os::unix::fs::symlink(&src, src.join("mods/loop")).unwrap();
        let out = dir.path().join("out");
        assert_eq!(copy_folder(&src, "", &out, &mut |_| {}).unwrap(), 3);
        assert_eq!(std::fs::read_to_string(out.join("b.jar")).unwrap(), "a");
        assert!(!std::fs::symlink_metadata(out.join("b.jar")).unwrap().file_type().is_symlink());

        std::fs::write(dir.path().join("secret"), "s").unwrap();
        std::os::unix::fs::symlink(dir.path().join("secret"), src.join("secret")).unwrap();
        let out = dir.path().join("out2");
        assert!(matches!(copy_folder(&src, "", &out, &mut |_| {}), Err(ImportError::Link(_))));
        assert!(!out.join("secret").exists());
    }

    #[test]
    fn icons_follow_prism() {
        let dir = tempfile::tempdir().unwrap();
        let (root, icons) = (dir.path().join("i"), dir.path().join("icons"));
        std::fs::create_dir_all(root.join("overrides")).unwrap();
        std::fs::write(root.join("overrides/icon.png"), "o").unwrap();
        assert!(!install_icon(&root, "default", &icons).unwrap());
        assert!(install_icon(&root, "mine", &icons).unwrap());
        assert_eq!(std::fs::read_to_string(icons.join("mine.png")).unwrap(), "o");
        std::fs::write(root.join("mine.svg"), "s").unwrap();
        assert!(install_icon(&root, "mine", &icons).unwrap());
        // The old file of that key is replaced.
        assert!(!icons.join("mine.png").exists());
        assert_eq!(std::fs::read_to_string(icons.join("mine.svg")).unwrap(), "s");
        assert!(!install_icon(&root, "../x", &icons).unwrap());
        std::fs::write(root.join("notes.txt"), "").unwrap();
        assert_eq!(find_best_icon(&root, "notes"), None);
    }

    #[test]
    fn imports_a_nested_instance() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let archive = dir.path().join("Exported.zip");
        let cfg = "[General]\nConfigVersion=1.3\nInstanceType=OneSix\nname=Old\niconKey=myicon\ntotalTimePlayed=500\nlastTimePlayed=40\nuuid=0123456789abcdef0123456789abcdef\nUnknownKey=kept\n";
        zip(&archive, &[("Exported/instance.cfg", cfg), ("Exported/mmc-pack.json", "{}"), ("Exported/myicon.png", "png"), ("Exported/minecraft/options.txt", "o")]);
        let PackType::MultiMc { root } = detect_archive(&archive).unwrap() else { panic!() };
        let source = Source::Archive(archive);
        let icons = data.join("icons");
        let done = import_multimc(&data, &source, &root, "New name", Some("Group"), &icons, &mut |_, _| {}).unwrap();
        assert_eq!(done.id, "New name");
        assert_eq!(done.icon_key, "myicon");
        let ini = bora_config::IniFile::load_file(&done.path.join("instance.cfg"), bora_config::Flavor::native()).unwrap();
        let text = |k: &str| ini.get(k).map(|v| v.to_qstring());
        assert_eq!(text("name").as_deref(), Some("New name"));
        assert_eq!(text("UnknownKey").as_deref(), Some("kept"));
        assert_eq!(text("totalTimePlayed"), None);
        assert_eq!(text("lastTimePlayed"), None);
        let uuid = text("uuid").unwrap();
        assert!(uuid.len() == 32 && uuid != "0123456789abcdef0123456789abcdef");
        assert_eq!(std::fs::read_to_string(done.path.join("minecraft/options.txt")).unwrap(), "o");
        assert_eq!(std::fs::read_to_string(icons.join("myicon.png")).unwrap(), "png");
        let (groups, _) = crate::groups::GroupList::load(&data, &data.join("instances")).unwrap();
        assert!(groups.groups["Group"].instances.contains("New name"));
        // The same again gets a free folder.
        let again = import_multimc(&data, &source, &root, "New name", None, &icons, &mut |_, _| {}).unwrap();
        assert_eq!(again.id, "New name(1)");
        // A failure leaves nothing.
        let bad = dir.path().join("bad.zip");
        zip(&bad, &[("x/readme.txt", "")]);
        assert!(import_multimc(&data, &Source::Archive(bad), "x", "n", None, &icons, &mut |_, _| {}).is_err());
        assert_eq!(std::fs::read_dir(data.join(".staging")).unwrap().count(), 0);
        assert_eq!(std::fs::read_dir(data.join("instances")).unwrap().count(), 2);
    }
}
