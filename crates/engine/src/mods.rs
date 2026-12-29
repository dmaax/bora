//! The mods of an instance: `ModFolderPage.cpp` (mods, core mods and nil mods)
//! and `ExternalResourcesPage.cpp` (add, remove, enable, open the folder).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use bora_modplatform::packwiz;
use bora_resources::modfolder::{EnableAction, Resource, ResourceFolder, ResourceKind};

/// The folders mods are in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Folder {
    Mods,
    /// Forge's, before Minecraft 1.6.
    CoreMods,
    /// Mods the game does not load, which other mods ask for.
    NilMods,
}

impl Folder {
    pub fn label(self) -> &'static str {
        match self {
            Folder::Mods => "Mods",
            Folder::CoreMods => "Core mods",
            Folder::NilMods => "Nil mods",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Folder::Mods => "mods",
            Folder::CoreMods => "coremods",
            Folder::NilMods => "nilmods",
        }
    }
}

/// `VersionFilterData::legacyCutoffDate`
const LEGACY_CUTOFF: &str = "2013-06-25T15:08:56+02:00";

/// `CoreModFolderPage::shouldDisplay`: Forge, on a Minecraft released before 1.6.
fn has_core_mods(root: &Path, meta: &Path) -> bool {
    let Ok(pack) = std::fs::read(root.join("mmc-pack.json")) else { return false };
    let Ok(pack) = bora_instance::pack::PackProfileFile::parse(&pack) else { return false };
    let Some(minecraft) = pack.components.iter().find(|c| c.uid == "net.minecraft") else { return false };
    if !pack.components.iter().any(|c| c.uid == "net.minecraftforge") {
        return false;
    }
    let patch = root.join("patches/net.minecraft.json");
    let file = if patch.exists() { patch } else { meta.join("net.minecraft").join(format!("{}.json", minecraft.version)) };
    let Some(released) = std::fs::read(&file)
        .ok()
        .and_then(|data| bora_meta::VersionFile::parse(&data, &file.display().to_string(), false).ok())
        .and_then(|v| bora_meta::index::parse_iso_seconds(&v.release_time))
    else {
        return false;
    };
    bora_meta::index::parse_iso_seconds(LEGACY_CUTOFF).is_some_and(|cutoff| released < cutoff)
}

/// The folders the instance shows, as Prism shows their pages.
pub fn folders(dir: Option<&Path>, instance: &str) -> Result<Vec<Folder>> {
    let data = crate::open_data(dir)?;
    let root = crate::find_instance(&data.path, &data.global, instance)?;
    let mut folders = vec![Folder::Mods];
    if has_core_mods(&root, &data.path.join("meta")) {
        folders.push(Folder::CoreMods);
    }
    // `NilModFolderPage::shouldDisplay`
    if crate::game_root(&root).join(Folder::NilMods.name()).is_dir() {
        folders.push(Folder::NilMods);
    }
    Ok(folders)
}

/// Where the mods of a folder are. It may not exist yet.
pub fn path(dir: Option<&Path>, instance: &str, folder: Folder) -> Result<PathBuf> {
    let data = crate::open_data(dir)?;
    let root = crate::find_instance(&data.path, &data.global, instance)?;
    Ok(crate::game_root(&root).join(folder.name()))
}

fn open(dir: Option<&Path>, instance: &str, folder: Folder) -> Result<ResourceFolder> {
    Ok(ResourceFolder::new(&path(dir, instance, folder)?))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mod {
    pub file_name: String,
    pub name: String,
    pub version: String,
    /// `modrinth` or `curseforge` when it was downloaded from there.
    pub provider: String,
    pub enabled: bool,
    /// Folders cannot be disabled.
    pub is_folder: bool,
}

pub fn list(dir: Option<&Path>, instance: &str, folder: Folder) -> Result<Vec<Mod>> {
    let folder = open(dir, instance, folder)?;
    let metadata = packwiz::read_all(&folder.dir().join(".index"));
    let row = |r: &Resource| {
        let known = metadata.iter().find(|m| m.file_name == r.effective_name());
        let details = r.details.as_ref();
        // `Mod::name`, then `Resource::name`
        let name = details.map(|d| d.name.clone()).filter(|n| !n.is_empty());
        let name = name.or_else(|| known.map(|m| m.name.clone()).filter(|n| !n.is_empty()));
        Mod {
            file_name: r.file_name.clone(),
            name: name.unwrap_or_else(|| r.effective_name().to_owned()),
            version: details.map(|d| d.version.clone()).filter(|v| !v.is_empty()).or_else(|| known.map(|m| m.version_number.clone())).unwrap_or_default(),
            provider: known.map(|m| m.provider.to_owned()).unwrap_or_default(),
            enabled: r.enabled,
            is_folder: r.kind == ResourceKind::Folder,
        }
    };
    Ok(folder.resources().iter().filter(|r| r.kind != ResourceKind::Unknown).map(row).collect())
}

pub fn toggle(dir: Option<&Path>, instance: &str, folder: Folder, file_name: &str) -> Result<()> {
    let mut folder = open(dir, instance, folder)?;
    let index = folder.resources().iter().position(|r| r.file_name == file_name).context("the mod is gone")?;
    ensure!(folder.enable(index, EnableAction::Toggle), "the mod could not be renamed");
    Ok(())
}

/// `ExternalResourcesPage::addItem`: copies the files in, replacing mods of the same name.
/// Returns the files that could not be added, with the reason.
pub fn add(dir: Option<&Path>, instance: &str, folder: Folder, files: &[PathBuf]) -> Result<Vec<(PathBuf, String)>> {
    let mut folder = open(dir, instance, folder)?;
    std::fs::create_dir_all(folder.dir()).with_context(|| format!("creating {}", folder.dir().display()))?;
    Ok(files.iter().filter_map(|file| folder.install(file).err().map(|e| (file.clone(), e.to_string()))).collect())
}

/// To the trash, unless `permanent`; their metadata goes too.
pub fn delete(dir: Option<&Path>, instance: &str, folder: Folder, file_names: &[String], permanent: bool) -> Result<()> {
    let folder = open(dir, instance, folder)?;
    for name in file_names {
        crate::packs::remove(&folder, name, permanent)?.with_context(|| format!("{name} is gone"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn instance(dir: &Path, components: &str) -> PathBuf {
        let root = dir.join("instances/a");
        fs::create_dir_all(root.join("minecraft")).unwrap();
        fs::write(root.join("mmc-pack.json"), format!(r#"{{"formatVersion":1,"components":[{components}]}}"#)).unwrap();
        fs::write(root.join("instance.cfg"), "[General]\nConfigVersion=1.3\nInstanceType=OneSix\nname=A\n").unwrap();
        root
    }

    #[test]
    fn folders_follow_prism() {
        let dir = tempfile::tempdir().unwrap();
        let data = Some(dir.path());
        let forge = r#"{"uid":"net.minecraft","version":"1.5.2"},{"uid":"net.minecraftforge","version":"7.8.1.738"}"#;
        let root = instance(dir.path(), forge);
        let names = || folders(data, "a").unwrap().into_iter().map(Folder::label).collect::<Vec<_>>();
        // Without the version file, the release date is unknown: `m_loaded` is false.
        assert_eq!(names(), ["Mods"]);
        let meta = dir.path().join("meta/net.minecraft");
        fs::create_dir_all(&meta).unwrap();
        let version = |time: &str| format!(r#"{{"formatVersion":1,"uid":"net.minecraft","version":"1.5.2","releaseTime":"{time}"}}"#);
        fs::write(meta.join("1.5.2.json"), version("2013-04-25T15:45:00+00:00")).unwrap();
        assert_eq!(names(), ["Mods", "Core mods"]);
        // A customised Minecraft is what counts.
        fs::create_dir_all(root.join("patches")).unwrap();
        fs::write(root.join("patches/net.minecraft.json"), version("2013-06-25T13:08:57+00:00")).unwrap();
        assert_eq!(names(), ["Mods"]);
        fs::create_dir_all(root.join("minecraft/nilmods")).unwrap();
        assert_eq!(names(), ["Mods", "Nil mods"]);

        let root = instance(dir.path(), r#"{"uid":"net.minecraft","version":"1.5.2"}"#);
        fs::remove_dir_all(root.join("patches")).unwrap();
        assert_eq!(names(), ["Mods", "Nil mods"]);
    }

    #[test]
    fn names_and_versions_from_the_real_jars() {
        let jars = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/mod-metadata");
        if !jars.join("fabric-api.jar").exists() {
            eprintln!("jars absent (tests/fixtures/mod-metadata/download.sh); skipping");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        instance(dir.path(), r#"{"uid":"net.minecraft","version":"1.20.1"}"#);
        let files: Vec<PathBuf> = ["fabric-api.jar", "qfapi.jar", "cloth-forge.jar", "fabric.mod.json"].iter().map(|f| jars.join(f)).collect();
        assert!(add(Some(dir.path()), "a", Folder::Mods, &files).unwrap().is_empty());
        let mods = list(Some(dir.path()), "a", Folder::Mods).unwrap();
        let shown: Vec<_> = mods.iter().map(|m| (m.file_name.as_str(), m.name.as_str(), m.version.as_str())).collect();
        assert_eq!(
            shown,
            [
                ("cloth-forge.jar", "Cloth Config v10 API", "11.1.136"),
                ("fabric-api.jar", "Fabric API", "0.166.2+26.3"),
                ("fabric.mod.json", "fabric.mod.json", ""),
                ("qfapi.jar", "Quilted Fabric API", "7.7.0+0.92.2-1.20.1"),
            ]
        );
    }

    #[test]
    fn add_toggle_and_delete() {
        let dir = tempfile::tempdir().unwrap();
        let data = Some(dir.path());
        let root = instance(dir.path(), r#"{"uid":"net.minecraft","version":"1.20.1"}"#);
        let outside = dir.path().join("downloads");
        fs::create_dir_all(outside.join("folder mod")).unwrap();
        fs::write(outside.join("sodium.jar"), "not really a jar").unwrap();
        // The mods folder does not exist yet.
        assert!(list(data, "a", Folder::Mods).unwrap().is_empty());
        let failed = add(data, "a", Folder::Mods, &[outside.join("sodium.jar"), outside.join("folder mod"), outside.join("missing.jar")]).unwrap();
        assert_eq!(failed.iter().map(|(f, _)| f.file_name().unwrap().to_str().unwrap()).collect::<Vec<_>>(), ["missing.jar"]);
        let mods = list(data, "a", Folder::Mods).unwrap();
        assert_eq!(mods.iter().map(|m| (m.name.as_str(), m.is_folder)).collect::<Vec<_>>(), [("folder mod", true), ("sodium.jar", false)]);

        // Metadata of a downloaded mod names it and goes with it.
        let index = root.join("minecraft/mods/.index");
        fs::create_dir_all(&index).unwrap();
        let toml = "name = \"Sodium\"\nfilename = \"sodium.jar\"\nside = \"client\"\n[download]\nhash-format = \"sha1\"\nhash = \"00\"\nmode = \"url\"\nurl = \"https://cdn.modrinth.com/x\"\n[update.modrinth]\nmod-id = \"AANobbMI\"\nversion = \"abc\"\n";
        fs::write(index.join("sodium.pw.toml"), toml).unwrap();
        toggle(data, "a", Folder::Mods, "sodium.jar").unwrap();
        let sodium = list(data, "a", Folder::Mods).unwrap().remove(1);
        assert_eq!((sodium.name.as_str(), sodium.provider.as_str(), sodium.enabled, sodium.file_name.as_str()), ("Sodium", "modrinth", false, "sodium.jar.disabled"));

        // As in Prism, a disabled copy stays next to the new one.
        assert!(add(data, "a", Folder::Mods, &[outside.join("sodium.jar")]).unwrap().is_empty());
        let both = list(data, "a", Folder::Mods).unwrap();
        assert_eq!(both.iter().map(|m| (m.file_name.as_str(), m.enabled)).collect::<Vec<_>>(), [("folder mod", true), ("sodium.jar", true), ("sodium.jar.disabled", false)]);

        assert!(delete(data, "a", Folder::Mods, &["../instance.cfg".into()], true).is_err());
        delete(data, "a", Folder::Mods, &["sodium.jar".into(), "sodium.jar.disabled".into(), "folder mod".into()], true).unwrap();
        assert!(list(data, "a", Folder::Mods).unwrap().is_empty());
        assert!(!index.join("sodium.pw.toml").exists());
        assert!(root.join("instance.cfg").exists());
    }
}
