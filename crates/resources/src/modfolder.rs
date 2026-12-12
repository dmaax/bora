//! Port of Prism 12.0.0's `ResourceFolderModel` (the base of the mods folder
//! model): list a folder of resources (mods), install/uninstall by copying,
//! enable/disable by renaming with the `.disabled` suffix.
//!
//! Semantics mirrored from the C++:
//! * classification is by extension only (`Resource::parseFile`): a `.jar`
//!   is a ZIPFILE even when corrupt — the model lists it, metadata parsing
//!   just yields no details;
//! * `install` (`installResource`): files overwrite the destination (the
//!   plain path is deleted first, keeping any existing `.disabled` twin),
//!   folders refuse to merge, self-install refused;
//! * `uninstall` (`uninstallResource`): match by file name with a chopped
//!   `.disabled` for disabled resources, then delete;
//! * `enable` (`Resource::enable`): folders/unknown refuse; renaming
//!   `x.jar` ↔ `x.jar.disabled`, with Prism's `getUniqueResourceName`
//!   collision dance (which can produce a `.duplicate` name — a Prism
//!   quirk, ported verbatim).

use std::path::{Path, PathBuf};

use crate::modmeta::{process_zip, ModDetails};

/// `ResourceType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ResourceKind {
    #[default]
    Unknown,
    Folder,
    SingleFile,
    ZipFile,
    LiteMod,
}

/// `EnableAction`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnableAction {
    Enable,
    Disable,
    Toggle,
}

/// One listed resource: the file name as on disk (including a `.disabled`
/// suffix when disabled), its classification, and the parsed mod details
/// when the archive carried metadata.
#[derive(Debug, Clone, PartialEq)]
pub struct Resource {
    pub file_name: String,
    pub kind: ResourceKind,
    pub enabled: bool,
    pub details: Option<ModDetails>,
}

impl Resource {
    /// The name with a `.disabled` suffix chopped (how uninstall matches).
    pub fn effective_name(&self) -> &str {
        self.file_name.strip_suffix(".disabled").unwrap_or(&self.file_name)
    }
}

/// `Resource::parseFile` classification (extension only, `.disabled` first).
pub(crate) fn classify(path: &Path) -> ResourceKind {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_owned();
    if path.is_dir() {
        return ResourceKind::Folder;
    }
    if !path.is_file() {
        return ResourceKind::Unknown;
    }
    let base = name.strip_suffix(".disabled").unwrap_or(&name);
    if base.ends_with(".zip") || base.ends_with(".jar") || base.ends_with(".nilmod") {
        ResourceKind::ZipFile
    } else if base.ends_with(".litemod") {
        ResourceKind::LiteMod
    } else if base.ends_with(".disabled") {
        ResourceKind::Unknown
    } else {
        ResourceKind::SingleFile
    }
}

/// `ResourceFolderModel`.
#[derive(Debug)]
pub struct ResourceFolder {
    dir: PathBuf,
    resources: Vec<Resource>,
}

impl ResourceFolder {
    pub fn new(dir: &Path) -> Self {
        let mut out = ResourceFolder { dir: dir.to_owned(), resources: Vec::new() };
        out.update();
        out
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn size(&self) -> usize {
        self.resources.len()
    }

    pub fn at(&self, i: usize) -> Option<&Resource> {
        self.resources.get(i)
    }

    pub fn resources(&self) -> &[Resource] {
        &self.resources
    }

    /// `update()`: rescan the folder, classify, parse zip/litemod metadata,
    /// sorted by file name (our discovery order; Prism's own order is
    /// unspecified).
    pub fn update(&mut self) {
        let mut found: Vec<Resource> = Vec::new();
        let Ok(rd) = std::fs::read_dir(&self.dir) else {
            self.resources.clear();
            return;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            let Some(file_name) = path.file_name().and_then(|n| n.to_str()).map(str::to_owned) else { continue };
            // QDir without QDir::Hidden; `.index` holds the metadata.
            if file_name.starts_with('.') {
                continue;
            }
            let kind = classify(&path);
            let enabled = !file_name.ends_with(".disabled");
            let details = match kind {
                ResourceKind::ZipFile | ResourceKind::LiteMod => process_zip(&path).map(|r| r.details),
                _ => None,
            };
            found.push(Resource { file_name, kind, enabled, details });
        }
        found.sort_by(|a, b| a.file_name.cmp(&b.file_name));
        self.resources = found;
    }

    /// `installResource`: copy a file/folder resource into the model's dir.
    /// Files overwrite (the plain destination is deleted first); folders
    /// refuse to merge; self-install refused.
    pub fn install(&mut self, original: &Path) -> Result<bool, InstallError> {
        // NormalizePath: drop a trailing separator (GH-1178's QFileInfo::fileName fix)
        let mut original = original.to_path_buf();
        while original.as_os_str().to_string_lossy().ends_with('/') {
            original = original.parent().map(Path::to_path_buf).unwrap_or(original);
        }
        let original = original.as_path();
        if !original.exists() {
            return Err(InstallError::Missing(original.to_owned()));
        }
        let kind = classify(original);
        if kind == ResourceKind::Unknown {
            return Err(InstallError::Invalid(original.to_owned()));
        }
        let Some(file_name) = original.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            return Err(InstallError::Invalid(original.to_owned()));
        };
        let new_path = self.dir.join(&file_name);
        if original == new_path {
            // Overwriting the mod with itself makes no sense...
            return Err(InstallError::SelfInstall);
        }
        match kind {
            ResourceKind::SingleFile | ResourceKind::ZipFile | ResourceKind::LiteMod => {
                // The plain destination (or its .disabled twin) blocks the copy.
                let disabled_twin = self.dir.join(format!("{file_name}.disabled"));
                // `FS::deletePath` (`fs::remove_all`): a missing path is not an error.
                if (new_path.exists() || disabled_twin.exists()) && std::fs::symlink_metadata(&new_path).is_ok() {
                    std::fs::remove_file(&new_path)
                        .or_else(|_| std::fs::remove_dir_all(&new_path))
                        .map_err(|_| InstallError::Cleanup(new_path.clone()))?;
                }
                std::fs::copy(original, &new_path).map_err(|_| InstallError::Copy)?;
            }
            ResourceKind::Folder => {
                if new_path.exists() {
                    // Ignoring folder, it would merge with the destination.
                    return Err(InstallError::Merge(new_path));
                }
                copy_dir(original, &new_path).map_err(|_| InstallError::Copy)?;
            }
            ResourceKind::Unknown => unreachable!(),
        }
        self.update();
        Ok(true)
    }

    /// `uninstallResource`: delete the resource matching `file_name`
    /// (a `.disabled` suffix is chopped for disabled resources).
    pub fn uninstall(&mut self, file_name: &str) -> bool {
        let hit = self.resources.iter().position(|r| r.effective_name() == file_name);
        let Some(i) = hit else { return false };
        let path = self.dir.join(&self.resources[i].file_name);
        let gone = if path.is_dir() {
            std::fs::remove_dir_all(&path).is_ok()
        } else {
            std::fs::remove_file(&path).is_ok()
        };
        self.update();
        gone
    }

    /// `Resource::enable`: rename to/from the `.disabled` suffix. Folders
    /// and unknown types refuse; a no-op rename returns false.
    pub fn enable(&mut self, index: usize, action: EnableAction) -> bool {
        let Some(res) = self.resources.get(index) else { return false };
        if matches!(res.kind, ResourceKind::Unknown | ResourceKind::Folder) {
            return false;
        }
        let path = self.dir.join(&res.file_name);
        let enable = match action {
            EnableAction::Enable => true,
            EnableAction::Disable => false,
            EnableAction::Toggle => !res.enabled,
        };
        if res.enabled == enable {
            return false;
        }
        let target = if enable {
            let Some(base) = res.file_name.strip_suffix(".disabled") else { return false };
            base.to_owned()
        } else {
            let mut t = format!("{}.disabled", res.file_name);
            let full = self.dir.join(&t);
            if full.exists() {
                // The collision dance resolves inside the model's dir.
                t = unique_resource_name(&full.display().to_string());
                // keep it relative to the dir when the dance stayed inside
                if let Ok(stripped) = Path::new(&t).strip_prefix(&self.dir) {
                    t = stripped.display().to_string();
                }
            }
            t
        };
        let renamed = std::fs::rename(&path, self.dir.join(&target)).is_ok();
        if renamed {
            self.update();
        }
        renamed
    }
}

/// `FS::getUniqueResourceName` (the `.disabled` collision dance, ported
/// verbatim including its quirks):
/// * no `.disabled` suffix → return as-is;
/// * chopping the suffix yields a name that does not exist yet → keep the
///   `.disabled` path;
/// * otherwise → `base.duplicate`, `base.duplicate2`, … where base is the
///   name without the suffix (Prism's `completeBaseName` keeps inner
///   extensions, e.g. `mod.jar.disabled` → `mod.jar.duplicate`).
fn unique_resource_name(disabled_path: &str) -> String {
    let Some(stem) = disabled_path.strip_suffix(".disabled") else { return disabled_path.to_owned() };
    if !Path::new(stem).exists() {
        return disabled_path.to_owned();
    }
    let parent = Path::new(disabled_path).parent().unwrap_or(Path::new("."));
    let mut counter = 1;
    loop {
        let candidate = if counter == 1 {
            format!("{stem}.duplicate")
        } else {
            format!("{stem}.duplicate{counter}")
        };
        if !parent.join(&candidate).exists() {
            return parent.join(candidate).display().to_string();
        }
        counter += 1;
    }
}

/// `FS::copy` for folders: recursive.
fn copy_dir(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_dir(&from, &to)?;
        } else {
            std::fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    #[error("not an existing resource: {}", .0.display())]
    Missing(PathBuf),
    #[error("not a valid resource: {}", .0.display())]
    Invalid(PathBuf),
    #[error("self-install refused")]
    SelfInstall,
    #[error("folder would merge with {}", .0.display())]
    Merge(PathBuf),
    #[error("cleaning up the destination failed")]
    Cleanup(PathBuf),
    #[error("copy failed")]
    Copy,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resources() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/prism-src/Resources")
    }

    #[test]
    fn watch_lists_the_testdata() {
        // Port of test_addFromWatch: the fake supercoolmod.jar (14 bytes of
        // text!) and test_folder both list — classification is by extension,
        // corrupt zips are still ZIPFILEs.
        let model = ResourceFolder::new(&resources());
        assert_eq!(model.size(), 4); // supercoolmod.jar, test_resource_pack_idk.zip, another_test_folder, test_folder
        assert!(model.resources().iter().any(|r| r.file_name == "supercoolmod.jar" && r.kind == ResourceKind::ZipFile));
        assert!(model.resources().iter().any(|r| r.file_name == "test_folder" && r.kind == ResourceKind::Folder));
    }

    #[test]
    fn install_uninstall_roundtrip() {
        // Port of test_removeResource.
        let tmp = tempfile::tempdir().unwrap();
        let mut model = ResourceFolder::new(tmp.path());
        assert_eq!(model.size(), 0);

        // install the jar → 1
        model.install(&resources().join("supercoolmod.jar")).unwrap();
        assert_eq!(model.size(), 1);

        // install the folder → 2
        model.install(&resources().join("test_folder")).unwrap();
        assert_eq!(model.size(), 2);

        // uninstall the jar by name → 1
        assert!(model.uninstall("supercoolmod.jar"));
        assert_eq!(model.size(), 1);

        // uninstall the remaining one by its listed file name → 0
        let name = model.at(0).unwrap().file_name.clone();
        assert!(!name.is_empty());
        assert!(model.uninstall(&name));
        assert_eq!(model.size(), 0);
    }

    #[test]
    fn enable_disable_toggles_the_suffix() {
        // Port of test_enable_disable (the file part).
        let tmp = tempfile::tempdir().unwrap();
        let mut model = ResourceFolder::new(tmp.path());
        model.install(&resources().join("test_folder")).unwrap();
        model.install(&resources().join("supercoolmod.jar")).unwrap();
        assert_eq!(model.size(), 2);

        // find the non-folder resource (the jar)
        let idx = model.resources().iter().position(|r| r.kind != ResourceKind::Folder).unwrap();
        let initial = model.at(idx).unwrap().enabled;
        assert!(model.at(idx).unwrap().kind != ResourceKind::Folder);

        // TOGGLE → flips
        assert!(model.enable(idx, EnableAction::Toggle));
        assert_eq!(model.at(idx).unwrap().enabled, !initial);
        assert!(model.at(idx).unwrap().file_name.ends_with(".disabled"));

        // TOGGLE back → flips again
        assert!(model.enable(idx, EnableAction::Toggle));
        assert_eq!(model.at(idx).unwrap().enabled, initial);
        assert!(!model.at(idx).unwrap().file_name.ends_with(".disabled"));

        // a no-op enable returns false
        assert!(!model.enable(idx, EnableAction::Enable));

        // folders refuse
        let folder_idx = model.resources().iter().position(|r| r.kind == ResourceKind::Folder).unwrap();
        assert!(!model.enable(folder_idx, EnableAction::Toggle));
    }

    #[test]
    fn install_next_to_a_disabled_copy() {
        // `deletePath` of the missing plain file succeeds; the disabled copy stays.
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        let dst = tmp.path().join("dst");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&dst).unwrap();
        std::fs::write(src.join("a.jar"), "new").unwrap();
        std::fs::write(dst.join("a.jar.disabled"), "old").unwrap();
        let mut model = ResourceFolder::new(&dst);
        assert!(model.install(&src.join("a.jar")).unwrap());
        let names: Vec<_> = model.resources().iter().map(|r| r.file_name.as_str()).collect();
        assert_eq!(names, ["a.jar", "a.jar.disabled"]);
    }

    #[test]
    fn disabled_resources_uninstall_by_chopped_name() {
        // uninstall matches with a chopped .disabled suffix
        let tmp = tempfile::tempdir().unwrap();
        let mut model = ResourceFolder::new(tmp.path());
        model.install(&resources().join("supercoolmod.jar")).unwrap();
        assert!(model.enable(0, EnableAction::Disable));
        assert!(model.at(0).unwrap().file_name == "supercoolmod.jar.disabled");
        // by the original name (the .disabled is chopped for matching)
        assert!(model.uninstall("supercoolmod.jar"));
        assert_eq!(model.size(), 0);
    }

    #[test]
    fn unique_resource_name_dance() {
        // The .disabled collision dance, exercised directly:
        // foo.jar + foo.jar.disabled both exist → the unique name for
        // another foo.jar.disabled is foo.jar.duplicate (Prism's
        // completeBaseName keeps inner extensions).
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("foo.jar"), b"a").unwrap();
        std::fs::write(tmp.path().join("foo.jar.disabled"), b"b").unwrap();
        let dir = tmp.path().to_string_lossy().into_owned();
        let dance = format!("{dir}/foo.jar.disabled");
        assert_eq!(unique_resource_name(&dance), format!("{dir}/foo.jar.duplicate"));

        // a fresh stem (foo.jar absent) keeps the .disabled path
        let fresh = format!("{dir}/bar.jar.disabled");
        std::fs::write(tmp.path().join("bar.jar.disabled"), b"c").unwrap();
        assert_eq!(unique_resource_name(&fresh), fresh);

        // no .disabled suffix → returned untouched
        assert_eq!(unique_resource_name(&format!("{dir}/plain.jar")), format!("{dir}/plain.jar"));
    }
}