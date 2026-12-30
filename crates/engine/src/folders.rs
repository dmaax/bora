//! The main window's Folders menu (`ui/MainWindow.ui` `foldersMenu`,
//! `MainWindow::on_actionView*Folder_triggered`) and the instance's
//! "Folder" action (`on_actionViewSelectedInstFolder_triggered`): which folder
//! each opens, and whether it is created first
//! (`DesktopServices::openPath(path, ensureFolderPathExists)`). Paths are
//! relative to the data folder, which is Prism's working directory.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// The entries of the Folders menu, in its order (separators after `Logs`
/// and `Java`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Folder {
    LauncherData,
    Logs,
    Instances,
    Template,
    Icons,
    CentralMods,
    Skins,
    Java,
    WidgetThemes,
    IconThemes,
    CatPacks,
}

impl Folder {
    pub const ALL: [Folder; 11] = [
        Folder::LauncherData,
        Folder::Logs,
        Folder::Instances,
        Folder::Template,
        Folder::Icons,
        Folder::CentralMods,
        Folder::Skins,
        Folder::Java,
        Folder::WidgetThemes,
        Folder::IconThemes,
        Folder::CatPacks,
    ];

    /// The action's text (`MainWindow.ui`, without the `&` mnemonics).
    pub fn label(self) -> &'static str {
        match self {
            Folder::LauncherData => "Launcher Data",
            Folder::Logs => "Launcher Logs",
            Folder::Instances => "Instances",
            Folder::Template => "Instance Template",
            Folder::Icons => "Instance Icons",
            Folder::CentralMods => "Mods (Quick Access)",
            Folder::Skins => "Skins",
            Folder::Java => "Auto Downloaded Java",
            Folder::WidgetThemes => "Widget Themes",
            Folder::IconThemes => "Icon Themes",
            Folder::CatPacks => "Cat Packs",
        }
    }

    /// Whether a separator follows it in the menu.
    pub fn separator_after(self) -> bool {
        matches!(self, Folder::Logs | Folder::Java)
    }

    /// The path, relative to the data folder unless absolute, and whether
    /// Prism creates it before opening it.
    fn spec(self, setting: &dyn Fn(&str) -> Result<String>) -> Result<(String, bool)> {
        Ok(match self {
            Folder::LauncherData => (".".into(), false),
            Folder::Instances => (setting("InstanceDir")?, false),
            Folder::Logs => ("logs".into(), true),
            Folder::Template => (setting("TemplateDir")?, true),
            Folder::Icons => (setting("IconsDir")?, true),
            Folder::CentralMods => (setting("CentralModsDir")?, true),
            Folder::Skins => (setting("SkinsDir")?, true),
            Folder::Java => (setting("JavaDir")?, true),
            // ThemeManager: m_applicationThemeFolder, m_iconThemeFolder, m_catPacksFolder
            Folder::WidgetThemes => ("themes".into(), true),
            Folder::IconThemes => ("iconthemes".into(), true),
            Folder::CatPacks => ("catpacks".into(), true),
        })
    }
}

/// The folder to open, created first where Prism creates it.
pub fn prepare(dir: Option<&Path>, folder: Folder) -> Result<PathBuf> {
    let data = crate::open_data(dir)?;
    let (relative, create) = folder.spec(&|id| Ok(data.global.get(id)?.to_qstring()))?;
    let path = if relative == "." { data.path.clone() } else { data.path.join(relative) };
    if create {
        std::fs::create_dir_all(&path).with_context(|| format!("creating {}", path.display()))?;
    }
    Ok(path)
}

/// The instance's own folder (`instanceRoot`), not created.
pub fn instance(dir: Option<&Path>, id: &str) -> Result<PathBuf> {
    let data = crate::open_data(dir)?;
    crate::find_instance(&data.path, &data.global, id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_like_prism() {
        let dir = tempfile::tempdir().unwrap();
        let data = Some(dir.path());
        // (folder, path in the data folder, created by Prism)
        let expected = [
            (Folder::LauncherData, "", false),
            (Folder::Logs, "logs", true),
            (Folder::Instances, "instances", false),
            (Folder::Template, "instance-template", true),
            (Folder::Icons, "icons", true),
            (Folder::CentralMods, "mods", true),
            (Folder::Skins, "skins", true),
            (Folder::Java, "java", true),
            (Folder::WidgetThemes, "themes", true),
            (Folder::IconThemes, "iconthemes", true),
            (Folder::CatPacks, "catpacks", true),
        ];
        assert_eq!(Folder::ALL.to_vec(), expected.iter().map(|e| e.0).collect::<Vec<_>>());
        let root = bora_paths::canonical(dir.path()).unwrap();
        for (folder, path, created) in expected {
            let got = prepare(data, folder).unwrap();
            let want = if path.is_empty() { root.clone() } else { root.join(path) };
            assert_eq!(got, want, "{folder:?}");
            assert_eq!(got.is_dir(), created || path.is_empty(), "{folder:?}");
        }
        // the settings are followed
        std::fs::write(dir.path().join("prismlauncher.cfg"), "[General]\nSkinsDir=my skins\n").unwrap();
        assert_eq!(prepare(data, Folder::Skins).unwrap(), root.join("my skins"));
        assert!(root.join("my skins").is_dir());
    }
}
