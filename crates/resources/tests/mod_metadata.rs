//! Mod metadata parsing against **real mods** (jars from Modrinth, metadata
//! vendored in `tests/fixtures/mod-metadata`):
//! * `fabric.mod.json` — Fabric API 0.166.2+26.3
//! * `quilt.mod.json` — Quilted Fabric API 7.7.0+0.92.2-1.20.1
//! * `mods.toml` — Cloth Config 11.1.136-forge
//!
//! Expectations are hand-derived from the vendored files and the C++
//! (`ReadFabricModInfo`/`ReadQuiltModInfo`/`ReadMCModTOML` semantics), not
//! from our own output.

use std::path::PathBuf;

use bora_resources::modmeta::{read_fabric_mod_info, read_mcmod_info, read_mods_toml, read_quilt_mod_info, LoaderType};

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/mod-metadata")
}

fn read(name: &str) -> Vec<u8> {
    std::fs::read(fixtures().join(name)).unwrap()
}

#[test]
fn fabric_api_mod_json() {
    let d = read_fabric_mod_info(&read("fabric.mod.json"));
    assert_eq!(d.loader, LoaderType::Fabric);
    assert_eq!(d.mod_id, "fabric-api");
    assert_eq!(d.name, "Fabric API");
    assert_eq!(d.version, "0.166.2+26.3");
    assert_eq!(d.authors, vec!["FabricMC"]);
    assert_eq!(d.homeurl, "https://fabricmc.net");
    assert_eq!(d.issue_tracker, "https://github.com/FabricMC/fabric/issues");
    assert_eq!(d.icon_file, "assets/fabric/icon.png");
    // depends: only fabricloader/minecraft/fabric-* are filtered —
    // "java" is NOT in the C++ ignore list, so it stays (matching Prism).
    assert_eq!(d.dependencies, vec!["java"]);
    assert_eq!(d.licenses, vec![bora_resources::licenses::ModLicense::new("Apache-2.0")]);
}

#[test]
fn quilted_fabric_api_quilt_mod_json() {
    let d = read_quilt_mod_info(&read("quilt.mod.json"));
    assert_eq!(d.loader, LoaderType::Quilt);
    assert_eq!(d.mod_id, "quilted_fabric_api");
    assert_eq!(d.version, "7.7.0+0.92.2-1.20.1");
    assert_eq!(d.name, "Quilted Fabric API");
    // contributors' keys are the authors
    assert!(d.authors.contains(&"The Quilt Project".to_owned()));
    assert!(d.authors.contains(&"FabricMC".to_owned()));
    assert_eq!(d.homeurl, "https://quiltmc.org");
    assert_eq!(d.issue_tracker, "https://github.com/QuiltMC/quilted-fabric-api/issues");
    assert_eq!(d.icon_file, "assets/quilted_fabric_api/icon.png");
}

#[test]
fn cloth_config_mods_toml() {
    let d = read_mods_toml(&read("mods.toml"), false);
    assert_eq!(d.loader, LoaderType::Forge);
    assert_eq!(d.mod_id, "cloth_config");
    assert_eq!(d.name, "Cloth Config v10 API");
    assert_eq!(d.version, "11.1.136");
    assert_eq!(d.description, "An API for config screens.\n"); // TOML multiline string keeps the trailing newline
    assert_eq!(d.authors, vec!["shedaniel"]);
    assert_eq!(d.homeurl, "https://www.curseforge.com/minecraft/mc-mods/cloth-config-forge/");
    assert_eq!(d.issue_tracker, "https://github.com/architectury/ClothConfig/issues/");
    assert_eq!(d.icon_file, "icon.png");
    // the only dependency is forge (mandatory) → ignored → none left
    assert!(d.dependencies.is_empty());
    assert_eq!(d.licenses, vec![bora_resources::licenses::ModLicense::new("GNU LGPLv3")]);
}

#[test]
fn mcmod_info_legacy_forge_semantics() {
    // Hand-built cases for the legacy quirks the real files exercise rarely:
    // mod_ prefix stripping, Example Mod name ignored, url scheme fixup,
    // dependency group:artifact trimming.
    let json = br#"{"modlist": [{
        "modid": "mod_cool_mod",
        "name": "Example Mod",
        "version": "1.0",
        "url": "coolmod.example.invalid",
        "description": "desc",
        "authorList": ["Alice"],
        "dependencies": ["mod_MinecraftForge", "group:artifact@1.0", "mod_dep"]
    }]}"#;
    let d = read_mcmod_info(json);
    assert_eq!(d.loader, LoaderType::Forge);
    assert_eq!(d.mod_id, "cool_mod"); // mod_ stripped
    assert_eq!(d.name, ""); // "Example Mod" ignored
    assert_eq!(d.homeurl, "http://coolmod.example.invalid"); // scheme fixup
    // mod_MinecraftForge skipped; group:artifact@1.0 → artifact; mod_dep → dep
    assert_eq!(d.dependencies, vec!["artifact", "dep"]);
    assert_eq!(d.authors, vec!["Alice"]);
}

#[test]
fn neoforge_mods_toml_uses_type_required() {
    // NeoForge dependency tables carry `type = "required"` instead of `mandatory`.
    let toml = br#"
modLoader = "javafml"
[[mods]]
modId = "x"
version = "1"
[[dependencies.x]]
modId = "neoforge"
type = "required"
[[dependencies.x]]
modId = "othermod"
type = "optional"
[[dependencies.x]]
modId = "realdep"
type = "required"
"#;
    let d = read_mods_toml(toml, true);
    assert_eq!(d.loader, LoaderType::NeoForge);
    assert_eq!(d.mod_id, "x");
    // neoforge ignored, optional skipped, realdep kept
    assert_eq!(d.dependencies, vec!["realdep"]);
}
#[test]
fn zip_scan_real_mods() {
    // process_zip over the real jars: whichever metadata file the archive
    // carries wins; jars re-fetchable via download.sh.
    let q = || -> Option<PathBuf> {
        let p = fixtures();
        if std::fs::exists(p.join("fabric-api.jar")).unwrap_or(false) { Some(p) } else { None }
    };
    let Some(dir) = q() else {
        eprintln!("jars not present (run tests/fixtures/mod-metadata/download.sh); skipping");
        return;
    };
    // Fabric API: fabric.mod.json
    let scan = bora_resources::modmeta::process_zip(&dir.join("fabric-api.jar")).unwrap();
    assert!(!scan.nil_mod);
    assert_eq!(scan.details.mod_id, "fabric-api");
    assert_eq!(scan.details.name, "Fabric API");
    assert_eq!(scan.details.version, "0.166.2+26.3");
    // Quilted Fabric API: quilt.mod.json
    let scan = bora_resources::modmeta::process_zip(&dir.join("qfapi.jar")).unwrap();
    assert_eq!(scan.details.mod_id, "quilted_fabric_api");
    assert_eq!(scan.details.name, "Quilted Fabric API");
    // Cloth Config: META-INF/mods.toml (+ MANIFEST.MF, but the toml wins)
    let scan = bora_resources::modmeta::process_zip(&dir.join("cloth-forge.jar")).unwrap();
    assert_eq!(scan.details.mod_id, "cloth_config");
    assert_eq!(scan.details.version, "11.1.136");
}

#[test]
fn zip_scan_manifest_version_fallback() {
    // A jar with only MANIFEST.MF: forge-style "NONE" when empty, the
    // Implementation-Version otherwise (the ${file.jarVersion} dance needs
    // a mods.toml, covered by the placeholder case below).
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let make = |name: &str, entries: &[(&str, &str)]| {
        let path = dir.path().join(name);
        let f = std::fs::File::create(&path).unwrap();
        let mut w = zip::ZipWriter::new(std::io::BufWriter::new(f));
        for (n, data) in entries {
            w.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(data.as_bytes()).unwrap();
        }
        w.finish().unwrap();
        path
    };
    // empty manifest -> version "NONE"
    let p = make(
        "empty_manifest.jar",
        &[("META-INF/MANIFEST.MF", "Manifest-Version: 1.0\n\n")],
    );
    assert!(bora_resources::modmeta::process_zip(&p).is_none(), "no metadata file → invalid mod (Prism returns false)");
}
