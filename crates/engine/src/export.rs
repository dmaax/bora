//! Exporting an instance: as a Prism zip (`ui/dialogs/ExportInstanceDialog.cpp`),
//! as a Modrinth pack (`ui/dialogs/ExportPackDialog.cpp`,
//! `modplatform/modrinth/ModrinthPackExportTask.cpp`) or as a CurseForge
//! pack (`modplatform/flame/FlamePackExportTask.cpp`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use bora_config::{Flavor, InstanceSettings, SettingsFile};
use bora_instance::export::{PackIgnore, ZipContents, collect_files, write_zip};
use bora_modplatform::{Kind, Modrinth, modrinth, packexport};

use crate::packs::Place;

/// The Modrinth dialog's fields; an empty name is the instance's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackOptions {
    pub name: String,
    pub version: String,
    pub summary: String,
    pub optional_files: bool,
}

/// The CurseForge dialog's extra fields (`ExportAuthor`, `ExportRecommendedRAM`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlameOptions {
    pub author: String,
    /// The box is checked; `ExportRecommendedRAM` is reset when it is not.
    pub recommend_ram: bool,
    /// MiB
    pub recommended_ram: i64,
}

struct Found {
    data: crate::Data,
    root: PathBuf,
    settings: InstanceSettings,
}

fn find(dir: Option<&Path>, id: &str) -> Result<Found> {
    let data = crate::open_data(dir)?;
    let root = crate::find_instance(&data.path, &data.global, id)?;
    let settings = InstanceSettings::new(SettingsFile::load(&root.join("instance.cfg"), Flavor::native())?);
    Ok(Found { data, root, settings })
}

impl Found {
    fn text(&self, id: &str) -> Result<String> {
        Ok(self.settings.get(id, &self.data.global)?.to_qstring())
    }
}

/// `FS::RemoveInvalidFilenameChars`
fn file_name(name: &str) -> String {
    name.chars().map(|c| if c.is_control() || "<>:\"|?*!\\/".contains(c) { '-' } else { c }).collect()
}

/// What the Modrinth dialog starts with (`ExportName`, `ExportVersion`,
/// `ExportSummary`, `ExportOptionalFiles`), and the instance's name.
pub fn pack_defaults(dir: Option<&Path>, id: &str) -> Result<(PackOptions, String)> {
    let found = find(dir, id)?;
    let options = PackOptions {
        name: found.text("ExportName")?,
        version: found.text("ExportVersion")?,
        summary: found.text("ExportSummary")?,
        optional_files: found.settings.get("ExportOptionalFiles", &found.data.global)?.to_bool(),
    };
    Ok((options, found.text("name")?))
}

/// `ExportPackDialog` for CurseForge: the author, and the memory to
/// recommend: the one saved, else `MaxMemAlloc` up to 12 GiB, unchecked.
pub fn flame_defaults(dir: Option<&Path>, id: &str) -> Result<FlameOptions> {
    let found = find(dir, id)?;
    let saved = found.settings.get("ExportRecommendedRAM", &found.data.global)?.to_int();
    let recommended_ram = if saved > 0 { saved } else { found.settings.get("MaxMemAlloc", &found.data.global)?.to_int().min(1024 * 12) };
    Ok(FlameOptions { author: found.text("ExportAuthor")?, recommend_ram: saved > 0, recommended_ram })
}

/// Where the save dialog starts: the home folder, named after the instance
/// (or the pack's name).
pub fn suggested_file(name: &str, modrinth: bool) -> PathBuf {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    home.join(format!("{}.{}", file_name(name), if modrinth { "mrpack" } else { "zip" }))
}

/// `IconUtils::isIconSuffix`
const ICON_SUFFIXES: [&str; 7] = ["svg", "png", "ico", "gif", "jpg", "jpeg", "webp"];

/// `SaveIcon`: a custom icon goes into the instance, so it travels with it.
/// Built-in icons are not files in the icons folder (`IconList::getIconFiles`).
fn save_icon(found: &Found) -> Result<()> {
    let key = found.text("iconKey")?;
    let icons = found.data.path.join(found.data.global.get("IconsDir")?.to_qstring());
    let mut files = Vec::new();
    for entry in std::fs::read_dir(&icons).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            files.extend(std::fs::read_dir(&path).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_file()));
        } else {
            files.push(path);
        }
    }
    files.sort();
    let matches = |p: &&PathBuf| {
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        // `completeBaseName` and `suffix`
        name.rsplit_once('.').is_some_and(|(base, suffix)| base == key && ICON_SUFFIXES.contains(&suffix))
    };
    if let Some(icon) = files.iter().find(matches) {
        std::fs::copy(icon, found.root.join(icon.file_name().context("icon")?)).context("copying the icon into the instance")?;
    }
    Ok(())
}

/// `ExportInstanceDialog::doExport`: the instance's folder, with
/// `.packignore` and the default exclusions applied, into `output`.
/// `progress` gets the files done and their total.
pub fn instance_zip(dir: Option<&Path>, id: &str, output: &Path, progress: &mut dyn FnMut(usize, usize)) -> Result<()> {
    let found = find(dir, id)?;
    let filter = PackIgnore::new(&found.root, &crate::game_root(&found.root));
    // `done` saves the paths, whether or not the export goes ahead.
    filter.save().context("saving .packignore")?;
    save_icon(&found)?;
    let files = collect_files(&found.root, &|f| filter.excludes(f)).context("Unable to export instance")?;
    let contents = ZipContents { base: &found.root, files: &files, prefix: "", extra: Vec::new(), exclude: Default::default() };
    write_zip(output, &contents, progress).with_context(|| format!("exporting to {}", output.display()))
}

/// `ExportPackDialog::done` for Modrinth: remembers the fields, then exports.
/// Returns the file written: `.mrpack` is added unless it ends in `.zip` or `.mrpack`.
pub async fn modrinth_pack(dir: Option<&Path>, id: &str, options: &PackOptions, output: &Path, progress: &mut dyn FnMut(usize, usize)) -> Result<PathBuf> {
    let mut found = find(dir, id)?;
    let global = &mut found.data.global;
    found.settings.set("ExportName", options.name.as_str(), global)?;
    found.settings.set("ExportVersion", options.version.as_str(), global)?;
    found.settings.set("ExportOptionalFiles", options.optional_files, global)?;
    found.settings.set("ExportSummary", options.summary.as_str(), global)?;
    // The OK button is disabled without a version.
    ensure!(!options.version.is_empty(), "the pack needs a version");
    let name = if options.name.is_empty() { found.text("name")? } else { options.name.clone() };
    let mut output = output.to_owned();
    let text = output.to_string_lossy();
    if !(text.ends_with(".zip") || text.ends_with(".mrpack")) {
        output = PathBuf::from(format!("{text}.mrpack"));
    }

    let game = crate::game_root(&found.root);
    // `MinecraftInstance::resourceLists`
    let mut folders: Vec<PathBuf> = ["mods", "coremods", "nilmods", "resourcepacks", "texturepacks", "shaderpacks"].iter().map(|f| game.join(f)).collect();
    if found.settings.get("GlobalDataPacksEnabled", &found.data.global)?.to_bool() {
        folders.push(Place::from(Kind::DataPack).folder(&found.root, &found.data.global)?);
    }
    let filter = packexport::filter(&found.root, &game, &folders);
    filter.save().context("saving .packignore")?;
    let pack = bora_instance::pack::PackProfileFile::parse(&std::fs::read(found.root.join("mmc-pack.json")).context("reading mmc-pack.json")?)?;
    let global = &found.data.global;
    let client = bora_net::job::build_client(&crate::proxy_from(global)).map_err(|e| anyhow::anyhow!("{e}"))?;
    let api = Modrinth {
        job: Arc::new(bora_net::NetJob::new(client, crate::job_config(global)?, None)),
        base: modrinth::API.into(),
        token: global.get("ModrinthToken")?.to_qstring(),
    };
    let indexed = !global.get("ModMetadataDisabled")?.to_bool();
    let options = packexport::Options { name, version: options.version.clone(), summary: options.summary.clone(), optional_files: options.optional_files };
    packexport::export(&api, &options, &game, &pack, &filter, indexed, &output, progress).await?;
    Ok(output)
}

/// `ExportPackDialog::done` for CurseForge: remembers the fields, then
/// exports. Returns the file written: `.zip` is added when missing.
pub async fn curseforge_pack(dir: Option<&Path>, id: &str, options: &PackOptions, flame: &FlameOptions, output: &Path, progress: &mut dyn FnMut(usize, usize)) -> Result<PathBuf> {
    let mut found = find(dir, id)?;
    let global = &mut found.data.global;
    found.settings.set("ExportName", options.name.as_str(), global)?;
    found.settings.set("ExportVersion", options.version.as_str(), global)?;
    found.settings.set("ExportOptionalFiles", options.optional_files, global)?;
    found.settings.set("ExportAuthor", flame.author.as_str(), global)?;
    if flame.recommend_ram {
        found.settings.set("ExportRecommendedRAM", flame.recommended_ram, global)?;
    } else {
        found.settings.reset("ExportRecommendedRAM", global)?;
    }
    ensure!(!options.version.is_empty(), "the pack needs a version");
    let name = if options.name.is_empty() { found.text("name")? } else { options.name.clone() };
    let mut output = output.to_owned();
    if !output.to_string_lossy().ends_with(".zip") {
        output = PathBuf::from(format!("{}.zip", output.to_string_lossy()));
    }
    let game = crate::game_root(&found.root);
    let mut folders: Vec<PathBuf> = ["mods", "coremods", "nilmods", "resourcepacks", "texturepacks", "shaderpacks"].iter().map(|f| game.join(f)).collect();
    if found.settings.get("GlobalDataPacksEnabled", &found.data.global)?.to_bool() {
        folders.push(Place::from(Kind::DataPack).folder(&found.root, &found.data.global)?);
    }
    let filter = packexport::filter(&found.root, &game, &folders);
    filter.save().context("saving .packignore")?;
    let pack = bora_instance::pack::PackProfileFile::parse(&std::fs::read(found.root.join("mmc-pack.json")).context("reading mmc-pack.json")?)?;
    let api = crate::flame::api(&found.data)?;
    let indexed = !found.data.global.get("ModMetadataDisabled")?.to_bool();
    let options = bora_modplatform::flame::export::Options {
        name,
        version: options.version.clone(),
        author: flame.author.clone(),
        optional_files: options.optional_files,
        recommended_ram: if flame.recommend_ram { flame.recommended_ram } else { 0 },
    };
    bora_modplatform::flame::export::export(&api, &options, &game, &pack, &filter, indexed, &output, progress).await?;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Read;

    fn instance(data: &Path) -> PathBuf {
        let root = data.join("instances/a");
        fs::create_dir_all(root.join("minecraft/logs")).unwrap();
        fs::write(root.join("instance.cfg"), "[General]\nConfigVersion=1.3\nInstanceType=OneSix\nname=My: Pack\niconKey=custom\n").unwrap();
        fs::write(root.join("mmc-pack.json"), r#"{"components":[{"uid":"net.minecraft","version":"1.21.4"}],"formatVersion":1}"#).unwrap();
        fs::write(root.join("minecraft/options.txt"), "o").unwrap();
        fs::write(root.join("minecraft/logs/latest.log"), "l").unwrap();
        fs::create_dir_all(root.join("minecraft/saves/w")).unwrap();
        fs::write(root.join("minecraft/saves/w/level.dat"), "w").unwrap();
        fs::write(root.join(".packignore"), "minecraft/saves").unwrap();
        fs::create_dir_all(data.join("icons")).unwrap();
        fs::write(data.join("icons/custom.png"), "png").unwrap();
        root
    }

    fn block_on<T>(f: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(f)
    }

    fn names(path: &Path) -> Vec<String> {
        zip::ZipArchive::new(fs::File::open(path).unwrap()).unwrap().file_names().map(str::to_owned).collect()
    }

    #[test]
    fn instance_zip_is_an_instance_again() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let root = instance(&data);
        let output = dir.path().join("a.zip");
        instance_zip(Some(&data), "a", &output, &mut |_, _| {}).unwrap();
        // The icon is copied into the instance; logs and `.packignore`d paths stay out.
        assert!(root.join("custom.png").exists());
        let mut names = names(&output);
        names.sort();
        assert_eq!(names, ["custom.png", "instance.cfg", "minecraft/options.txt", "mmc-pack.json"]);
        // `InstanceImportTask` takes the folder with `instance.cfg` as the instance.
        let other = dir.path().join("other/instances");
        let mut zip = zip::ZipArchive::new(fs::File::open(&output).unwrap()).unwrap();
        zip.extract(other.join("b")).unwrap();
        let found = bora_instance::discovery::discover(std::slice::from_ref(&other));
        assert_eq!(found.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), ["b"]);
        let mut cfg = String::new();
        zip.by_name("instance.cfg").unwrap().read_to_string(&mut cfg).unwrap();
        assert!(cfg.contains("name=My: Pack"));
    }

    #[test]
    fn modrinth_options_are_remembered() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        instance(&data);
        let (options, name) = pack_defaults(Some(&data), "a").unwrap();
        assert_eq!(options, PackOptions { name: String::new(), version: "1.0.0".into(), summary: String::new(), optional_files: true });
        assert_eq!(name, "My: Pack");
        assert_eq!(suggested_file(&name, true).file_name().unwrap(), "My- Pack.mrpack");
        let options = PackOptions { name: "N".into(), version: "2".into(), summary: "S".into(), optional_files: false };
        // Nothing to look up: no request is made.
        let output = dir.path().join("out");
        let written = block_on(modrinth_pack(Some(&data), "a", &options, &output, &mut |_, _| {})).unwrap();
        assert_eq!(written, dir.path().join("out.mrpack"));
        assert_eq!(names(&written), ["modrinth.index.json", "overrides/options.txt"]);
        assert_eq!(pack_defaults(Some(&data), "a").unwrap().0, options);
        let empty = PackOptions { version: String::new(), ..options };
        assert!(block_on(modrinth_pack(Some(&data), "a", &empty, &output, &mut |_, _| {})).is_err());
    }
}
