//! Instances of the FTB App: port of Prism 12.0.0's `modplatform/import_ftb/*`
//! (`PackHelpers.cpp`, `PackInstallTask.cpp`) and of the model of
//! `ui/pages/modplatform/import_ftb/*` (`ListModel.cpp`'s folders and
//! sorting, `ImportFTBPage.cpp`'s icon name).
//!
//! An FTB App instance is a folder with an `instance.json`; it is copied as
//! it is into the new instance's game folder (links leaving it are refused,
//! as D-034).

use std::path::{Path, PathBuf};

use bora_instance::create::{Staging, VanillaCreate};
use serde_json::Value;

use super::{bad, natural_compare, req_array, req_int, req_str, write_components};
use crate::Error;
use crate::mrpack::Created;

/// Where the pack's picture is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Icon {
    None,
    /// `folder.jpg`, used as it is.
    File(PathBuf),
    /// `.ftbapp/logo`: a type byte, then the image (`loadFTBIcon`).
    Logo { format: &'static str, data: Vec<u8> },
}

/// `FTBImportAPP::Modpack`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPack {
    pub path: PathBuf,
    pub uuid: String,
    pub id: i64,
    pub version_id: i64,
    pub name: String,
    pub version: String,
    pub mc_version: String,
    /// Milliseconds.
    pub total_play_time: i64,
    /// `jvmArgs`, when it is a string.
    pub jvm_args: String,
    /// The loader's name as FTB writes it (`neoforge`, `forge`…), even an
    /// unknown one, and its version.
    pub loader: Option<String>,
    pub loader_version: String,
    pub icon: Icon,
}

/// `ModPlatform::getModLoaderFromString` for the four loaders the import knows.
fn loader_uid(name: &str) -> Option<&'static str> {
    match name {
        "neoforge" => Some("net.neoforged"),
        "forge" => Some("net.minecraftforge"),
        "fabric" => Some("net.fabricmc.fabric-loader"),
        "quilt" => Some("org.quiltmc.quilt-loader"),
        _ => None,
    }
}

fn read_json(path: &Path) -> Result<Value, Error> {
    let data = std::fs::read(path).map_err(|e| bad(format!("{}: {e}", path.display())))?;
    let v: Value = serde_json::from_slice(&data).map_err(|e| bad(format!("{}: {e}", path.display())))?;
    if !v.is_object() {
        return Err(bad(format!("{} is not an object", path.display())));
    }
    Ok(v)
}

/// `loadFTBIcon`
fn logo(path: &Path) -> Icon {
    let Ok(data) = std::fs::read(path) else { return Icon::None };
    let format = match data.first() {
        Some(0) => "png",
        Some(1) => "jpg",
        Some(2) => "gif",
        Some(3) => "webp",
        _ => return Icon::None,
    };
    Icon::Logo { format, data: data[1..].to_vec() }
}

/// `legacyInstanceParsing`: the loader from `.ftbapp/version.json` or
/// `version.json`.
pub fn legacy_loader(path: &Path) -> Result<Option<(String, String)>, Error> {
    let mut file = path.join(".ftbapp").join("version.json");
    if !file.is_file() {
        file = path.join("version.json");
    }
    if !file.is_file() {
        return Err(bad("Couldn't find ftb version json"));
    }
    let root = read_json(&file)?;
    for target in req_array(&root, "targets")? {
        if !target.is_object() {
            return Err(bad("target is not an object"));
        }
        let (name, version) = (req_str(target, "name")?, req_str(target, "version")?);
        if loader_uid(&name).is_some() {
            return Ok(Some((name, version)));
        }
    }
    Ok(None)
}

/// `parseDirectory`
pub fn parse_directory(path: &Path) -> Result<AppPack, Error> {
    let file = path.join("instance.json");
    if !file.is_file() {
        return Err(bad("Couldn't find ftb instance json"));
    }
    let root = read_json(&file)?;
    let mut pack = AppPack {
        path: path.to_owned(),
        uuid: req_str(&root, "uuid")?,
        id: req_int(&root, "id")?,
        version_id: req_int(&root, "versionId")?,
        name: req_str(&root, "name")?,
        version: req_str(&root, "version")?,
        mc_version: req_str(&root, "mcVersion")?,
        jvm_args: root.get("jvmArgs").and_then(Value::as_str).unwrap_or_default().to_owned(),
        total_play_time: req_int(&root, "totalPlayTime")?,
        loader: None,
        loader_version: String::new(),
        icon: Icon::None,
    };
    let mod_loader = req_str(&root, "modLoader")?;
    let parts: Vec<&str> = mod_loader.split('-').collect();
    if !mod_loader.is_empty() && parts.len() >= 2 {
        pack.loader = Some(parts[0].to_lowercase());
        pack.loader_version = parts[1].trim().to_owned();
    }
    if pack.loader.is_none() {
        // Prism only logs a failure here.
        if let Ok(Some((name, version))) = legacy_loader(path) {
            pack.loader = Some(name);
            pack.loader_version = version;
        }
    }
    let folder = path.join("folder.jpg");
    pack.icon = if folder.is_file() { Icon::File(folder) } else { logo(&path.join(".ftbapp").join("logo")) };
    Ok(pack)
}

/// `getFTBRoot`: `~/.ftba`, on macOS in `Library/Application Support`.
pub fn ftb_root(home: &Path) -> PathBuf {
    if cfg!(target_os = "macos") { home.join("Library/Application Support/.ftba") } else { home.join(".ftba") }
}

/// `getDynamicPath`: `instanceLocation` from the FTB App's settings; empty
/// if there are none.
pub fn dynamic_path(home: &Path) -> String {
    let root = ftb_root(home);
    let mut settings = root.join("storage").join("settings.json");
    if !settings.exists() {
        settings = root.join("bin").join("settings.json");
    }
    read_json(&settings).and_then(|v| req_str(&v, "instanceLocation")).unwrap_or_default()
}

/// `ListModel::update`: the instances in the `FTBAppInstancesPath` folder,
/// then in the FTB App's own one; each folder once.
pub fn scan(paths: &[&str]) -> Vec<AppPack> {
    let mut packs: Vec<AppPack> = Vec::new();
    for path in paths.iter().filter(|p| !p.is_empty()) {
        let Ok(entries) = std::fs::read_dir(path) else { continue };
        let mut dirs: Vec<PathBuf> = entries.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.is_dir()).collect();
        dirs.sort();
        for dir in dirs {
            let dir = std::path::absolute(&dir).unwrap_or(dir);
            if packs.iter().any(|p| p.path == dir) {
                continue;
            }
            if let Ok(pack) = parse_directory(&dir) {
                packs.push(pack);
            }
        }
    }
    packs
}

/// `FilterModel::Sorting`; the combo box lists "Sort by Game Version" first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sorting {
    #[default]
    ByGameVersion,
    ByName,
}

impl Sorting {
    pub const ALL: [Sorting; 2] = [Sorting::ByGameVersion, Sorting::ByName];

    pub fn label(self) -> &'static str {
        match self {
            Sorting::ByGameVersion => "Sort by Game Version",
            Sorting::ByName => "Sort by Name",
        }
    }
}

/// The view's descending order: the newest Minecraft first, names A to Z.
pub fn sort(packs: &mut [AppPack], sorting: Sorting) {
    use bora_meta::version::Version;
    match sorting {
        Sorting::ByGameVersion => packs.sort_by(|a, b| Version::new(&b.mc_version).cmp(&Version::new(&a.mc_version))),
        Sorting::ByName => packs.sort_by(|a, b| natural_compare(&a.name, &b.name, true)),
    }
}

/// `ImportFTBPage::suggestCurrent`: the icon's file name,
/// `ftb_<name>_<id>.jpg`. Path separators in the name are replaced (D-040).
pub fn icon_file(pack: &AppPack) -> String {
    let name: String = pack.name.chars().map(|c| if matches!(c, '/' | '\\') || c.is_control() { '-' } else { c }).collect();
    format!("ftb_{name}_{}.jpg", pack.id)
}

/// What a new instance gets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Request {
    pub name: String,
    /// `default` (which becomes `ftb_logo`), or the installed icon's key.
    pub icon: String,
    pub group: Option<String>,
}

/// `PackInstallTask`: the folder becomes the game folder, then the
/// settings and the components.
pub fn import(data: &Path, pack: &AppPack, request: &Request, progress: &mut dyn FnMut(usize)) -> Result<Created, Error> {
    let staging = Staging::new(data)?;
    bora_instance::import::copy_folder(&pack.path, "", &staging.path().join("minecraft"), progress).map_err(|e| bad(format!("Failed to copy the instance: {e}")))?;
    let icon = match request.icon.as_str() {
        "" | "default" => "ftb_logo".to_owned(),
        icon => icon.to_owned(),
    };
    let loader = pack.loader.as_deref().and_then(loader_uid).map(|uid| (uid.to_owned(), pack.loader_version.clone()));
    let create = VanillaCreate {
        minecraft_version: pack.mc_version.clone(),
        loader: loader.clone(),
        name: request.name.clone(),
        icon_key: icon,
        group: request.group.clone(),
        managed: None,
    };
    let id = staging.free_id(&request.name);
    let instance = staging.commit(&id, &create)?;
    // The loader is `important` here, unlike in a new instance.
    let mut list = vec![("net.minecraft".to_owned(), pack.mc_version.clone(), true)];
    list.extend(loader.map(|(uid, version)| (uid, version, true)));
    write_components(&instance, &list)?;
    settings(&instance, pack)?;
    Ok(Created { id, name: request.name.clone(), optional: 0 })
}

/// `copySettings`
fn settings(instance: &Path, pack: &AppPack) -> Result<(), Error> {
    use bora_config::{Flavor, InstanceSettings, SettingsFile};
    let file = SettingsFile::load(&instance.join("instance.cfg"), Flavor::native()).map_err(bora_instance::create::CreateError::from)?;
    let mut inst = InstanceSettings::new(file);
    let mut global = bora_instance::create::default_global(instance)?;
    let set = |inst: &mut InstanceSettings, global: &mut bora_config::GlobalSettings, key: &str, value: bora_config::Var| {
        inst.set(key, value, global).map_err(|e| Error::Create(e.into()))
    };
    // `std::make_unique<MinecraftInstance>(…)`: the uuid (and InstanceType).
    bora_instance::create::construct_minecraft_instance(&mut inst, &mut global)?;
    set(&mut inst, &mut global, "InstanceType", "OneSix".into())?;
    set(&mut inst, &mut global, "totalTimePlayed", (pack.total_play_time / 1000).into())?;
    if !pack.jvm_args.is_empty() {
        set(&mut inst, &mut global, "OverrideJavaArgs", true.into())?;
        set(&mut inst, &mut global, "JvmArgs", pack.jvm_args.as_str().into())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An `instance.json` with the keys `parseDirectory` requires.
    pub(crate) fn instance_json(name: &str, mc: &str, loader: &str) -> String {
        format!(
            r#"{{"uuid":"u-{name}","id":95,"versionId":6000,"name":"{name}","version":"1.2.0","mcVersion":"{mc}","jvmArgs":"-Xss4M","totalPlayTime":3725000,"modLoader":"{loader}","extra":true}}"#
        )
    }

    #[test]
    fn instances_are_parsed() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::write(a.join("instance.json"), instance_json("Pack A", "1.21.1", "neoforge-21.1.77")).unwrap();
        let pack = parse_directory(&a).unwrap();
        assert_eq!((pack.id, pack.version_id, pack.total_play_time), (95, 6000, 3725000));
        assert_eq!((pack.loader.as_deref(), pack.loader_version.as_str(), pack.jvm_args.as_str()), (Some("neoforge"), "21.1.77", "-Xss4M"));
        assert_eq!(pack.icon, Icon::None);
        assert_eq!(icon_file(&pack), "ftb_Pack A_95.jpg");

        // No `modLoader` value: the version file's first known target.
        std::fs::write(a.join("instance.json"), instance_json("Pack A", "1.21.1", "")).unwrap();
        std::fs::create_dir_all(a.join(".ftbapp")).unwrap();
        std::fs::write(a.join(".ftbapp/version.json"), r#"{"targets":[{"name":"minecraft","version":"1.21.1"},{"name":"fabric","version":"0.16.5"}]}"#).unwrap();
        std::fs::write(a.join(".ftbapp/logo"), [&[3u8][..], b"RIFF"].concat()).unwrap();
        let pack = parse_directory(&a).unwrap();
        assert_eq!((pack.loader.as_deref(), pack.loader_version.as_str()), (Some("fabric"), "0.16.5"));
        assert_eq!(pack.icon, Icon::Logo { format: "webp", data: b"RIFF".to_vec() });
        std::fs::write(a.join("folder.jpg"), b"jpg").unwrap();
        assert_eq!(parse_directory(&a).unwrap().icon, Icon::File(a.join("folder.jpg")));
        // An unknown type byte is no icon.
        std::fs::remove_file(a.join("folder.jpg")).unwrap();
        std::fs::write(a.join(".ftbapp/logo"), [9u8, 1]).unwrap();
        assert_eq!(parse_directory(&a).unwrap().icon, Icon::None);

        // Required keys.
        std::fs::write(a.join("instance.json"), r#"{"uuid":"x","id":1}"#).unwrap();
        assert!(parse_directory(&a).is_err());
        assert!(parse_directory(dir.path()).is_err());
    }

    #[test]
    fn folders_are_scanned_once_and_sorted() {
        let dir = tempfile::tempdir().unwrap();
        for (folder, name, mc) in [("x", "Zeta", "1.20.1"), ("y", "alpha", "1.21.1"), ("z", "Beta", "1.7.10")] {
            std::fs::create_dir_all(dir.path().join(folder)).unwrap();
            std::fs::write(dir.path().join(folder).join("instance.json"), instance_json(name, mc, "forge-1")).unwrap();
        }
        std::fs::create_dir_all(dir.path().join("broken")).unwrap();
        let path = dir.path().to_str().unwrap();
        let mut packs = scan(&[path, "", path]);
        assert_eq!(packs.len(), 3);
        sort(&mut packs, Sorting::ByGameVersion);
        assert_eq!(packs.iter().map(|p| p.mc_version.as_str()).collect::<Vec<_>>(), ["1.21.1", "1.20.1", "1.7.10"]);
        sort(&mut packs, Sorting::ByName);
        // Case-sensitive, by the locale: lower case before upper case.
        assert_eq!(packs.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["alpha", "Beta", "Zeta"]);
    }

    #[test]
    fn the_app_folder_comes_from_its_settings() {
        let home = tempfile::tempdir().unwrap();
        assert_eq!(dynamic_path(home.path()), "");
        let root = ftb_root(home.path());
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(root.join("bin/settings.json"), r#"{"instanceLocation":"/old"}"#).unwrap();
        assert_eq!(dynamic_path(home.path()), "/old");
        std::fs::create_dir_all(root.join("storage")).unwrap();
        std::fs::write(root.join("storage/settings.json"), r#"{"instanceLocation":"/new"}"#).unwrap();
        assert_eq!(dynamic_path(home.path()), "/new");
    }
}
