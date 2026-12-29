//! The main window's instance list: what `InstanceList` / `BaseInstance`
//! give `ui/instanceview/InstanceProxyModel.cpp` (name, icon, sort keys), the
//! notes of `ui/pages/instance/NotesPage.cpp`, and the main window's settings
//! `InstSortMode`, `SelectedInstance` and `EditInstanceOnDoubleClick`
//! (`Application.cpp`, `ui/MainWindow.cpp`).

use std::path::Path;

use anyhow::Result;
use bora_config::{Flavor, InstanceSettings, SettingsFile};
use bora_instance::sort::{SortKey, SortMode, compare};

/// One instance of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub id: String,
    pub name: String,
    pub icon_key: String,
    pub sort: SortKey,
}

/// The main window's settings for the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub sort: SortMode,
    /// `SelectedInstance`; empty = none.
    pub selected: String,
    pub edit_on_double_click: bool,
}

pub fn view(dir: Option<&Path>) -> Result<View> {
    let data = crate::open_data(dir)?;
    let get = |id: &str| data.global.get(id);
    Ok(View {
        sort: SortMode::from_setting(&get("InstSortMode")?.to_qstring()),
        selected: get("SelectedInstance")?.to_qstring(),
        edit_on_double_click: get("EditInstanceOnDoubleClick")?.to_bool(),
    })
}

/// `MainWindow::instanceChanged`: the chosen instance is remembered, none is "".
pub fn set_selected(dir: Option<&Path>, id: &str) -> Result<()> {
    crate::open_data(dir)?.global.set("SelectedInstance", id)?;
    Ok(())
}

/// Every instance, in the order of `InstSortMode` (groups are ordered by the caller).
pub fn list(dir: Option<&Path>) -> Result<Vec<Listed>> {
    let data = crate::open_data(dir)?;
    let mode = SortMode::from_setting(&data.global.get("InstSortMode")?.to_qstring());
    let get = |id: &str| data.global.get(id).map(|v| v.to_qstring());
    let roots = bora_instance::discovery::roots(&data.path, &get("InstanceDir")?, &get("AdditionalInstanceDirs")?);
    let mut found = bora_instance::discovery::discover(&roots);
    found.sort_by(|a, b| a.id.cmp(&b.id));
    let mut out = Vec::new();
    for d in found {
        let Ok(file) = SettingsFile::load(&d.path.join("instance.cfg"), Flavor::native()) else { continue };
        let inst = InstanceSettings::new(file);
        let text = |id: &str| inst.get(id, &data.global).map(|v| v.to_qstring()).unwrap_or_default();
        // BaseInstance::lastLaunch / totalTimePlayed: qint64 (`toLongLong`), not `toInt`.
        let int = |id: &str| inst.get(id, &data.global).map(|v| crate::lifecycle::to_long(&v)).unwrap_or(0);
        let name = text("name");
        out.push(Listed {
            id: d.id.clone(),
            name: if name.is_empty() { d.id } else { name.clone() },
            icon_key: text("iconKey"),
            sort: SortKey { name, last_launch: int("lastLaunchTime"), played: int("totalTimePlayed").max(0) },
        });
    }
    out.sort_by(|a, b| compare(mode, &a.sort, &b.sort));
    Ok(out)
}

fn settings(dir: Option<&Path>, id: &str) -> Result<(crate::Data, InstanceSettings)> {
    let data = crate::open_data(dir)?;
    let root = crate::find_instance(&data.path, &data.global, id)?;
    let inst = InstanceSettings::new(SettingsFile::load(&root.join("instance.cfg"), Flavor::native())?);
    Ok((data, inst))
}

/// `BaseInstance::notes`
pub fn notes(dir: Option<&Path>, id: &str) -> Result<String> {
    let (data, inst) = settings(dir, id)?;
    Ok(inst.get("notes", &data.global)?.to_qstring())
}

/// `NotesPage::apply` → `BaseInstance::setNotes`. Written only when it changed.
pub fn set_notes(dir: Option<&Path>, id: &str, notes: &str) -> Result<()> {
    let (mut data, mut inst) = settings(dir, id)?;
    inst.set("notes", notes, &mut data.global)?;
    Ok(())
}

/// `BaseInstance::setIconKey`
pub fn set_icon(dir: Option<&Path>, id: &str, key: &str) -> Result<()> {
    let (mut data, mut inst) = settings(dir, id)?;
    inst.set("iconKey", key, &mut data.global)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn instance(data: &Path, id: &str, cfg: &str) {
        let root = data.join("instances").join(id);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("instance.cfg"), format!("[General]\nConfigVersion=1.3\nInstanceType=OneSix\n{cfg}")).unwrap();
    }

    #[test]
    fn list_sorts_by_the_setting() {
        let dir = tempfile::tempdir().unwrap();
        let data = Some(dir.path());
        instance(dir.path(), "x", "name=Pack 10\nlastLaunchTime=5\ntotalTimePlayed=1\n");
        instance(dir.path(), "y", "name=pack 9\nlastLaunchTime=1767000000000\niconKey=flame\n");
        instance(dir.path(), "z", "name=Alpha\ntotalTimePlayed=99\n");
        let ids = || list(data).unwrap().into_iter().map(|l| l.id).collect::<Vec<_>>();
        assert_eq!(ids(), ["z", "y", "x"]);
        std::fs::write(dir.path().join("prismlauncher.cfg"), "[General]\nInstSortMode=LastLaunch\n").unwrap();
        assert_eq!(ids(), ["y", "x", "z"]);
        std::fs::write(dir.path().join("prismlauncher.cfg"), "[General]\nInstSortMode=Playtime\n").unwrap();
        assert_eq!(ids(), ["z", "x", "y"]);
        let y = list(data).unwrap().into_iter().find(|l| l.id == "y").unwrap();
        assert_eq!((y.name.as_str(), y.icon_key.as_str()), ("pack 9", "flame"));
        assert_eq!(list(data).unwrap()[0].icon_key, "default");
    }

    #[test]
    fn notes_and_selection_are_stored_like_prism() {
        let dir = tempfile::tempdir().unwrap();
        let data = Some(dir.path());
        instance(dir.path(), "a", "name=A\n");
        assert_eq!(notes(data, "a").unwrap(), "");
        set_notes(data, "a", "line one\nline two\ttabbed\n\\backslash").unwrap();
        let cfg = std::fs::read_to_string(dir.path().join("instances/a/instance.cfg")).unwrap();
        // The line Prism 12 wrote for the same notes (oracle scenario tricky-settings).
        let prism = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/prism-12/tricky-settings/after/instances/inst/instance.cfg")).unwrap();
        let line = |s: &str| s.lines().find(|l| l.starts_with("notes=")).map(str::to_owned);
        assert_eq!(line(&cfg), line(&prism));
        assert!(line(&prism).unwrap().len() > "notes=".len());
        assert_eq!(notes(data, "a").unwrap(), "line one\nline two\ttabbed\n\\backslash");

        assert_eq!(view(data).unwrap(), View { sort: SortMode::Name, selected: String::new(), edit_on_double_click: false });
        set_selected(data, "a").unwrap();
        assert_eq!(view(data).unwrap().selected, "a");
        let cfg = std::fs::read_to_string(dir.path().join("prismlauncher.cfg")).unwrap();
        assert!(cfg.contains("SelectedInstance=a\n"), "{cfg}");
        set_icon(data, "a", "creeper").unwrap();
        assert_eq!(list(data).unwrap()[0].icon_key, "creeper");
    }
}
