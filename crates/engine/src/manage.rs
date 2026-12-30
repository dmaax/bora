//! Copying, renaming and deleting instances: `InstanceCopyTask.cpp`,
//! `InstanceDirUpdate.cpp` and `InstanceList.cpp`.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail, ensure};
use bora_config::{Flavor, InstanceSettings, SettingsFile};
use bora_instance::create::{Staging, folder_name};
use bora_instance::groups::GroupList;

/// What a copy can leave out: label, and the files in the game folder.
pub const COPY_OPTIONS: [(&str, &[&str]); 8] = [
    ("Worlds", &["saves"]),
    ("Play time", &[]),
    ("Game options", &["options.txt"]),
    ("Resource packs", &["resourcepacks", "texturepacks"]),
    ("Shader packs", &["shaderpacks"]),
    ("Servers", &["servers.dat", "servers.dat_old", "server-resource-packs"]),
    ("Mods and their settings", &["coremods", "mods", "config"]),
    ("Screenshots", &["screenshots"]),
];
const PLAY_TIME: usize = 1;

struct Found {
    data: crate::Data,
    /// Not resolved: deleting a link must not delete what it points to.
    path: PathBuf,
}

fn instances(data: &crate::Data) -> Result<Vec<bora_instance::discovery::Discovered>> {
    let get = |id: &str| data.global.get(id).map(|v| v.to_qstring());
    Ok(bora_instance::discovery::discover(&bora_instance::discovery::roots(&data.path, &get("InstanceDir")?, &get("AdditionalInstanceDirs")?)))
}

fn find(dir: Option<&Path>, id: &str) -> Result<Found> {
    let data = crate::open_data(dir)?;
    let path = instances(&data)?.into_iter().find(|i| i.id == id).with_context(|| format!("there is no instance '{id}'"))?.path;
    let (parent, name) = path.parent().zip(path.file_name()).context("not an instance folder")?;
    Ok(Found { path: bora_paths::canonical(parent)?.join(name), data })
}

fn config(root: &Path) -> Result<InstanceSettings> {
    Ok(InstanceSettings::new(SettingsFile::load(&root.join("instance.cfg"), Flavor::native())?))
}

pub fn group(dir: Option<&Path>, id: &str) -> Result<Option<String>> {
    let data = crate::open_data(dir)?.path;
    Ok(GroupList::load(&data, &data.join("instances"))?.0.group_of(id).map(str::to_owned))
}

/// Takes `old` out of its group, and puts `new` into `group`.
fn regroup(data: &Path, old: &str, new: Option<(&str, &str)>) -> Result<()> {
    let (mut groups, _) = GroupList::load(data, &data.join("instances"))?;
    let before = groups.clone();
    for group in groups.groups.values_mut() {
        group.instances.remove(old);
    }
    if let Some((id, group)) = new {
        groups.groups.entry(group.to_owned()).or_default().instances.insert(id.to_owned());
    }
    if groups != before {
        bora_config::fsx::atomic_write(&GroupList::path(data), &groups.to_bytes())?;
    }
    Ok(())
}

/// Names of the instances that may use files of this one.
pub fn linked(dir: Option<&Path>, id: &str) -> Result<Vec<String>> {
    let data = crate::open_data(dir)?;
    let mut names = Vec::new();
    for other in instances(&data)?.iter().filter(|i| i.id != id) {
        let Ok(inst) = config(&other.path) else { continue };
        let links: Vec<String> = serde_json::from_str(&inst.get("linkedInstances", &data.global)?.to_qstring()).unwrap_or_default();
        if links.iter().any(|l| l == id) {
            names.push(inst.get("name", &data.global)?.to_qstring());
        }
    }
    Ok(names)
}

/// Goes through a folder's content, following links. `visit` gets each path, also relative to
/// the top, and whether it is a folder; it returns whether to go into that.
pub(crate) fn walk(top: &Path, visit: &mut dyn FnMut(&Path, &Path, bool) -> Result<bool>) -> Result<()> {
    walk_folder(top, Path::new(""), &mut Vec::new(), visit)
}

fn walk_folder(folder: &Path, relative: &Path, parents: &mut Vec<PathBuf>, visit: &mut dyn FnMut(&Path, &Path, bool) -> Result<bool>) -> Result<()> {
    let real = folder.canonicalize()?;
    ensure!(!parents.contains(&real), "{} links to a folder it is in", folder.display());
    parents.push(real);
    for entry in fs::read_dir(folder).with_context(|| format!("reading {}", folder.display()))? {
        let entry = entry?;
        let (path, relative) = (entry.path(), relative.join(entry.file_name()));
        // A link to nothing has nothing to visit.
        let Ok(info) = fs::metadata(&path) else { continue };
        if info.is_dir() {
            if visit(&path, &relative, true)? {
                walk_folder(&path, &relative, parents, visit)?;
            }
        } else if info.is_file() {
            visit(&path, &relative, false)?;
        }
    }
    parents.pop();
    Ok(())
}

/// `keep` is by `COPY_OPTIONS`; `copied` is called after each file. Returns the new id.
pub fn copy(dir: Option<&Path>, id: &str, name: &str, group: &str, keep: [bool; 8], copied: &mut dyn FnMut()) -> Result<String> {
    let (name, group) = (name.trim(), group.trim());
    ensure!(!name.is_empty(), "the instance needs a name");
    let Found { mut data, path } = find(dir, id)?;
    let left_out: Vec<&str> = COPY_OPTIONS.iter().zip(keep).filter(|(_, keep)| !keep).flat_map(|(o, _)| o.1).copied().collect();
    let skip = |relative: &Path| {
        let mut parts = relative.iter().map(|p| p.to_string_lossy().to_lowercase());
        let game = parts.next().is_some_and(|p| p == "minecraft" || p == ".minecraft");
        game && parts.next().is_some_and(|p| left_out.contains(&p.as_str()))
    };
    let staging = Staging::new(&data.path)?;
    walk(&path, &mut |from, relative, is_dir| {
        let target = staging.path().join(relative);
        if skip(relative) {
            return Ok(false);
        }
        if is_dir {
            fs::create_dir_all(target)?;
        } else {
            fs::copy(from, target).with_context(|| format!("copying {}", from.display()))?;
            copied();
        }
        Ok(true)
    })?;

    let mut inst = config(staging.path())?;
    inst.set("name", name, &mut data.global)?;
    inst.set("uuid", bora_config::create_instance_uuid().map_err(|e| anyhow!("system RNG unavailable: {e}"))?, &mut data.global)?;
    if !keep[PLAY_TIME] {
        inst.reset("totalTimePlayed", &mut data.global)?;
        inst.reset("lastTimePlayed", &mut data.global)?;
    }
    let new = staging.free_id(name);
    staging.place(&new, Some(group).filter(|g| !g.is_empty()))?;
    Ok(new)
}

/// Whether renaming an instance also renames its folder, unless told otherwise.
pub fn renames_folder(dir: Option<&Path>) -> Result<bool> {
    Ok(crate::open_data(dir)?.global.get("InstRenamingMode")?.to_qstring() == "PhysicalDir")
}

/// Returns the instance's id, which is the name of its folder.
pub fn rename(dir: Option<&Path>, id: &str, name: &str, folder: bool) -> Result<String> {
    let name = name.trim();
    ensure!(!name.is_empty(), "the instance needs a name");
    let Found { mut data, mut path } = find(dir, id)?;
    let mut new = id.to_owned();
    if folder && folder_name(name) != id {
        let linked = linked(dir, id)?;
        if !linked.is_empty() {
            bail!("the folder must keep its name, because other instances use its files: {}", linked.join(", "));
        }
        new = folder_name(name);
        let target = path.with_file_name(&new);
        // On some systems, this is the same folder in another case.
        ensure!(!target.exists() || target.canonicalize()? == path.canonicalize()?, "there already is a folder named \"{new}\"");
        let group = group(dir, id)?;
        fs::rename(&path, &target).context("renaming the folder")?;
        path = target;
        if let Some(group) = group {
            regroup(&data.path, id, Some((&new, &group)))?;
        }
    }
    config(&path)?.set("name", name, &mut data.global)?;
    Ok(new)
}

/// An instance in the trash.
pub struct Trashed {
    pub id: String,
    group: Option<String>,
    path: PathBuf,
    /// Where its shortcuts were, that are in the trash too.
    shortcuts: Vec<PathBuf>,
}

/// `trashInstance`: the instance, then its shortcuts (each deleted if it cannot
/// go to the trash).
pub fn trash(dir: Option<&Path>, id: &str) -> Result<Trashed> {
    let Found { data, path } = find(dir, id)?;
    let group = group(dir, id)?;
    let shortcuts = crate::shortcuts::tracked(dir, id).unwrap_or_default();
    trash::delete(&path)?;
    // It is gone either way, and must stay restorable.
    let _ = regroup(&data.path, id, None);
    let shortcuts = crate::shortcuts::remove_all(&shortcuts, true);
    Ok(Trashed { id: id.to_owned(), group, path, shortcuts })
}

/// For when there is no trash (`deleteInstance`, which deletes the shortcuts too).
pub fn delete(dir: Option<&Path>, id: &str) -> Result<()> {
    let Found { data, path } = find(dir, id)?;
    let shortcuts = crate::shortcuts::tracked(dir, id).unwrap_or_default();
    remove(&path)?;
    crate::shortcuts::remove_all(&shortcuts, false);
    regroup(&data.path, id, None)
}

/// The number of shortcuts deleting the instance also deletes.
pub fn shortcut_count(dir: Option<&Path>, id: &str) -> Result<usize> {
    Ok(crate::shortcuts::tracked(dir, id)?.len())
}

/// `FS::deletePath`: a file, a link or a folder.
pub(crate) fn remove_any(path: &Path) -> Result<()> {
    if path.is_dir() && !path.is_symlink() {
        fs::remove_dir_all(path)?;
    } else {
        fs::remove_file(path)?;
    }
    Ok(())
}

/// Deletes a folder for good, or only the link to it.
pub(crate) fn remove(path: &Path) -> Result<()> {
    if path.is_symlink() {
        fs::remove_file(path)?;
    } else {
        fs::remove_dir_all(path)?;
    }
    Ok(())
}

/// Whether `restore` works on this system.
pub const CAN_RESTORE: bool = cfg!(any(windows, target_os = "linux"));

#[cfg(any(windows, target_os = "linux"))]
pub fn restore(dir: Option<&Path>, trashed: &Trashed) -> Result<()> {
    ensure!(!trashed.path.exists(), "there is a new instance in {}", trashed.path.display());
    let items = trash::os_limited::list()?.into_iter().filter(|i| i.original_path() == trashed.path);
    let item = items.max_by_key(|i| i.time_deleted).context("it is no longer in the trash")?;
    trash::os_limited::restore_all([item])?;
    if let Some(group) = &trashed.group {
        regroup(&crate::open_data(dir)?.path, &trashed.id, Some((&trashed.id, group)))?;
    }
    // undoTrashInstance: a shortcut whose place is taken stays in the trash.
    let mut lost = Vec::new();
    for shortcut in &trashed.shortcuts {
        let item = trash::os_limited::list()?.into_iter().filter(|i| i.original_path() == *shortcut).max_by_key(|i| i.time_deleted);
        match item {
            Some(item) if !shortcut.exists() => {
                if trash::os_limited::restore_all([item]).is_err() {
                    lost.push(shortcut.display().to_string());
                }
            }
            _ => lost.push(shortcut.display().to_string()),
        }
    }
    ensure!(lost.is_empty(), "restored, but these shortcuts are still in the trash: {}", lost.join(", "));
    Ok(())
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn restore(_: Option<&Path>, _: &Trashed) -> Result<()> {
    bail!("restore it from the trash by hand")
}

// The trash itself is not tested here: it would be the real one.
#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("instances");
        for file in ["mods/a.jar", "saves/w/level.dat", "options.txt", "modsettings/x"] {
            let path = root.join("a/minecraft").join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, file).unwrap();
        }
        fs::write(root.join("a/mmc-pack.json"), r#"{"formatVersion":1,"components":[]}"#).unwrap();
        fs::write(root.join("a/instance.cfg"), "[General]\nConfigVersion=1.3\nInstanceType=OneSix\nname=A\nuuid=1\ntotalTimePlayed=50\n").unwrap();
        fs::write(dir.path().join("instgroups.json"), r#"{"formatVersion":"1","groups":{"G":{"instances":["a"]}}}"#).unwrap();
        (dir, root)
    }

    #[test]
    fn copies_what_was_chosen() {
        let (dir, root) = setup();
        let data = Some(dir.path());
        let mut keep = [true; 8];
        (keep[0], keep[1], keep[6]) = (false, false, false);
        let mut files = 0;
        assert_eq!(copy(data, "a", "A/B", "H", keep, &mut || files += 1).unwrap(), "A-B");
        let game = root.join("A-B/minecraft");
        assert!(!game.join("saves").exists() && !game.join("mods").exists());
        assert!(game.join("options.txt").exists() && game.join("modsettings/x").exists());
        assert_eq!(files, 4);
        let cfg = fs::read_to_string(root.join("A-B/instance.cfg")).unwrap();
        assert!(cfg.contains("name=A/B") && !cfg.contains("totalTimePlayed=50") && !cfg.contains("uuid=1\n"), "{cfg}");
        assert_eq!(group(data, "A-B").unwrap().as_deref(), Some("H"));
        assert!(fs::read_to_string(root.join("a/instance.cfg")).unwrap().contains("totalTimePlayed=50"));
        assert!(fs::read_dir(dir.path().join(".staging")).unwrap().next().is_none());
    }

    #[test]
    fn renames_the_folder_if_wanted() {
        let (dir, root) = setup();
        let data = Some(dir.path());
        assert_eq!(rename(data, "a", "New", false).unwrap(), "a");
        assert!(fs::read_to_string(root.join("a/instance.cfg")).unwrap().contains("name=New"));
        copy(data, "a", "Taken", "", [true; 8], &mut || ()).unwrap();
        assert!(rename(data, "a", "Taken", true).is_err());
        assert_eq!(rename(data, "a", "New", true).unwrap(), "New");
        assert!(!root.join("a").exists());
        assert_eq!(group(data, "New").unwrap().as_deref(), Some("G"));

        // Not while another instance uses its files.
        let cfg = root.join("Taken/instance.cfg");
        fs::write(&cfg, fs::read_to_string(&cfg).unwrap() + "linkedInstances=\"[\\\"New\\\"]\"\n").unwrap();
        assert_eq!(linked(data, "New").unwrap(), ["Taken"]);
        assert!(rename(data, "New", "Newer", true).is_err());
        assert!(root.join("New").exists());
    }

    #[test]
    fn deletes_only_the_instance() {
        let (dir, root) = setup();
        let data = Some(dir.path());
        for id in ["", ".", "..", "../instances/a", "b"] {
            assert!(delete(data, id).is_err(), "{id}");
        }
        #[cfg(unix)]
        {
            let outside = dir.path().join("outside");
            fs::rename(root.join("a"), &outside).unwrap();
            std::os::unix::fs::symlink(&outside, root.join("a")).unwrap();
            delete(data, "a").unwrap();
            assert!(outside.join("minecraft/mods/a.jar").exists());
            fs::rename(&outside, root.join("a")).unwrap();
        }
        delete(data, "a").unwrap();
        assert!(!root.join("a").exists() && root.exists());
        assert_eq!(group(data, "a").unwrap(), None);
    }
}
