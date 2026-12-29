//! Resource packs, texture packs, shader packs and data packs of an instance:
//! `ResourcePackPage.cpp`, `TexturePackPage.cpp`, `ShaderPackPage.cpp`,
//! `DataPackPage.cpp`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use bora_config::{Flavor, InstanceSettings, SettingsFile};
use bora_modplatform::{Kind, packwiz};
use bora_resources::modfolder::{EnableAction, Resource, ResourceFolder, ResourceKind};

/// Where resources of a kind are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub kind: Kind,
    /// The folder of the world, for data packs. Without it, they are the global ones.
    pub world: Option<String>,
}

impl From<Kind> for Place {
    fn from(kind: Kind) -> Place {
        Place { kind, world: None }
    }
}

impl Place {
    pub fn label(&self) -> String {
        match (self.kind, &self.world) {
            (Kind::DataPack, Some(world)) => format!("Data packs: {world}"),
            (Kind::DataPack, None) => "Global data packs".into(),
            (Kind::ShaderPack, _) => "Shader packs".into(),
            (Kind::ResourcePack, _) => "Resource packs".into(),
            (Kind::TexturePack, _) => "Texture packs".into(),
            (Kind::Mod, _) => "Mods".into(),
            (Kind::Modpack, _) => "Modpacks".into(),
        }
    }

    pub(crate) fn folder(&self, root: &Path, global: &bora_config::GlobalSettings) -> Result<PathBuf> {
        let game = crate::game_root(root);
        Ok(match (self.kind, &self.world) {
            (Kind::DataPack, Some(world)) => crate::worlds::find(&game.join("saves"), world)?.join("datapacks"),
            // `MinecraftInstance::dataPacksDir`
            (Kind::DataPack, None) => {
                let path = settings(root)?.get("GlobalDataPacksPath", global)?.to_qstring();
                game.join(if path.is_empty() { "datapacks" } else { &path })
            }
            (Kind::ShaderPack, _) => game.join("shaderpacks"),
            (Kind::ResourcePack, _) => game.join("resourcepacks"),
            // `MinecraftInstance::texturePacksDir`
            (Kind::TexturePack, _) => game.join("texturepacks"),
            (Kind::Mod, _) => game.join("mods"),
            (Kind::Modpack, _) => anyhow::bail!("modpacks are not in an instance"),
        })
    }
}

fn settings(root: &Path) -> Result<InstanceSettings> {
    Ok(InstanceSettings::new(SettingsFile::load(&root.join("instance.cfg"), Flavor::native())?))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pack {
    pub file_name: String,
    pub name: String,
    pub description: String,
    pub enabled: bool,
    /// Folders cannot be disabled.
    pub is_folder: bool,
    /// The bytes of `pack.png`, shown as the pack's icon; empty when there is
    /// none. Shader packs have no icon (`ShaderPackFolderModel`).
    pub icon: Vec<u8>,
}

/// What an instance has packs in, its worlds last.
pub fn places(dir: Option<&Path>, instance: &str) -> Result<Vec<Place>> {
    let data = crate::open_data(dir)?;
    let root = crate::find_instance(&data.path, &data.global, instance)?;
    let mut places = vec![Kind::ResourcePack.into()];
    // `TexturePackPage::shouldDisplay`: the profile has the `texturepacks`
    // trait (Minecraft before 1.6 in the meta). The page order of
    // `InstancePageProvider`: resource packs, texture packs, shader packs.
    if has_trait(&root, &data.path, "texturepacks") {
        places.push(Kind::TexturePack.into());
    }
    places.push(Kind::ShaderPack.into());
    if settings(&root)?.get("GlobalDataPacksEnabled", &data.global)?.to_bool() {
        places.push(Kind::DataPack.into());
    }
    let worlds = crate::worlds::folders(&crate::game_root(&root).join("saves"));
    places.extend(worlds.into_iter().map(|w| Place { kind: Kind::DataPack, world: Some(w) }));
    Ok(places)
}

/// `MinecraftInstance::traits`: those of the launch profile. Without the
/// metadata (never launched, or an unreadable file) there are none.
fn has_trait(root: &Path, data: &Path, name: &str) -> bool {
    bora_meta::instance_profile::build(root, &data.join("meta"), &crate::components::runtime()).is_ok_and(|b| b.profile.has_trait(name))
}

fn folder(dir: Option<&Path>, instance: &str, place: &Place) -> Result<ResourceFolder> {
    let data = crate::open_data(dir)?;
    let root = crate::find_instance(&data.path, &data.global, instance)?;
    Ok(ResourceFolder::new(&place.folder(&root, &data.global)?))
}

/// Shaders keep their options in text files next to them.
fn is_pack(r: &Resource) -> bool {
    matches!(r.kind, ResourceKind::Folder | ResourceKind::ZipFile)
}

pub fn list(dir: Option<&Path>, instance: &str, place: &Place) -> Result<Vec<Pack>> {
    let folder = folder(dir, instance, place)?;
    let pack = |r: &Resource| {
        let pack = bora_resources::resourcepack::process(&folder.dir().join(&r.file_name));
        let name = r.effective_name();
        Pack {
            file_name: r.file_name.clone(),
            name: name.strip_suffix(".zip").unwrap_or(name).to_owned(),
            description: match place.kind {
                Kind::ShaderPack if pack.has_shaders => String::new(),
                Kind::ShaderPack => "Not a shader pack: it has no shaders folder".into(),
                Kind::TexturePack => bora_resources::resourcepack::texture_pack(&folder.dir().join(&r.file_name)).unwrap_or_else(|| "Not a texture pack: it has no pack.txt".into()),
                _ => pack.description,
            },
            enabled: r.enabled,
            is_folder: r.kind == ResourceKind::Folder,
            // `ResourcePackFolderModel`, `TexturePackFolderModel` and
            // `DataPackFolderModel::data` (`Qt::DecorationRole`).
            icon: match place.kind {
                Kind::ShaderPack => Vec::new(),
                _ => bora_resources::resourcepack::pack_png(&folder.dir().join(&r.file_name)).unwrap_or_default(),
            },
        }
    };
    Ok(folder.resources().iter().filter(|r| is_pack(r)).map(pack).collect())
}

pub fn toggle(dir: Option<&Path>, instance: &str, place: &Place, file_name: &str) -> Result<()> {
    let mut folder = folder(dir, instance, place)?;
    let index = folder.resources().iter().position(|r| r.file_name == file_name).context("the pack is gone")?;
    ensure!(folder.enable(index, EnableAction::Toggle), "the pack could not be renamed");
    Ok(())
}

/// To the trash, unless `permanent`.
pub fn delete(dir: Option<&Path>, instance: &str, place: &Place, file_name: &str, permanent: bool) -> Result<()> {
    remove(&folder(dir, instance, place)?, file_name, permanent)?.context("the pack is gone")
}

/// `Resource::destroy`: the file and its metadata. `None` when there is no such file.
pub(crate) fn remove(folder: &ResourceFolder, file_name: &str, permanent: bool) -> Result<Option<()>> {
    let Some(resource) = folder.resources().iter().find(|r| r.file_name == file_name) else { return Ok(None) };
    let path = folder.dir().join(file_name);
    if !permanent {
        trash::delete(&path)?;
    } else if resource.kind == ResourceKind::Folder {
        crate::manage::remove(&path)?;
    } else {
        std::fs::remove_file(&path)?;
    }
    for old in packwiz::read_all(&folder.dir().join(".index")).iter().filter(|m| m.file_name == resource.effective_name()) {
        std::fs::remove_file(&old.path)?;
    }
    Ok(Some(()))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn packs_of_each_place() {
        let dir = tempfile::tempdir().unwrap();
        let data = Some(dir.path());
        let root = dir.path().join("instances/a");
        let game = root.join("minecraft");
        fs::create_dir_all(game.join("shaderpacks/Sun/shaders")).unwrap();
        fs::create_dir_all(game.join("saves/World/datapacks/.index")).unwrap();
        fs::write(game.join("saves/World/level.dat"), "").unwrap();
        fs::write(root.join("mmc-pack.json"), r#"{"formatVersion":1,"components":[]}"#).unwrap();
        let config = "[General]\nConfigVersion=1.3\nInstanceType=OneSix\nname=A\n";
        fs::write(root.join("instance.cfg"), config).unwrap();
        let labels = || places(data, "a").unwrap().iter().map(Place::label).collect::<Vec<_>>();
        assert_eq!(labels(), ["Resource packs", "Shader packs", "Data packs: World"]);
        fs::write(root.join("instance.cfg"), format!("{config}GlobalDataPacksEnabled=true\nGlobalDataPacksPath=config/packs\n")).unwrap();
        assert_eq!(labels()[2], "Global data packs");
        fs::create_dir_all(game.join("config/packs/Mine")).unwrap();
        assert_eq!(list(data, "a", &Kind::DataPack.into()).unwrap()[0].name, "Mine");

        fs::write(game.join("shaderpacks/Sun.txt"), "options").unwrap();
        let shaders = list(data, "a", &Kind::ShaderPack.into()).unwrap();
        assert_eq!((shaders.len(), shaders[0].name.as_str(), shaders[0].description.as_str()), (1, "Sun", ""));

        let world = Place { kind: Kind::DataPack, world: Some("World".into()) };
        let packs = game.join("saves/World/datapacks");
        fs::write(packs.join("p.zip"), "").unwrap();
        toggle(data, "a", &world, "p.zip").unwrap();
        let pack = list(data, "a", &world).unwrap().remove(0);
        assert_eq!((pack.name.as_str(), pack.enabled, pack.file_name.as_str()), ("p", false, "p.zip.disabled"));
        assert!(delete(data, "a", &world, "../level.dat", true).is_err());
        delete(data, "a", &world, &pack.file_name, true).unwrap();
        assert!(list(data, "a", &world).unwrap().is_empty());
        assert!(list(data, "a", &Place { kind: Kind::DataPack, world: Some("..".into()) }).is_err());
    }

    #[test]
    fn texture_packs_with_the_trait() {
        let dir = tempfile::tempdir().unwrap();
        let data = Some(dir.path());
        let root = dir.path().join("instances/old");
        let game = root.join("minecraft");
        fs::create_dir_all(game.join("texturepacks/Folder")).unwrap();
        fs::write(game.join("texturepacks/Folder/pack.txt"), "line one\nline two").unwrap();
        fs::create_dir_all(game.join("texturepacks/Empty")).unwrap();
        fs::write(root.join("instance.cfg"), "[General]\nConfigVersion=1.3\nInstanceType=OneSix\nname=Old\n").unwrap();
        fs::write(root.join("mmc-pack.json"), r#"{"formatVersion":1,"components":[{"uid":"net.minecraft","version":"1.5.2"}]}"#).unwrap();
        let labels = || places(data, "old").unwrap().iter().map(Place::label).collect::<Vec<_>>();
        // No metadata yet: no traits.
        assert_eq!(labels(), ["Resource packs", "Shader packs"]);
        let meta = dir.path().join("meta/net.minecraft");
        fs::create_dir_all(&meta).unwrap();
        fs::write(meta.join("1.5.2.json"), r#"{"formatVersion":1,"uid":"net.minecraft","version":"1.5.2","+traits":["legacyLaunch","texturepacks"]}"#).unwrap();
        assert_eq!(labels(), ["Resource packs", "Texture packs", "Shader packs"]);
        let packs = list(data, "old", &Kind::TexturePack.into()).unwrap();
        let shown: Vec<_> = packs.iter().map(|p| (p.name.as_str(), p.description.as_str())).collect();
        assert_eq!(shown, [("Empty", "Not a texture pack: it has no pack.txt"), ("Folder", "line one\nline two")]);
        assert!(packs.iter().all(|p| p.icon.is_empty()));
        fs::write(game.join("texturepacks/Folder/pack.png"), b"png").unwrap();
        let mut zip = zip::ZipWriter::new(fs::File::create(game.join("texturepacks/Zip.zip")).unwrap());
        zip.start_file("pack.txt", zip::write::SimpleFileOptions::default()).unwrap();
        std::io::Write::write_all(&mut zip, b"zipped").unwrap();
        zip.start_file("pack.png", zip::write::SimpleFileOptions::default()).unwrap();
        std::io::Write::write_all(&mut zip, b"zipped png").unwrap();
        zip.finish().unwrap();
        let icons: Vec<_> = list(data, "old", &Kind::TexturePack.into()).unwrap().into_iter().map(|p| (p.name, p.icon)).collect();
        assert_eq!(icons, [("Empty".into(), Vec::new()), ("Folder".into(), b"png".to_vec()), ("Zip".into(), b"zipped png".to_vec())]);
    }
}
