//! Exporting the files of an instance: `.packignore` and the default
//! exclusions (port of `FileIgnoreProxy.cpp` and `SeparatorPrefixTree.h`), the
//! file list (`MMCZip::collectFileListRecursively`) and the archive
//! (`archive/ExportToZipTask.cpp`, `archive/ArchiveWriter.cpp`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

/// `SeparatorPrefixTree<'/'>`: a set of paths, where a path also covers
/// everything below it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrefixTree {
    children: BTreeMap<String, PrefixTree>,
    contained: bool,
}

impl PrefixTree {
    /// `insert`: like Prism, inserting a path drops what was below it.
    pub fn insert(&mut self, path: &str) {
        match path.split_once('/') {
            None => {
                self.children.insert(path.to_owned(), PrefixTree { children: BTreeMap::new(), contained: true });
            }
            Some((prefix, rest)) => self.children.entry(prefix.to_owned()).or_default().insert(rest),
        }
    }

    /// `covers`: the path, or one of its parents, is in the tree.
    pub fn covers(&self, path: &str) -> bool {
        if self.contained {
            return true;
        }
        let (prefix, rest) = path.split_once('/').unwrap_or((path, ""));
        self.children.get(prefix).is_some_and(|child| child.covers(rest))
    }

    /// `toStringList`: below each name first, then the name itself.
    pub fn to_list(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (key, child) in &self.children {
            out.extend(child.to_list().into_iter().map(|p| format!("{key}/{p}")));
            if child.contained {
                out.push(key.clone());
            }
        }
        out
    }
}

/// `FileIgnoreProxy` without the tree view: what an export leaves out.
/// Paths are relative to the instance's root, with `/`.
#[derive(Debug, Clone)]
pub struct PackIgnore {
    root: PathBuf,
    /// The paths of `.packignore` (`m_blocked`).
    pub blocked: PrefixTree,
    names: Vec<String>,
    suffixes: Vec<String>,
    paths: PrefixTree,
}

/// `ExportInstanceDialog::ignoreFileName`
pub const IGNORE_FILE: &str = ".packignore";

fn relative(root: &Path, path: &Path) -> String {
    let rel = path.strip_prefix(root).unwrap_or(path);
    rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")
}

impl PackIgnore {
    /// The exclusions of `ExportInstanceDialog` and `ExportPackDialog`, and the
    /// instance's `.packignore` (`loadBlockedPathsFromFile`).
    pub fn new(instance_root: &Path, game_root: &Path) -> PackIgnore {
        let prefix = relative(instance_root, game_root);
        let mut paths = PrefixTree::default();
        for path in ["logs", "crash-reports", ".cache", ".fabric", ".quilt"] {
            paths.insert(&if prefix.is_empty() { path.to_owned() } else { format!("{prefix}/{path}") });
        }
        let mut blocked = PrefixTree::default();
        if let Ok(data) = std::fs::read(instance_root.join(IGNORE_FILE)) {
            // `split('\n', Qt::SkipEmptyParts)`
            for line in String::from_utf8_lossy(&data).split('\n').filter(|l| !l.is_empty()) {
                blocked.insert(line);
            }
        }
        PackIgnore {
            root: instance_root.to_owned(),
            blocked,
            names: [".DS_Store", "thumbs.db", "Thumbs.db"].map(str::to_owned).to_vec(),
            suffixes: Vec::new(),
            paths,
        }
    }

    /// `ignoreFilesWithSuffix().append(…)`
    pub fn ignore_suffix(&mut self, suffix: &str) {
        self.suffixes.push(suffix.to_owned());
    }

    /// `ignoreFilesWithPath().insert(…)`, for an absolute path in the instance.
    pub fn ignore_path(&mut self, path: &Path) {
        self.paths.insert(&relative(&self.root, path));
    }

    /// `ignoreFile`
    fn ignored(&self, path: &Path) -> bool {
        let name = path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
        self.names.iter().any(|n| *n == name) || self.suffixes.iter().any(|s| name.ends_with(s.as_str())) || self.paths.covers(&relative(&self.root, path))
    }

    /// `filterFile`: true = the file is left out.
    pub fn excludes(&self, path: &Path) -> bool {
        self.blocked.covers(&relative(&self.root, path)) || self.ignored(path)
    }

    /// `saveBlockedPathsToFile`, which Prism does whenever its dialog closes.
    pub fn save(&self) -> std::io::Result<()> {
        bora_config::fsx::atomic_write(&self.root.join(IGNORE_FILE), self.blocked.to_list().join("\n").as_bytes())
    }
}

/// `QDir`'s default sort, `Name | IgnoreCase`.
fn sorted(mut entries: Vec<PathBuf>) -> Vec<PathBuf> {
    let key = |p: &PathBuf| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    entries.sort_by(|a, b| key(a).to_lowercase().cmp(&key(b).to_lowercase()).then_with(|| key(a).cmp(&key(b))));
    entries
}

/// `MMCZip::collectFileListRecursively`: the files below `root`, those in
/// subfolders first, without the ones `excludes` rejects. As with `QDir::Files`
/// without `QDir::Hidden`, hidden files (names starting with a dot) are not
/// taken, but hidden folders are searched; links are followed.
pub fn collect_files(root: &Path, excludes: &dyn Fn(&Path) -> bool) -> std::io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut parents = Vec::new();
    collect(root, excludes, &mut files, &mut parents)?;
    Ok(files)
}

fn collect(dir: &Path, excludes: &dyn Fn(&Path) -> bool, files: &mut Vec<PathBuf>, parents: &mut Vec<PathBuf>) -> std::io::Result<()> {
    // A link to a parent folder would never end (D-030).
    let real = dir.canonicalize()?;
    if parents.contains(&real) {
        return Ok(());
    }
    parents.push(real);
    let (mut dirs, mut found) = (Vec::new(), Vec::new());
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        // Broken links are neither (`QDir::System` is not asked for).
        let Ok(meta) = std::fs::metadata(&path) else { continue };
        if meta.is_dir() {
            dirs.push(path);
        } else if meta.is_file() && !path.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')) {
            found.push(path);
        }
    }
    for sub in sorted(dirs) {
        collect(&sub, excludes, files, parents)?;
    }
    files.extend(sorted(found).into_iter().filter(|f| !excludes(f)));
    parents.pop();
    Ok(())
}

/// What goes into an archive (`ExportToZipTask`'s arguments).
pub struct ZipContents<'a> {
    /// Files are stored relative to this folder.
    pub base: &'a Path,
    pub files: &'a [PathBuf],
    /// `m_destinationPrefix`, such as `overrides/`.
    pub prefix: &'a str,
    /// `addExtraFile`: written first.
    pub extra: Vec<(String, Vec<u8>)>,
    /// `setExcludeFiles`: relative paths left out.
    pub exclude: BTreeSet<String>,
}

/// `ExportToZipTask::exportZip`; the output is removed when it fails.
/// `progress` gets the files done and their total.
pub fn write_zip(output: &Path, contents: &ZipContents, progress: &mut dyn FnMut(usize, usize)) -> std::io::Result<()> {
    let result = zip_into(output, contents, progress);
    if result.is_err() {
        let _ = std::fs::remove_file(output);
    }
    result
}

fn zip_into(output: &Path, c: &ZipContents, progress: &mut dyn FnMut(usize, usize)) -> std::io::Result<()> {
    if !c.base.is_dir() {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "Folder doesn't exist"));
    }
    let mut zip = zip::ZipWriter::new(BufWriter::new(File::create(output)?));
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in &c.extra {
        zip.start_file(name.as_str(), options.unix_permissions(0o644)).map_err(std::io::Error::other)?;
        zip.write_all(data)?;
    }
    let output_real = output.canonicalize().ok();
    for (done, file) in c.files.iter().enumerate() {
        progress(done + 1, c.files.len());
        let rel = relative(c.base, file);
        // The archive could be written into the instance (D-030).
        if c.exclude.contains(&rel) || file.canonicalize().ok() == output_real {
            continue;
        }
        let failed = |e: std::io::Error| std::io::Error::new(e.kind(), format!("Could not read and compress {rel}: {e}"));
        let mut source = File::open(file).map_err(failed)?;
        let meta = source.metadata().map_err(failed)?;
        let mut options = options.large_file(meta.len() >= 0xffff_0000);
        if let Some(time) = meta.modified().ok().and_then(zip_time) {
            options = options.last_modified_time(time);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            options = options.unix_permissions(meta.permissions().mode() & 0o7777);
        }
        zip.start_file(format!("{}{rel}", c.prefix), options).map_err(std::io::Error::other)?;
        std::io::copy(&mut source, &mut zip).map_err(failed)?;
    }
    zip.finish().map_err(std::io::Error::other)?.flush()
}

/// A file's time for a zip entry, which has no time zone; libarchive
/// writes local time.
fn zip_time(time: std::time::SystemTime) -> Option<zip::DateTime> {
    let local = jiff::Timestamp::try_from(time).ok()?.to_zoned_datetime(jiff::tz::TimeZone::system());
    let n = |v: i8| v as u8;
    zip::DateTime::from_date_and_time(local.year() as u16, n(local.month()), n(local.day()), n(local.hour()), n(local.minute()), n(local.second())).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_tree_follows_prism() {
        let mut tree = PrefixTree::default();
        tree.insert("a/b");
        tree.insert("c");
        assert!(tree.covers("a/b") && tree.covers("a/b/c.txt") && tree.covers("c/d"));
        assert!(!tree.covers("a") && !tree.covers("a/bc") && !tree.covers("d"));
        tree.insert("a/b/x");
        assert_eq!(tree.to_list(), ["a/b/x", "a/b", "c"]);
        // A path replaces what was below it.
        tree.insert("a");
        assert_eq!(tree.to_list(), ["a", "c"]);
        // As in Prism, a trailing slash covers nothing below the folder.
        let mut tree = PrefixTree::default();
        tree.insert("mods/");
        assert!(!tree.covers("mods/x.jar"));
    }

    fn write(path: &Path, data: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, data).unwrap();
    }

    #[test]
    fn packignore_and_default_exclusions() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let game = root.join(".minecraft");
        write(&root.join(IGNORE_FILE), "\n.minecraft/saves\nnotes.txt\n.minecraft/saves/w\n");
        for f in ["instance.cfg", "notes.txt", ".hidden", ".minecraft/logs/latest.log", ".minecraft/.fabric/x", ".minecraft/saves/w/level.dat", ".minecraft/Thumbs.db", ".minecraft/.cache/c", ".minecraft/options.txt", ".minecraft/config/.dot/a.cfg", "B.txt", "a.txt"] {
            write(&root.join(f), "x");
        }
        let filter = PackIgnore::new(root, &game);
        let files = collect_files(root, &|f| filter.excludes(f)).unwrap();
        let rel: Vec<String> = files.iter().map(|f| relative(root, f)).collect();
        // Hidden folders are searched, hidden files are not taken.
        assert_eq!(rel, [".minecraft/config/.dot/a.cfg", ".minecraft/options.txt", "a.txt", "B.txt", "instance.cfg"]);
        filter.save().unwrap();
        assert_eq!(std::fs::read_to_string(root.join(IGNORE_FILE)).unwrap(), ".minecraft/saves/w\n.minecraft/saves\nnotes.txt");
    }

    #[test]
    fn zip_has_extra_files_first_and_leaves_out_excluded() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("game");
        write(&base.join("mods/a.jar"), "a");
        write(&base.join("config/c.txt"), "c");
        let files = collect_files(&base, &|_| false).unwrap();
        let output = base.join("out.zip");
        let contents = ZipContents { base: &base, files: &files, prefix: "overrides/", extra: vec![("index.json".into(), b"{}".to_vec())], exclude: ["mods/a.jar".to_owned()].into() };
        let mut seen = Vec::new();
        write_zip(&output, &contents, &mut |done, total| seen.push((done, total))).unwrap();
        assert_eq!(seen, [(1, 2), (2, 2)]);
        let mut zip = zip::ZipArchive::new(File::open(&output).unwrap()).unwrap();
        assert_eq!(zip.file_names().collect::<Vec<_>>(), ["index.json", "overrides/config/c.txt"]);
        let mut text = String::new();
        std::io::Read::read_to_string(&mut zip.by_name("overrides/config/c.txt").unwrap(), &mut text).unwrap();
        assert_eq!(text, "c");
        // An existing archive inside the folder is not put into itself.
        let files = collect_files(&base, &|_| false).unwrap();
        let contents = ZipContents { base: &base, files: &files, prefix: "", extra: Vec::new(), exclude: BTreeSet::new() };
        write_zip(&output, &contents, &mut |_, _| {}).unwrap();
        let zip = zip::ZipArchive::new(File::open(&output).unwrap()).unwrap();
        assert_eq!(zip.file_names().collect::<Vec<_>>(), ["config/c.txt", "mods/a.jar"]);
        // A failed export leaves nothing behind.
        let missing = dir.path().join("nothing");
        let contents = ZipContents { base: &missing, files: &[], prefix: "", extra: Vec::new(), exclude: BTreeSet::new() };
        assert!(write_zip(&dir.path().join("bad.zip"), &contents, &mut |_, _| {}).is_err());
        assert!(!dir.path().join("bad.zip").exists());
    }

    #[cfg(unix)]
    #[test]
    fn links_are_followed_but_not_in_circles() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("i");
        write(&root.join("d/f.txt"), "f");
        std::os::unix::fs::symlink(&root, root.join("d/loop")).unwrap();
        std::os::unix::fs::symlink(root.join("d/f.txt"), root.join("link.txt")).unwrap();
        std::os::unix::fs::symlink(root.join("gone"), root.join("broken.txt")).unwrap();
        let files = collect_files(&root, &|_| false).unwrap();
        let rel: Vec<String> = files.iter().map(|f| relative(&root, f)).collect();
        assert_eq!(rel, ["d/f.txt", "link.txt"]);
    }
}
