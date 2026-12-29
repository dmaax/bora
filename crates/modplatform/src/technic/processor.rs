//! Port of Prism 12.0.0's `modplatform/technic/TechnicPackProcessor.cpp`: turns
//! an extracted Technic pack (`<staging>/minecraft`) into an instance, the
//! components found in `bin/modpack.jar` or `bin/version.json`.

use std::io::Read;
use std::path::Path;

use bora_config::{Flavor, IniFile, InstanceSettings, SettingsFile};
use bora_instance::pack::{ComponentEntry, PackProfileFile};
use serde_json::{Map, Value, json};

use crate::Error;

fn failed(what: impl std::fmt::Display) -> Error {
    Error::Pack(what.to_string())
}

/// `QString::section(sep, start)` (and `section(sep, start, start)` with `only`).
fn section(text: &str, sep: char, start: usize, only: bool) -> String {
    let fields: Vec<&str> = text.split(sep).collect();
    match fields.get(start..) {
        Some(rest) if only => rest.first().copied().unwrap_or_default().to_owned(),
        Some(rest) => rest.join(&sep.to_string()),
        None => String::new(),
    }
}

/// The component list being built (`buildingFromScratch`).
pub(crate) struct Components(pub(crate) PackProfileFile);

impl Components {
    /// `PackProfile::setComponentVersion`: changes the component if it is
    /// there, otherwise appends it.
    pub(crate) fn set(&mut self, uid: &str, version: &str, important: bool) {
        if let Some(c) = self.0.components.iter_mut().find(|c| c.uid == uid) {
            c.version = version.to_owned();
            c.important = important;
            return;
        }
        self.0.components.push(ComponentEntry { uid: uid.to_owned(), version: version.to_owned(), important, ..Default::default() });
    }
}

/// `QUuid::createUuid().toString(QUuid::WithoutBraces)`
pub(crate) fn uuid() -> Result<String, Error> {
    let hex = bora_config::create_instance_uuid().map_err(std::io::Error::other)?;
    Ok(format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..]))
}

/// `PackProfile::installJarMods_internal` for one file: copied to
/// `jarmods/<uuid>.jar`, described by `patches/custom.jarmod.<uuid>.json`.
/// The same files as `engine::components::add_jar_mods` writes.
pub(crate) fn install_jar_mod(root: &Path, components: &mut Components, file: &Path) -> Result<(), Error> {
    let id = uuid()?;
    let jarmods = root.join("jarmods");
    let patches = root.join("patches");
    std::fs::create_dir_all(&jarmods)?;
    std::fs::create_dir_all(&patches)?;
    let target = format!("{id}.jar");
    std::fs::copy(file, jarmods.join(&target))?;
    // `QFileInfo::completeBaseName`
    let file_name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let base = file_name.rsplit_once('.').map_or(file_name.as_str(), |(b, _)| b).to_owned();
    let mut lib = Map::new();
    lib.insert("name".into(), format!("custom.jarmods:{id}:1").into());
    lib.insert("MMC-hint".into(), "local".into());
    lib.insert("MMC-filename".into(), target.into());
    lib.insert("MMC-displayname".into(), base.clone().into());
    let (uid, name) = (format!("custom.jarmod.{id}"), format!("{base} (jar mod)"));
    let patch = json!({ "formatVersion": 1, "name": name, "uid": uid, "jarMods": [Value::Object(lib)] });
    std::fs::write(patches.join(format!("{uid}.json")), bora_qtjson::to_indented(&patch))?;
    // `Component(parent, uid, file)`: the file's name and (empty) version are cached.
    components.0.components.push(ComponentEntry { uid, cached_name: name, ..Default::default() });
    Ok(())
}

/// `INIFile::loadFile(QByteArray)` + `operator[](key).toString()`. A file Qt
/// cannot read leaves the values empty, as in Prism.
fn property(data: &[u8], key: &str) -> String {
    IniFile::load_bytes(data, Flavor::native()).ok().and_then(|ini| ini.get(key).map(|v| v.to_qstring())).unwrap_or_default()
}

fn read_entry(zip: &mut zip::ZipArchive<std::fs::File>, name: &str) -> Option<Result<Vec<u8>, Error>> {
    let index = zip.index_for_name(name)?;
    let mut data = Vec::new();
    Some(zip.by_index(index).map_err(failed).and_then(|mut e| e.read_to_end(&mut data).map_err(Error::from)).map(|_| data))
}

/// What `bin/modpack.jar` gave: a `version.json` to read, or the finished list.
enum Jar {
    VersionJson(Vec<u8>, String),
    Done,
}

fn read_modpack_jar(root: &Path, jar: &Path, minecraft: &str, components: &mut Components) -> Result<Jar, Error> {
    let file = std::fs::File::open(jar).map_err(|e| failed(format!("Unable to open \"bin/modpack.jar\" file: {e}")))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| failed(format!("Unable to open \"bin/modpack.jar\" file: {e}")))?;
    if zip.index_for_name("version.json").is_some() {
        let mut fml_minecraft = String::new();
        if let Some(data) = read_entry(&mut zip, "fmlversion.properties") {
            let data = data.map_err(|e| failed(format!("Unable to open \"fmlversion.properties\": {e}")))?;
            fml_minecraft = property(&data, "fmlbuild.mcversion");
        }
        let data = read_entry(&mut zip, "version.json").unwrap_or_else(|| Err(failed("no version.json")));
        let data = data.map_err(|e| failed(format!("Unable to open \"version.json\": {e}")))?;
        return Ok(Jar::VersionJson(data, fml_minecraft));
    }
    if minecraft.is_empty() {
        return Err(failed("Could not find \"version.json\" inside \"bin/modpack.jar\", but Minecraft version is unknown"));
    }
    components.set("net.minecraft", minecraft, true);
    install_jar_mod(root, components, jar)?;
    // Forge for 1.4.7 and for 1.5.2 require extra libraries: the Forge version
    // becomes a component (its code still comes from the jar mod).
    if let Some(data) = read_entry(&mut zip, "forgeversion.properties") {
        let data = data.map_err(|e| failed(format!("Unable to open \"forgeversion.properties\": {e}")))?;
        let parts: Vec<String> = ["major", "minor", "revision", "build"].iter().map(|p| property(&data, &format!("forge.{p}.number"))).collect();
        if parts.iter().any(String::is_empty) {
            return Err(failed("Invalid \"forgeversion.properties\"!"));
        }
        components.set("net.minecraftforge", &parts.join("."), false);
    }
    Ok(Jar::Done)
}

/// `<Technic library name prefix>` → our component (`loaderMap`).
const LOADERS: [(&str, &str); 3] = [
    ("net.fabricmc:fabric-loader:", "net.fabricmc.fabric-loader"),
    ("net.minecraftforge:minecraftforge:", "net.minecraftforge"),
    ("org.quiltmc:quilt-loader:", "org.quiltmc.quilt-loader"),
];

/// The components a `version.json` describes.
fn read_version_json(data: &[u8], fml_minecraft: &str, components: &mut Components) -> Result<(), Error> {
    let not_understood = |why: &str| failed(format!("Could not understand \"version.json\":\n{why}"));
    let root: Value = serde_json::from_slice(data).map_err(|e| not_understood(&e.to_string()))?;
    let root = root.as_object().ok_or_else(|| not_understood("not an object"))?;
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    let mut minecraft = root.get("inheritsFrom").map(text).unwrap_or_default();
    if minecraft.is_empty() {
        if fml_minecraft.is_empty() {
            return Err(not_understood("inheritsFrom is missing"));
        }
        minecraft = fml_minecraft.to_owned();
    }
    components.set("net.minecraft", &minecraft, true);
    for library in root.get("libraries").and_then(Value::as_array).into_iter().flatten() {
        let Some(library) = library.as_object() else { continue };
        let name = library.get("name").map(text).unwrap_or_default();
        if name.starts_with("net.neoforged.fancymodloader:") {
            // No easy way to get the version from the libraries: the arguments have it.
            let arguments = root.get("arguments").and_then(|a| a.get("game")).and_then(Value::as_array);
            let mut version_next = false;
            let mut version = String::new();
            for argument in arguments.into_iter().flatten().map(text) {
                if version_next {
                    version = argument;
                    break;
                }
                version_next = argument == "--fml.neoForgeVersion" || argument == "--fml.forgeVersion";
            }
            if !version.is_empty() {
                components.set("net.neoforged", &version, false);
            }
            break;
        }
        if (name.starts_with("net.minecraftforge:forge:") || name.starts_with("net.minecraftforge:fmlloader:")) && name.contains('-') {
            // 1.7.10 versions sometimes look like 1.7.10-10.13.4.1614-1.7.10: the middle part.
            let only = section(&name, ':', 2, false).starts_with("1.7.10-");
            components.set("net.minecraftforge", &section(&name, '-', 1, only), false);
            break;
        }
        // Prism's inner `break` leaves only this lookup: later libraries are still read.
        if let Some((_, uid)) = LOADERS.iter().find(|(prefix, _)| name.starts_with(prefix)) {
            components.set(uid, &section(&name, ':', 2, false), false);
        }
    }
    Ok(())
}

/// `TechnicPackProcessor::run`: writes `instance.cfg` (name, and the icon
/// unless it is `default`), `mmc-pack.json` and, for a pack whose
/// `bin/modpack.jar` has no `version.json`, a jar mod. `minecraft` is the
/// version the platform gave (empty for an imported file).
pub fn process(staging: &Path, name: &str, icon: &str, minecraft: &str) -> Result<(), Error> {
    let game = staging.join("minecraft");
    let mut inst = InstanceSettings::new(SettingsFile::load(&staging.join("instance.cfg"), Flavor::native()).map_err(failed)?);
    let mut global = bora_instance::create::default_global(staging)?;
    // `MinecraftInstance instance(globalSettings, …)`: uuid and InstanceType.
    bora_instance::create::construct_minecraft_instance(&mut inst, &mut global)?;
    inst.set("name", name, &mut global).map_err(failed)?;
    if icon != "default" {
        inst.set("iconKey", icon, &mut global).map_err(failed)?;
    }
    drop(global);

    let mut components = Components(PackProfileFile::default());
    let (jar, version_json) = (game.join("bin/modpack.jar"), game.join("bin/version.json"));
    let read = if jar.exists() {
        match read_modpack_jar(staging, &jar, minecraft, &mut components)? {
            Jar::VersionJson(data, fml) => Some((data, fml)),
            Jar::Done => None,
        }
    } else if version_json.exists() {
        let data = std::fs::read(&version_json).map_err(|e| failed(format!("Unable to open \"version.json\": {e}")))?;
        Some((data, String::new()))
    } else {
        // The "Vanilla" modpack, which the search leaves out.
        components.set("net.minecraft", minecraft, true);
        None
    };
    if let Some((data, fml)) = read {
        read_version_json(&data, &fml, &mut components)?;
    }
    bora_config::fsx::atomic_write(&staging.join("mmc-pack.json"), &components.0.to_bytes())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zip(path: &Path, entries: &[(&str, &[u8])]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (name, data) in entries {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
    }

    fn pack(staging: &Path) -> Vec<(String, String, bool)> {
        let pack = PackProfileFile::parse(&std::fs::read(staging.join("mmc-pack.json")).unwrap()).unwrap();
        pack.components.into_iter().map(|c| (c.uid, c.version, c.important)).collect()
    }

    fn owned(list: &[(&str, &str, bool)]) -> Vec<(String, String, bool)> {
        list.iter().map(|(u, v, i)| (u.to_string(), v.to_string(), *i)).collect()
    }

    fn version_json(dir: &Path, json: &str) -> Vec<(String, String, bool)> {
        std::fs::create_dir_all(dir.join("minecraft/bin")).unwrap();
        std::fs::write(dir.join("minecraft/bin/version.json"), json).unwrap();
        process(dir, "P", "default", "").unwrap();
        pack(dir)
    }

    #[test]
    fn qt_sections() {
        assert_eq!(section("net.minecraftforge:forge:1.12.2-14.23.5.2860", ':', 2, false), "1.12.2-14.23.5.2860");
        assert_eq!(section("a:b:c:d", ':', 2, false), "c:d");
        assert_eq!(section("a:b", ':', 2, false), "");
        assert_eq!(section("x:1.7.10-10.13.4.1614-1.7.10", '-', 1, true), "10.13.4.1614");
        assert_eq!(section("x:1.12.2-14.23-b", '-', 1, false), "14.23-b");
    }

    #[test]
    fn loaders_from_version_json() {
        let tmp = tempfile::tempdir().unwrap();
        let run = |name: &str, json: &str| version_json(&tmp.path().join(name), json);
        // Forge: the part after the first dash; 1.7.10 keeps only the middle.
        let forge = r#"{"inheritsFrom":"1.12.2","libraries":[{"name":"net.minecraftforge:forge:1.12.2-14.23.5.2860"},{"name":"net.fabricmc:fabric-loader:0.1"}]}"#;
        assert_eq!(run("forge", forge), owned(&[("net.minecraft", "1.12.2", true), ("net.minecraftforge", "14.23.5.2860", false)]));
        let old = r#"{"inheritsFrom":"1.7.10","libraries":[{"name":"net.minecraftforge:forge:1.7.10-10.13.4.1614-1.7.10"}]}"#;
        assert_eq!(run("old", old), owned(&[("net.minecraft", "1.7.10", true), ("net.minecraftforge", "10.13.4.1614", false)]));
        let fmlloader = r#"{"inheritsFrom":"1.20.1","libraries":[{"name":"net.minecraftforge:fmlloader:1.20.1-47.2.0"}]}"#;
        assert_eq!(run("fmlloader", fmlloader), owned(&[("net.minecraft", "1.20.1", true), ("net.minecraftforge", "47.2.0", false)]));
        // Fabric and Quilt: the third part; every library is looked at.
        let fabric = r#"{"inheritsFrom":"1.21.1","libraries":["x",{"name":"org.ow2.asm:asm:9.6"},{"name":"net.fabricmc:fabric-loader:0.16.5"},{"name":"org.quiltmc:quilt-loader:0.26.0"}]}"#;
        assert_eq!(
            run("fabric", fabric),
            owned(&[("net.minecraft", "1.21.1", true), ("net.fabricmc.fabric-loader", "0.16.5", false), ("org.quiltmc.quilt-loader", "0.26.0", false)])
        );
        let legacy = r#"{"inheritsFrom":"1.6.4","libraries":[{"name":"net.minecraftforge:minecraftforge:9.11.1.965"}]}"#;
        assert_eq!(run("legacy", legacy), owned(&[("net.minecraft", "1.6.4", true), ("net.minecraftforge", "9.11.1.965", false)]));
        // NeoForge: the version comes from the game arguments.
        let neo = r#"{"inheritsFrom":"1.21.1","arguments":{"game":["--fml.neoFormVersion","x","--fml.neoForgeVersion","21.1.65"]},"libraries":[{"name":"net.neoforged.fancymodloader:loader:4.0.24"},{"name":"net.fabricmc:fabric-loader:0.1"}]}"#;
        assert_eq!(run("neo", neo), owned(&[("net.minecraft", "1.21.1", true), ("net.neoforged", "21.1.65", false)]));
        let neo_1201 = r#"{"inheritsFrom":"1.20.1","arguments":{"game":["--fml.forgeVersion","47.1.104"]},"libraries":[{"name":"net.neoforged.fancymodloader:loader:1"}]}"#;
        assert_eq!(run("neo1201", neo_1201), owned(&[("net.minecraft", "1.20.1", true), ("net.neoforged", "47.1.104", false)]));
        // Vanilla.
        assert_eq!(run("vanilla", r#"{"inheritsFrom":"1.21.4"}"#), owned(&[("net.minecraft", "1.21.4", true)]));
        // inheritsFrom is needed here.
        let dir = tmp.path().join("bad");
        std::fs::create_dir_all(dir.join("minecraft/bin")).unwrap();
        std::fs::write(dir.join("minecraft/bin/version.json"), "{}").unwrap();
        assert!(process(&dir, "P", "default", "").unwrap_err().to_string().contains("inheritsFrom is missing"));
        std::fs::write(dir.join("minecraft/bin/version.json"), "[]").unwrap();
        assert!(process(&dir, "P", "default", "").unwrap_err().to_string().contains("Could not understand"));
    }

    #[test]
    fn modpack_jar_with_version_json() {
        let tmp = tempfile::tempdir().unwrap();
        let jar = tmp.path().join("minecraft/bin/modpack.jar");
        // A 1.6 pack: no inheritsFrom, the version from fmlversion.properties.
        let props = b"#comment\nfmlbuild.mcversion=1.6.4\nfmlbuild.major.number=6\n";
        zip(&jar, &[("version.json", br#"{"libraries":[{"name":"net.minecraftforge:minecraftforge:9.11.1.965"}]}"#), ("fmlversion.properties", props)]);
        process(tmp.path(), "P", "default", "1.5.2").unwrap();
        assert_eq!(pack(tmp.path()), owned(&[("net.minecraft", "1.6.4", true), ("net.minecraftforge", "9.11.1.965", false)]));
        // Not a jar mod in this case.
        assert!(!tmp.path().join("jarmods").exists());
    }

    #[test]
    fn modpack_jar_as_jar_mod() {
        let tmp = tempfile::tempdir().unwrap();
        let jar = tmp.path().join("minecraft/bin/modpack.jar");
        let props = b"forge.major.number=7\nforge.minor.number=8\nforge.revision.number=1\nforge.build.number=738\n";
        zip(&jar, &[("forgeversion.properties", props), ("net/minecraft/x.class", b"")]);
        // The Minecraft version must be known.
        let err = process(tmp.path(), "P", "default", "").unwrap_err();
        assert!(err.to_string().contains("Minecraft version is unknown"), "{err}");

        process(tmp.path(), "Tekkit Lite", "technic_tekkitlite", "1.4.7").unwrap();
        let p = PackProfileFile::parse(&std::fs::read(tmp.path().join("mmc-pack.json")).unwrap()).unwrap();
        let uids: Vec<&str> = p.components.iter().map(|c| c.uid.as_str()).collect();
        assert_eq!(uids[0], "net.minecraft");
        assert_eq!(uids[2], "net.minecraftforge");
        assert_eq!((p.components[0].version.as_str(), p.components[2].version.as_str()), ("1.4.7", "7.8.1.738"));
        let id = uids[1].strip_prefix("custom.jarmod.").unwrap().to_owned();
        assert_eq!(p.components[1].cached_name, "modpack (jar mod)");
        // `componentToJsonV1`: a jar mod has no version of its own.
        let text = String::from_utf8(p.to_bytes()).unwrap();
        assert!(text.contains(&format!("{{\n            \"cachedName\": \"modpack (jar mod)\",\n            \"uid\": \"custom.jarmod.{id}\"\n        }}")), "{text}");
        assert_eq!(std::fs::read(tmp.path().join(format!("jarmods/{id}.jar"))).unwrap(), std::fs::read(&jar).unwrap());
        let patch = std::fs::read_to_string(tmp.path().join(format!("patches/custom.jarmod.{id}.json"))).unwrap();
        assert_eq!(patch, format!("{{\n    \"formatVersion\": 1,\n    \"jarMods\": [\n        {{\n            \"MMC-displayname\": \"modpack\",\n            \"MMC-filename\": \"{id}.jar\",\n            \"MMC-hint\": \"local\",\n            \"name\": \"custom.jarmods:{id}:1\"\n        }}\n    ],\n    \"name\": \"modpack (jar mod)\",\n    \"uid\": \"custom.jarmod.{id}\"\n}}\n"));
        let cfg = std::fs::read_to_string(tmp.path().join("instance.cfg")).unwrap();
        assert!(cfg.contains("name=Tekkit Lite\n") && cfg.contains("iconKey=technic_tekkitlite\n"), "{cfg}");

        // An incomplete forgeversion.properties.
        let other = tmp.path().join("other");
        zip(&other.join("minecraft/bin/modpack.jar"), &[("forgeversion.properties", b"forge.major.number=7\n")]);
        assert!(process(&other, "P", "default", "1.4.7").unwrap_err().to_string().contains("Invalid"));
    }

    #[test]
    fn vanilla_pack_and_default_icon() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("minecraft/config")).unwrap();
        process(tmp.path(), "Plain", "default", "1.7.10").unwrap();
        assert_eq!(pack(tmp.path()), owned(&[("net.minecraft", "1.7.10", true)]));
        // `setIconKey` is not called for the default icon.
        let cfg = std::fs::read_to_string(tmp.path().join("instance.cfg")).unwrap();
        assert!(cfg.contains("name=Plain\n") && !cfg.contains("iconKey"), "{cfg}");
    }
}
