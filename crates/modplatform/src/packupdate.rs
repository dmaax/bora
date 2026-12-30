//! Updating an instance to another version of its modpack
//! (`ModrinthCreationTask::executeTask` and `FlameCreationTask::executeTask`
//! with an existing instance).

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use bora_instance::create::Staging;
use bora_instance::managed::{self, ManagedPack};
use bora_instance::pack::{ComponentEntry, PackProfileFile};

use crate::modrinth::{Modrinth, Version};
use crate::mrpack::{self, Index, PackFile, bad, safe_path};
use crate::{Error, packwiz};

/// Where replaced files wait while an update is applied, in the pack's folder
/// of the instance (`mrpack`, `flame`).
const PENDING: &str = "update-in-progress";
/// What the last update replaced, without what can be downloaded again.
const PREVIOUS: &str = "previous";
const LOADERS: [&str; 4] = ["net.neoforged", "net.minecraftforge", "net.fabricmc.fabric-loader", "org.quiltmc.quilt-loader"];

/// File moves that can be undone.
struct Moves<'a> {
    instance: &'a Path,
    /// `<folder>/update-in-progress`
    pending: PathBuf,
    done: Vec<(PathBuf, PathBuf)>,
}

impl Moves<'_> {
    fn mv(&mut self, from: &Path, to: &Path) -> Result<(), Error> {
        std::fs::create_dir_all(to.parent().unwrap_or(to))?;
        if std::fs::rename(from, to).is_err() {
            // Another file system.
            std::fs::copy(from, to)?;
            if let Err(e) = std::fs::remove_file(from) {
                let _ = std::fs::remove_file(to);
                return Err(e.into());
            }
        }
        self.done.push((from.to_owned(), to.to_owned()));
        Ok(())
    }

    /// Sets a file of the instance aside, if it exists.
    fn remove(&mut self, path: &Path) -> Result<(), Error> {
        if path.symlink_metadata().is_err() {
            return Ok(());
        }
        let relative = path.strip_prefix(self.instance).map_err(bad)?;
        let to = self.pending.join(relative);
        self.mv(path, &to)
    }

    fn place(&mut self, from: &Path, to: &Path) -> Result<(), Error> {
        self.remove(to)?;
        self.mv(from, to)
    }

    fn undo(&mut self) -> Result<(), Error> {
        while let Some((from, to)) = self.done.pop() {
            std::fs::create_dir_all(from.parent().unwrap_or(&from))?;
            if std::fs::rename(&to, &from).is_err() {
                std::fs::copy(&to, &from)?;
                std::fs::remove_file(&to)?;
            }
        }
        Ok(())
    }
}

pub(crate) fn tree(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            tree(&entry.path(), out)?;
        } else {
            out.push(entry.path());
        }
    }
    Ok(())
}

/// Both names a file can have: users turn files on and off.
fn variants(path: &Path) -> [PathBuf; 2] {
    let name = path.to_string_lossy();
    let base = name.strip_suffix(".disabled").unwrap_or(&name);
    [PathBuf::from(base), PathBuf::from(format!("{base}.disabled"))]
}

pub(crate) fn same(a: &PackFile, b: &PackFile) -> bool {
    a.sha512.eq_ignore_ascii_case(&b.sha512) && variants(&a.path) == variants(&b.path)
}

/// Downloads `version` and updates `instance`, whose game directory is `game`.
pub async fn update(api: &Modrinth, data: &Path, instance: &Path, game: &Path, version: &Version, metadata: bool, progress: &dyn Fn(usize, usize)) -> Result<(), Error> {
    let staging = Staging::new(data)?;
    let archive = mrpack::fetch(api, &staging, version).await?;
    apply(api, &staging, &archive, instance, game, version, metadata, progress).await
}

#[allow(clippy::too_many_arguments)]
pub async fn apply(
    api: &Modrinth,
    staging: &Staging,
    archive: &Path,
    instance: &Path,
    game: &Path,
    version: &Version,
    metadata: bool,
    progress: &dyn Fn(usize, usize),
) -> Result<(), Error> {
    check_pending(instance, "mrpack")?;
    // Without the old list it is unknown which files belong to the pack.
    let old = std::fs::read(instance.join("mrpack/modrinth.index.json")).map_err(|_| bad("the instance's copy of mrpack/modrinth.index.json is missing"))?;
    let old = mrpack::parse(&old)?;
    let mut pack = managed::read(instance)?.ok_or_else(|| bad("the instance does not come from a modpack"))?;
    // Unchanged files stay as they are, even if the user removed or disabled them.
    let new = mrpack::prepare(api, staging, archive, &old.files, metadata, progress).await?;

    pack.name = new.name.clone();
    pack.version_id = version.id.clone();
    pack.version_name = version.name.clone();
    commit(staging, instance, game, "mrpack", &old, &new, &pack)
}

/// An earlier update did not finish.
pub(crate) fn check_pending(instance: &Path, folder: &str) -> Result<(), Error> {
    let pending = instance.join(folder).join(PENDING);
    if pending.exists() {
        return Err(Error::Interrupted(pending));
    }
    Ok(())
}

/// Puts the staged version (`staging/minecraft`, `staging/<folder>`) in place
/// of the `old` one, undoing everything if that fails.
pub(crate) fn commit(staging: &Staging, instance: &Path, game: &Path, folder: &str, old: &Index, new: &Index, pack: &ManagedPack) -> Result<(), Error> {
    let pending = instance.join(folder).join(PENDING);
    let mut moves = Moves { instance, pending: pending.clone(), done: Vec::new() };
    if let Err(e) = replace(&mut moves, staging.path(), game, folder, old, new, pack) {
        if moves.undo().is_err() {
            return Err(Error::Interrupted(pending));
        }
        let _ = std::fs::remove_dir_all(&pending);
        return Err(e);
    }

    // What can be downloaded again is not kept; files without a download
    // (CurseForge's blocked files) are.
    let gone = old.files.iter().filter(|o| !o.downloads.is_empty() && !new.files.iter().any(|n| same(o, n)));
    if let Ok(relative) = game.strip_prefix(instance) {
        for path in gone.flat_map(|f| variants(&f.path)) {
            let _ = std::fs::remove_file(pending.join(relative).join(path));
        }
    }
    let previous = instance.join(folder).join(PREVIOUS);
    if previous.exists() {
        std::fs::remove_dir_all(&previous)?;
    }
    if pending.exists() {
        std::fs::rename(&pending, &previous)?;
    }
    Ok(())
}

fn replace(moves: &mut Moves<'_>, staging: &Path, game: &Path, folder: &str, old: &Index, new: &Index, pack: &ManagedPack) -> Result<(), Error> {
    let instance = moves.instance;
    let worlds: HashSet<_> = std::fs::read_dir(game.join("saves")).into_iter().flatten().flatten().map(|e| e.file_name()).collect();

    // Files of the old version. Worlds are never removed (D-021).
    let mut removed: HashSet<PathBuf> = old.files.iter().filter(|o| !new.files.iter().any(|n| same(o, n))).flat_map(|f| variants(&f.path)).collect();
    for list in ["overrides.txt", "client-overrides.txt"].map(|l| format!("{folder}/{l}")) {
        let text = std::fs::read_to_string(instance.join(&list)).unwrap_or_default();
        removed.extend(text.lines().filter(|l| !l.trim().is_empty()).filter_map(|l| safe_path(l.trim()).ok()));
        moves.remove(&instance.join(&list))?;
    }
    removed.retain(|p| !p.starts_with("saves"));

    // Mods the user replaced by hand would be there twice, and metadata of
    // removed mods would stay.
    let index = game.join("mods/.index");
    let coming = packwiz::read_all(&staging.join("minecraft/mods/.index"));
    for meta in packwiz::read_all(&index) {
        let file = variants(&Path::new("mods").join(&meta.file_name));
        let replaced = coming.iter().any(|c| c.provider == meta.provider && c.project_id == meta.project_id);
        if replaced || removed.contains(&file[0]) {
            moves.remove(&meta.path)?;
        }
        if replaced && safe_path(&meta.file_name).is_ok() {
            removed.extend(file);
        }
    }
    for path in &removed {
        moves.remove(&game.join(path))?;
    }

    for (from, to) in [(staging.join("minecraft"), game), (staging.join(folder), &instance.join(folder))] {
        let mut files = Vec::new();
        tree(&from, &mut files)?;
        for file in files {
            let relative = file.strip_prefix(&from).map_err(bad)?;
            let mut parts = relative.iter();
            if to == game && parts.next().is_some_and(|p| p == "saves") && parts.next().is_some_and(|world| worlds.contains(world)) {
                continue;
            }
            moves.place(&file, &to.join(relative))?;
        }
    }

    // Components the user added are kept; dependencies are resolved on launch.
    let mut profile = PackProfileFile::parse(&std::fs::read(instance.join("mmc-pack.json"))?).map_err(bad)?;
    profile.components.retain(|c| !c.dependency_only && c.uid != "net.minecraft" && !LOADERS.contains(&c.uid.as_str()));
    let loader = new.loader.iter().map(|(uid, version)| ComponentEntry { uid: uid.clone(), version: version.clone(), ..Default::default() });
    let minecraft = ComponentEntry { uid: "net.minecraft".into(), version: new.minecraft.clone(), important: true, ..Default::default() };
    profile.components.splice(0..0, std::iter::once(minecraft).chain(loader));
    std::fs::write(staging.join("mmc-pack.json"), profile.to_bytes())?;
    std::fs::copy(instance.join("instance.cfg"), staging.join("instance.cfg"))?;
    managed::update(staging, pack)?;
    for name in ["mmc-pack.json", "instance.cfg"] {
        moves.place(&staging.join(name), &instance.join(name))?;
    }
    Ok(())
}
