//! Instance icons: port of `icons/IconList.cpp`, `icons/MMCIcon.cpp`,
//! `icons/IconUtils.cpp` and the category filter of
//! `ui/dialogs/IconPickerDialog.cpp` (Prism 12.0.0).
//!
//! An instance names its icon with `iconKey` in `instance.cfg`. A key is
//! either one of the built-in icons (vendored in `icons/`, see `icons/NOTICE`)
//! or a file in the `IconsDir` folder (or one level of subfolders), keyed by
//! its `completeBaseName`. A file overrides a built-in icon with the same key
//! (`MMCIcon::replace`: `FileBased` > `Builtin`). `default` means `grass`, and
//! an unknown key is shown as `grass` (`IconList::getIcon`).

use std::path::{Path, PathBuf};

use crate::sort::locale_cmp;

macro_rules! icon {
    ($key:literal, $file:literal) => {
        Builtin { key: $key, file: $file, bytes: include_bytes!(concat!("../icons/", $file)) }
    };
}

/// A built-in icon: the largest file Prism has for the key.
#[derive(Debug, Clone, Copy)]
pub struct Builtin {
    pub key: &'static str,
    pub file: &'static str,
    pub bytes: &'static [u8],
}

/// Prism's `:/icons/multimc/*/instances/` files that are in `multimc.qrc`
/// (`Application.cpp`, "Instance icons"). `infinity_legacy.png` is in the
/// source tree but not in the resources, so it is not an icon in Prism.
pub const BUILTIN: &[Builtin] = &[
    icon!("bee_legacy", "bee_legacy.svg"),
    icon!("bee", "bee.svg"),
    icon!("brick_legacy", "brick_legacy.png"),
    icon!("brick", "brick.svg"),
    icon!("chicken_legacy", "chicken_legacy.png"),
    icon!("chicken", "chicken.svg"),
    icon!("creeper_legacy", "creeper_legacy.png"),
    icon!("creeper", "creeper.svg"),
    icon!("diamond_legacy", "diamond_legacy.png"),
    icon!("diamond", "diamond.svg"),
    icon!("dirt_legacy", "dirt_legacy.png"),
    icon!("dirt", "dirt.svg"),
    icon!("enderman_legacy", "enderman_legacy.png"),
    icon!("enderman", "enderman.svg"),
    icon!("enderpearl_legacy", "enderpearl_legacy.png"),
    icon!("enderpearl", "enderpearl.svg"),
    icon!("fabricmc", "fabricmc.svg"),
    icon!("flame_legacy", "flame_legacy.png"),
    icon!("flame", "flame.svg"),
    icon!("forge", "forge.png"),
    icon!("fox_legacy", "fox_legacy.svg"),
    icon!("fox", "fox.svg"),
    icon!("ftb_glow", "ftb_glow.png"),
    icon!("ftb_logo_legacy", "ftb_logo_legacy.png"),
    icon!("ftb_logo", "ftb_logo.svg"),
    icon!("gear_legacy", "gear_legacy.png"),
    icon!("gear", "gear.svg"),
    icon!("gold_legacy", "gold_legacy.png"),
    icon!("gold", "gold.svg"),
    icon!("grass_legacy", "grass_legacy.png"),
    icon!("grass", "grass.svg"),
    icon!("herobrine_legacy", "herobrine_legacy.png"),
    icon!("herobrine", "herobrine.svg"),
    icon!("iron_legacy", "iron_legacy.png"),
    icon!("iron", "iron.svg"),
    icon!("liteloader", "liteloader.png"),
    icon!("magitech_legacy", "magitech_legacy.png"),
    icon!("magitech", "magitech.svg"),
    icon!("meat_legacy", "meat_legacy.png"),
    icon!("meat", "meat.svg"),
    icon!("modrinth", "modrinth.svg"),
    icon!("neoforged", "neoforged.svg"),
    icon!("netherstar_legacy", "netherstar_legacy.png"),
    icon!("netherstar", "netherstar.svg"),
    icon!("planks_legacy", "planks_legacy.png"),
    icon!("planks", "planks.svg"),
    icon!("prismlauncher", "prismlauncher.svg"),
    icon!("quiltmc", "quiltmc.svg"),
    icon!("skeleton_legacy", "skeleton_legacy.png"),
    icon!("skeleton", "skeleton.svg"),
    icon!("squarecreeper_legacy", "squarecreeper_legacy.png"),
    icon!("squarecreeper", "squarecreeper.svg"),
    icon!("steve_legacy", "steve_legacy.png"),
    icon!("steve", "steve.svg"),
    icon!("stone_legacy", "stone_legacy.png"),
    icon!("stone", "stone.svg"),
    icon!("tnt_legacy", "tnt_legacy.png"),
    icon!("tnt", "tnt.svg"),
];

/// `IconUtils.cpp` `g_validIconExtensions`.
pub const SUFFIXES: [&str; 7] = ["svg", "png", "ico", "gif", "jpg", "jpeg", "webp"];

/// `IconUtils::isIconSuffix` (case-sensitive, like `QStringList::contains`).
pub fn is_icon_suffix(suffix: &str) -> bool {
    SUFFIXES.contains(&suffix)
}

/// `QFileInfo::completeBaseName`: the name without its last suffix.
pub fn complete_base_name(file_name: &str) -> &str {
    file_name.rsplit_once('.').map_or(file_name, |(base, _)| base)
}

/// `QFileInfo::suffix`: the part after the last dot.
pub fn suffix(file_name: &str) -> &str {
    file_name.rsplit_once('.').map_or("", |(_, suffix)| suffix)
}

/// Where an icon's image comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Builtin(&'static str),
    File(PathBuf),
}

impl Source {
    /// The image's bytes and its file name (whose suffix tells the format).
    pub fn read(&self) -> std::io::Result<(std::borrow::Cow<'static, [u8]>, String)> {
        match self {
            Source::Builtin(file) => {
                let b = BUILTIN.iter().find(|b| b.file == *file).ok_or_else(|| std::io::Error::other("unknown built-in icon"))?;
                Ok((b.bytes.into(), b.file.to_owned()))
            }
            Source::File(path) => Ok((std::fs::read(path)?.into(), path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())),
        }
    }
}

/// One entry of the list (`MMCIcon`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Icon {
    pub key: String,
    /// `MMCIcon::name`: the key, or for a file in a subfolder `sub » key`.
    pub name: String,
    pub builtin: Option<&'static str>,
    /// The file in the icons folder, if there is one (`FileBased`).
    pub file: Option<PathBuf>,
}

impl Icon {
    /// `MMCIcon::isBuiltIn`: shown from the built-in image (no file overrides it).
    pub fn is_builtin(&self) -> bool {
        self.file.is_none()
    }

    /// The image shown (`MMCIcon::icon`: the highest type present).
    pub fn source(&self) -> Source {
        match (&self.file, self.builtin) {
            (Some(path), _) => Source::File(path.clone()),
            (None, Some(file)) => Source::Builtin(file),
            (None, None) => Source::Builtin("grass.svg"),
        }
    }
}

/// The categories of the icon picker (`IconPickerDialog::IconPickerCategory`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Any,
    Modern,
    Legacy,
    Modpacks,
    Custom,
}

impl Category {
    /// In the order of the picker's combo box.
    pub const ALL: [Category; 5] = [Category::Any, Category::Modern, Category::Legacy, Category::Modpacks, Category::Custom];

    pub fn label(self) -> &'static str {
        match self {
            Category::Any => "All",
            Category::Modern => "Modern",
            Category::Legacy => "Legacy",
            Category::Modpacks => "Modpacks",
            Category::Custom => "Custom",
        }
    }

    /// `IconProxyModel::filterAcceptsRow`.
    pub fn accepts(self, icon: &Icon) -> bool {
        let builtin = icon.is_builtin();
        let lower = icon.name.to_lowercase();
        let legacy = builtin && lower.ends_with("_legacy");
        let modpack = !builtin && ["curseforge_", "modrinth_", "ftb_", "technic_", "atl_"].iter().any(|p| lower.starts_with(p));
        match self {
            Category::Any => true,
            Category::Legacy => builtin && legacy,
            Category::Modpacks => modpack,
            Category::Modern => builtin && !legacy,
            Category::Custom => !builtin && !modpack,
        }
    }
}

/// `IconList`: the built-in icons and the files of the icons folder.
#[derive(Debug, Clone)]
pub struct IconList {
    dir: PathBuf,
    icons: Vec<Icon>,
}

/// `IconList::getIconFilePaths`: the files of the folder and of its direct
/// subfolders, by name (`QDir::Name`).
fn icon_files(dir: &Path) -> Vec<PathBuf> {
    let sorted = |dir: &Path| {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
        entries.sort();
        entries
    };
    let mut out = Vec::new();
    for top in sorted(dir) {
        if top.is_dir() {
            out.extend(sorted(&top).into_iter().filter(|p| p.is_file()));
        } else if top.is_file() {
            out.push(top);
        }
    }
    out
}

impl IconList {
    /// `IconList::IconList` + `directoryChanged`: the folder is created if it
    /// is missing (`FS::ensureFolderPathExists`).
    pub fn load(dir: &Path) -> IconList {
        let mut icons: Vec<Icon> =
            BUILTIN.iter().map(|b| Icon { key: b.key.to_owned(), name: b.key.to_owned(), builtin: Some(b.file), file: None }).collect();
        let _ = std::fs::create_dir_all(dir);
        for path in icon_files(dir) {
            let file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let key = complete_base_name(&file_name).to_owned();
            // `formatName`
            let name = match path.parent().filter(|p| *p != dir).and_then(|p| p.file_name()) {
                Some(sub) => format!("{} » {key}", sub.to_string_lossy()),
                None => key.clone(),
            };
            // `addIcon`: any file makes an icon (QIcon::addFile is never null).
            match icons.iter_mut().find(|i| i.key == key) {
                // `MMCIcon::replace` keeps the first name
                Some(old) => old.file = Some(path),
                None => icons.push(Icon { key, name, builtin: None, file: Some(path) }),
            }
        }
        IconList { dir: dir.to_owned(), icons }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn icons(&self) -> &[Icon] {
        &self.icons
    }

    /// `IconList::getIconIndex`: `default` is `grass`.
    pub fn find(&self, key: &str) -> Option<&Icon> {
        let key = if key == "default" { "grass" } else { key };
        self.icons.iter().find(|i| i.key == key)
    }

    /// `IconList::getIcon`: an unknown key falls back to `grass`.
    pub fn get(&self, key: &str) -> &Icon {
        self.find(key).or_else(|| self.find("grass")).expect("grass is built in")
    }

    /// `IconList::iconFileExists`: whether "Remove Icon" can do something.
    pub fn file_exists(&self, key: &str) -> bool {
        self.find(key).is_some_and(|i| i.file.is_some())
    }

    /// The picker's list: the category, then `setFilterFixedString` on the
    /// shown name (case-insensitive), sorted by key (`IconProxyModel::lessThan`).
    pub fn picker(&self, category: Category, query: &str) -> Vec<&Icon> {
        let query = query.to_lowercase();
        let mut out: Vec<&Icon> =
            self.icons.iter().filter(|i| category.accepts(i) && i.name.to_lowercase().contains(&query)).collect();
        out.sort_by(|a, b| locale_cmp(&a.key, &b.key).then_with(|| a.key.cmp(&b.key)));
        out
    }

    /// `IconList::installIcon`: copies a readable icon file into the folder,
    /// keeping its name. Returns the new icon's key, or `None` if the file is
    /// not an icon. `QFile::copy` does not overwrite an existing file.
    pub fn install(&self, file: &Path) -> std::io::Result<Option<String>> {
        if !file.is_file() {
            return Ok(None);
        }
        let Some(file_name) = file.file_name().map(|n| n.to_string_lossy().into_owned()) else { return Ok(None) };
        if !is_icon_suffix(suffix(&file_name)) {
            return Ok(None);
        }
        std::fs::create_dir_all(&self.dir)?;
        let target = self.dir.join(&file_name);
        if !target.exists() {
            std::fs::copy(file, &target)?;
        }
        Ok(Some(complete_base_name(&file_name).to_owned()))
    }

    /// The file "Remove Icon" deletes (`trashIcon`, else `deleteIcon`).
    pub fn removable(&self, key: &str) -> Option<&Path> {
        self.find(key).and_then(|i| i.file.as_deref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_keys_match_prism_resources() {
        // multimc.qrc lists 58 distinct keys under */instances/.
        assert_eq!(BUILTIN.len(), 58);
        for b in BUILTIN {
            assert_eq!(complete_base_name(b.file), b.key);
            assert!(!b.bytes.is_empty());
        }
        assert!(BUILTIN.iter().all(|b| b.key != "infinity_legacy"));
    }

    #[test]
    fn default_and_unknown_keys_are_grass() {
        let dir = tempfile::tempdir().unwrap();
        let list = IconList::load(dir.path());
        assert_eq!(list.get("default").key, "grass");
        assert_eq!(list.get("nope").key, "grass");
        assert_eq!(list.get("flame").source(), Source::Builtin("flame.svg"));
        assert_eq!(list.get("enderman_legacy").source(), Source::Builtin("enderman_legacy.png"));
    }

    #[test]
    fn files_override_builtins_and_subfolders_are_named() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("flame.png"), b"x").unwrap();
        std::fs::write(dir.path().join("modrinth_pack.webp"), b"x").unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub/mine.tar.png"), b"x").unwrap();
        // deeper folders are not read
        std::fs::create_dir_all(dir.path().join("sub/deep")).unwrap();
        std::fs::write(dir.path().join("sub/deep/no.png"), b"x").unwrap();
        let list = IconList::load(dir.path());
        let flame = list.get("flame");
        assert_eq!(flame.source(), Source::File(dir.path().join("flame.png")));
        assert!(!flame.is_builtin() && list.file_exists("flame"));
        let mine = list.find("mine.tar").unwrap();
        assert_eq!(mine.name, "sub » mine.tar");
        assert!(list.find("no").is_none());

        let keys = |c, q| list.picker(c, q).iter().map(|i| i.key.clone()).collect::<Vec<_>>();
        assert_eq!(keys(Category::Modpacks, ""), ["modrinth_pack"]);
        assert_eq!(keys(Category::Custom, ""), ["flame", "mine.tar"]);
        assert!(keys(Category::Legacy, "").iter().all(|k| k.ends_with("_legacy")));
        assert!(!keys(Category::Modern, "").contains(&"flame".to_owned())); // a file now
        assert_eq!(keys(Category::Any, "CREEP"), ["creeper", "creeper_legacy", "squarecreeper", "squarecreeper_legacy"]);
    }

    #[test]
    fn install_copies_icons_only() {
        let dir = tempfile::tempdir().unwrap();
        let icons = dir.path().join("icons");
        let list = IconList::load(&icons);
        let png = dir.path().join("My Icon.png");
        std::fs::write(&png, b"png").unwrap();
        let txt = dir.path().join("notes.txt");
        std::fs::write(&txt, b"no").unwrap();
        assert_eq!(list.install(&png).unwrap().as_deref(), Some("My Icon"));
        assert_eq!(list.install(&txt).unwrap(), None);
        assert_eq!(std::fs::read(icons.join("My Icon.png")).unwrap(), b"png");
        let list = IconList::load(&icons);
        assert_eq!(list.removable("My Icon"), Some(icons.join("My Icon.png").as_path()));
        assert_eq!(list.removable("grass"), None);
    }
}
