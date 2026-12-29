//! The screenshots of an instance: `ScreenshotsPage.cpp`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context, Result, ensure};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Screenshot {
    pub path: PathBuf,
    pub modified: SystemTime,
}

impl Screenshot {
    /// Without `.png`.
    pub fn name(&self) -> String {
        self.path.file_stem().unwrap_or_default().to_string_lossy().into_owned()
    }
}

/// The newest one first.
pub fn list(dir: Option<&Path>, instance: &str) -> Result<Vec<Screenshot>> {
    let data = crate::open_data(dir)?;
    let folder = crate::game_root(&crate::find_instance(&data.path, &data.global, instance)?).join("screenshots");
    if !folder.exists() {
        return Ok(Vec::new());
    }
    let mut found = Vec::new();
    for entry in fs::read_dir(&folder).with_context(|| format!("reading {}", folder.display()))?.flatten() {
        let path = entry.path();
        if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) {
            continue;
        }
        if let Ok(info) = fs::metadata(&path)
            && info.is_file()
        {
            found.push(Screenshot { path, modified: info.modified()? });
        }
    }
    found.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| b.path.cmp(&a.path)));
    Ok(found)
}

pub fn rename(screenshot: &Screenshot, name: &str) -> Result<()> {
    let name = name.trim();
    ensure!(!name.is_empty(), "the screenshot needs a name");
    ensure!(bora_instance::create::folder_name(name) == name, "a file cannot have this name");
    let new = screenshot.path.with_file_name(format!("{name}.png"));
    if new == screenshot.path {
        return Ok(());
    }
    ensure!(!new.exists(), "there is already a screenshot with this name");
    fs::rename(&screenshot.path, new)?;
    Ok(())
}

/// To the trash, unless `permanent`.
pub fn delete(screenshot: &Screenshot, permanent: bool) -> Result<()> {
    if permanent { Ok(fs::remove_file(&screenshot.path)?) } else { Ok(trash::delete(&screenshot.path)?) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_renames_and_deletes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("instances/a");
        let folder = root.join("minecraft/screenshots");
        fs::create_dir_all(folder.join("folder.png")).unwrap();
        fs::write(root.join("mmc-pack.json"), r#"{"formatVersion":1,"components":[]}"#).unwrap();
        fs::write(root.join("instance.cfg"), "[General]\nConfigVersion=1.3\nInstanceType=OneSix\nname=A\n").unwrap();
        for (name, age) in [("old.png", 20), ("new.PNG", 10), ("notes.txt", 0)] {
            let file = fs::File::create(folder.join(name)).unwrap();
            file.set_modified(SystemTime::now() - std::time::Duration::from_secs(age)).unwrap();
        }
        let names = || list(Some(dir.path()), "a").unwrap().iter().map(Screenshot::name).collect::<Vec<_>>();
        assert_eq!(names(), ["new", "old"]);
        let old = list(Some(dir.path()), "a").unwrap().remove(1);
        fs::write(folder.join("taken.png"), "keep").unwrap();
        for bad in ["", " ", "../x", "a/b", ".x", "taken"] {
            assert!(rename(&old, bad).is_err(), "{bad}");
        }
        assert_eq!(fs::read(folder.join("taken.png")).unwrap(), b"keep");
        rename(&old, "old").unwrap();
        rename(&old, "My house é").unwrap();
        assert_eq!(names(), ["taken", "new", "My house é"]);
        delete(&list(Some(dir.path()), "a").unwrap()[0], true).unwrap();
        assert_eq!(names(), ["new", "My house é"]);
    }
}
