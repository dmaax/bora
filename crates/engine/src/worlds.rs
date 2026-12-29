//! The worlds of an instance: `minecraft/World.cpp` and `WorldListPage.cpp`.

use std::fs::{self, File};
use std::io::{BufReader, BufWriter};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail, ensure};
use bora_config::{Flavor, InstanceSettings, SettingsFile};
use bora_instance::create::free_name;
use bora_nbt::Value;

use crate::manage::{remove, walk};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct World {
    /// Its folder in `saves`.
    pub folder: String,
    pub name: String,
    pub game_mode: String,
    pub seed: Option<i64>,
    /// Milliseconds since 1970.
    pub last_played: i64,
    /// In bytes.
    pub size: u64,
}

impl World {
    /// Local time, for people.
    pub fn last_played(&self) -> String {
        local_time(self.last_played, "%Y-%m-%d %H:%M")
    }
}

fn local_time(milliseconds: i64, format: &str) -> String {
    let time = jiff::Timestamp::from_millisecond(milliseconds).unwrap_or_default();
    time.to_zoned_datetime(jiff::tz::TimeZone::system()).strftime(format).to_string()
}

fn root(dir: Option<&Path>, instance: &str) -> Result<(crate::Data, PathBuf)> {
    let data = crate::open_data(dir)?;
    let root = crate::find_instance(&data.path, &data.global, instance)?;
    Ok((data, root))
}

fn saves(dir: Option<&Path>, instance: &str) -> Result<PathBuf> {
    Ok(crate::game_root(&root(dir, instance)?.1).join("saves"))
}

/// The folders of the worlds, by name.
pub(crate) fn folders(saves: &Path) -> Vec<String> {
    let entries = fs::read_dir(saves).into_iter().flatten().flatten().filter(|e| e.path().join("level.dat").is_file());
    let mut folders: Vec<String> = entries.filter_map(|e| e.file_name().into_string().ok()).filter(|n| !n.starts_with('.')).collect();
    folders.sort_by_key(|n| n.to_lowercase());
    folders
}

/// The folder of an existing world.
pub(crate) fn find(saves: &Path, folder: &str) -> Result<PathBuf> {
    let entries = fs::read_dir(saves).with_context(|| format!("reading {}", saves.display()))?;
    let found = entries.flatten().find(|e| e.file_name().to_str() == Some(folder) && e.path().join("level.dat").is_file());
    Ok(found.with_context(|| format!("there is no world '{folder}'"))?.path())
}

fn get<'a>(value: &'a Value, path: &[&str]) -> Option<&'a Value> {
    path.iter().try_fold(value, |v, key| v.as_compound()?.get(*key))
}

/// `World::loadFromLevelDat`
fn read(path: &Path) -> Option<World> {
    let folder = path.file_name()?.to_str()?.to_owned();
    let file = path.join("level.dat");
    let (_, level) = bora_nbt::read_compound_gzip(&fs::read(&file).ok()?).ok()?;
    let data = get(&level, &["Data"]).filter(|d| d.as_compound().is_some())?;
    let long = |path: &[&str]| get(data, path).and_then(Value::as_i64);
    let mut seed = long(&["WorldGenSettings", "seed"]).or_else(|| long(&["RandomSeed"]));
    if seed.is_none() {
        let settings = fs::read(path.join("data/minecraft/world_gen_settings.dat")).ok().and_then(|b| bora_nbt::read_compound_gzip(&b).ok());
        seed = settings.and_then(|(_, s)| get(&s, &["data", "seed"])?.as_i64());
    }
    let modified = || Some(fs::metadata(&file).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as i64);
    Some(World {
        name: get(data, &["LevelName"]).and_then(Value::as_str).unwrap_or(&folder).to_owned(),
        game_mode: match get(data, &["GameType"]).and_then(Value::as_i32) {
            Some(0) => "Survival".into(),
            Some(1) => "Creative".into(),
            Some(2) => "Adventure".into(),
            Some(3) => "Spectator".into(),
            Some(other) => format!("Unknown ({other})"),
            None => "Undefined".into(),
        },
        seed,
        last_played: long(&["LastPlayed"]).or_else(modified).unwrap_or(0),
        size: 0,
        folder,
    })
}

/// The last played one first.
pub fn list(dir: Option<&Path>, instance: &str) -> Result<Vec<World>> {
    let saves = saves(dir, instance)?;
    let mut worlds = Vec::new();
    for entry in fs::read_dir(saves).into_iter().flatten().flatten() {
        let path = entry.path();
        // Hidden ones are unfinished copies.
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let Some(mut world) = read(&path) else { continue };
        // The size is only information.
        let _ = walk(&path, &mut |file, _, is_dir| {
            if !is_dir {
                world.size += fs::metadata(file).map_or(0, |m| m.len());
            }
            Ok(true)
        });
        worlds.push(world);
    }
    worlds.sort_by_key(|w| std::cmp::Reverse(w.last_played));
    Ok(worlds)
}

fn set_name(world: &Path, name: &str) -> Result<()> {
    let file = world.join("level.dat");
    let new = bora_nbt::replace_string_gzip(&fs::read(&file)?, &["Data", "LevelName"], name)?.context("the world has no name to change")?;
    bora_config::fsx::atomic_write(&file, &new)?;
    Ok(())
}

/// Makes a world in a hidden folder, and shows it when it is complete.
fn build(saves: &Path, name: Option<&str>, fill: impl FnOnce(&Path) -> Result<()>) -> Result<String> {
    let key = bora_config::create_instance_uuid().map_err(|e| anyhow!("system RNG unavailable: {e}"))?;
    let temporary = saves.join(format!(".new-{key}"));
    fs::create_dir_all(&temporary)?;
    let result = (|| {
        fill(&temporary)?;
        if let Some(name) = name {
            set_name(&temporary, name)?;
        }
        let world = read(&temporary).context("level.dat is missing or damaged")?;
        // Without a name, it is the one of the folder.
        let name = if world.name == world.folder { "World" } else { &world.name };
        let folder = free_name(saves, name);
        fs::rename(&temporary, saves.join(&folder))?;
        Ok(folder)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&temporary);
    }
    result
}

/// `session.lock` belongs to a running game.
fn is_lock(path: &Path) -> bool {
    path == Path::new("session.lock")
}

fn valid(name: &str) -> Result<&str> {
    let name = name.trim();
    ensure!(!name.is_empty(), "the world needs a name");
    Ok(name)
}

pub fn copy(dir: Option<&Path>, instance: &str, folder: &str, name: &str) -> Result<()> {
    let (saves, name) = (saves(dir, instance)?, valid(name)?);
    let world = find(&saves, folder)?;
    build(&saves, Some(name), |new| {
        walk(&world, &mut |from, relative, is_dir| {
            if is_dir {
                fs::create_dir_all(new.join(relative))?;
            } else if !is_lock(relative) {
                fs::copy(from, new.join(relative)).with_context(|| format!("copying {}", from.display()))?;
            }
            Ok(true)
        })
    })?;
    Ok(())
}

/// Like Prism, also renames the folder.
pub fn rename(dir: Option<&Path>, instance: &str, folder: &str, name: &str) -> Result<()> {
    let (mut data, root) = root(dir, instance)?;
    let (saves, name) = (crate::game_root(&root).join("saves"), valid(name)?);
    let world = find(&saves, folder)?;
    set_name(&world, name)?;
    if bora_instance::create::folder_name(name) == folder {
        return Ok(());
    }
    let new = free_name(&saves, name);
    fs::rename(&world, saves.join(&new)).context("the world has its new name, but its folder could not be renamed")?;
    let mut inst = InstanceSettings::new(SettingsFile::load(&root.join("instance.cfg"), Flavor::native())?);
    if inst.get("JoinWorldOnLaunch", &data.global)?.to_qstring() == folder {
        inst.set("JoinWorldOnLaunch", new, &mut data.global)?;
    }
    Ok(())
}

/// To the trash, unless `permanent`.
pub fn delete(dir: Option<&Path>, instance: &str, folder: &str, permanent: bool) -> Result<()> {
    let world = find(&saves(dir, instance)?, folder)?;
    if permanent {
        remove(&world)
    } else {
        Ok(trash::delete(&world)?)
    }
}

/// The same archive as Minecraft's "Make Backup". Returns its path.
pub fn back_up(dir: Option<&Path>, instance: &str, folder: &str) -> Result<PathBuf> {
    let saves = saves(dir, instance)?;
    let world = find(&saves, folder)?;
    let backups = saves.with_file_name("backups");
    fs::create_dir_all(&backups)?;
    let now = jiff::Timestamp::now().as_millisecond();
    let name = format!("{}_{folder}", local_time(now, "%Y-%m-%d_%H-%M-%S"));
    let target = (0..)
        .map(|n| backups.join(if n == 0 { format!("{name}.zip") } else { format!("{name}_{n}.zip") }))
        .find(|p| !p.exists())
        .context("too many backups")?;
    let temporary = target.with_extension("part");
    let result = (|| {
        let mut zip = zip::ZipWriter::new(BufWriter::new(File::create(&temporary)?));
        walk(&world, &mut |from, relative, is_dir| {
            if !is_dir && !is_lock(relative) {
                let path: Vec<_> = std::iter::once(folder.into()).chain(relative.iter().map(|p| p.to_string_lossy())).collect();
                let mut file = File::open(from).with_context(|| format!("reading {}", from.display()))?;
                let options = zip::write::SimpleFileOptions::default().large_file(file.metadata()?.len() >= 0xffff_0000);
                zip.start_file(path.join("/"), options)?;
                std::io::copy(&mut file, &mut zip)?;
            }
            Ok(true)
        })?;
        zip.finish()?.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        fs::rename(&temporary, &target)?;
        anyhow::Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result.map(|()| target)
}

/// Adds the world in a zip file, such as a backup.
pub fn import(dir: Option<&Path>, instance: &str, archive: &Path) -> Result<()> {
    let saves = saves(dir, instance)?;
    let mut zip = zip::ZipArchive::new(BufReader::new(File::open(archive)?)).context("this is not a zip file")?;
    let levels = zip.file_names().map(Path::new).filter(|p| p.file_name().is_some_and(|n| n == "level.dat"));
    let level = levels.min_by_key(|p| p.components().count()).context("there is no world in this file")?;
    let top = level.parent().unwrap_or(Path::new("")).to_owned();
    build(&saves, None, |new| {
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i)?;
            let Some(path) = entry.enclosed_name() else { bail!("the file has an unsafe path: {}", entry.name()) };
            let Ok(relative) = path.strip_prefix(&top) else { continue };
            if entry.is_dir() || entry.is_symlink() || is_lock(relative) {
                continue;
            }
            let target = new.join(relative);
            fs::create_dir_all(target.parent().unwrap_or(new))?;
            std::io::copy(&mut entry, &mut File::create(&target)?).with_context(|| format!("extracting {}", relative.display()))?;
        }
        Ok(())
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io::Write;

    use super::*;

    fn level(name: &str, played: i64) -> Vec<u8> {
        let compound = |items: Vec<(&str, Value)>| Value::Compound(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect::<BTreeMap<_, _>>());
        let data = compound(vec![
            ("LevelName", Value::String(name.into())),
            ("LastPlayed", Value::Long(played)),
            ("GameType", Value::Int(1)),
            ("WorldGenSettings", compound(vec![("seed", Value::Long(-7))])),
        ]);
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(&bora_nbt::write_compound("", &compound(vec![("Data", data)]))).unwrap();
        gz.finish().unwrap()
    }

    fn setup() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("instances/a");
        let saves = root.join("minecraft/saves");
        fs::create_dir_all(saves.join("one/region")).unwrap();
        fs::create_dir_all(saves.join("not a world")).unwrap();
        fs::write(root.join("mmc-pack.json"), r#"{"formatVersion":1,"components":[]}"#).unwrap();
        fs::write(root.join("instance.cfg"), "[General]\nConfigVersion=1.3\nInstanceType=OneSix\nname=A\nJoinWorldOnLaunch=one\n").unwrap();
        fs::write(saves.join("one/level.dat"), level("One", 5)).unwrap();
        fs::write(saves.join("one/session.lock"), "x").unwrap();
        fs::write(saves.join("one/region/r.mca"), "chunks").unwrap();
        (dir, saves)
    }

    fn names(dir: &Path) -> Vec<(String, String)> {
        list(Some(dir), "a").unwrap().into_iter().map(|w| (w.folder, w.name)).collect()
    }

    #[test]
    fn lists_copies_and_renames() {
        let (dir, saves) = setup();
        let data = Some(dir.path());
        let world = list(data, "a").unwrap().remove(0);
        assert_eq!((world.seed, world.game_mode.as_str(), world.last_played), (Some(-7), "Creative", 5));
        assert!(world.size > 6);

        copy(data, "a", "one", "One/Two").unwrap();
        assert_eq!(fs::read(saves.join("One-Two/region/r.mca")).unwrap(), b"chunks");
        assert!(!saves.join("One-Two/session.lock").exists());
        rename(data, "a", "one", "New 😀").unwrap();
        let mut found = names(dir.path());
        found.sort();
        assert_eq!(found, [("New 😀".into(), "New 😀".into()), ("One-Two".into(), "One/Two".into())]);
        assert!(fs::read_to_string(dir.path().join("instances/a/instance.cfg")).unwrap().contains("JoinWorldOnLaunch=New"));
        for folder in ["", ".", "..", "not a world", "../saves/One-Two"] {
            assert!(delete(data, "a", folder, true).is_err(), "{folder}");
        }
        delete(data, "a", "One-Two", true).unwrap();
        assert_eq!(names(dir.path()).len(), 1);
    }

    #[test]
    fn a_backup_can_be_imported() {
        let (dir, saves) = setup();
        let data = Some(dir.path());
        let backup = back_up(data, "a", "one").unwrap();
        assert_ne!(back_up(data, "a", "one").unwrap(), backup);
        import(data, "a", &backup).unwrap();
        assert_eq!(fs::read(saves.join("One/region/r.mca")).unwrap(), b"chunks");
        assert_eq!(fs::read(saves.join("One/level.dat")).unwrap(), level("One", 5));

        // Files outside the world's folder, or without a readable world.
        let zip = |entries: &[(&str, &[u8])]| {
            let path = dir.path().join("x.zip");
            let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
            for (name, data) in entries {
                zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
                zip.write_all(data).unwrap();
            }
            zip.finish().unwrap();
            path
        };
        let before = fs::read_dir(&saves).unwrap().count();
        assert!(import(data, "a", &zip(&[("level.dat", &level("X", 1)), ("../../evil", b"")])).is_err());
        assert!(import(data, "a", &zip(&[("w/level.dat", b"broken")])).is_err());
        assert!(import(data, "a", &zip(&[("readme", b"")])).is_err());
        assert_eq!(fs::read_dir(&saves).unwrap().count(), before);
        assert!(!saves.with_file_name("evil").exists());
    }
}
