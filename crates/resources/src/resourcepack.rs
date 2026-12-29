//! Port of Prism 12.0.0's pack parsing (`ResourcePack.cpp`, `TexturePack.cpp`,
//! `ShaderPack.cpp` + `DataPackUtils::process/processFolder/processZIP`):
//! resource packs, texture packs and shader packs — folder or zip entries
//! of a pack folder, each classified and described through its metadata.
//!
//! * **resource pack** — `pack.mcmeta` (pack_format + description through
//!   [`process_mcmeta`], M17): `RES-05`;
//! * **texture pack** (pre-1.6) — `pack.txt` as the description, `pack.png`
//!   optional: `RES-06`;
//! * **shader pack** — zip/folder containing a `shaders/` dir: `RES-07`.
//!
//! `processZIP` reads the metadata file wherever it appears in the archive;
//! the C++ stops at the first `pack.mcmeta`/`pack.png` found.

use std::path::Path;

use crate::modfolder::{classify, ResourceKind};

/// What a pack entry parsed to (`ResourcePack`/`TexturePack`/`ShaderPack`
/// all carry the same data).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Pack {
    pub name: String,
    pub kind: ResourceKind,
    /// resource packs: `pack_format`; data packs use the same field
    pub pack_format: Option<i64>,
    /// resource packs: the rendered description; texture packs: `pack.txt`
    pub description: String,
    /// Whether the pack carries a `shaders/` dir (shader packs).
    pub has_shaders: bool,
}

/// `DataPackUtils::process` (BasicInfoOnly): classify + describe one pack
/// entry (folder or zip).
pub fn process(path: &Path) -> Pack {
    let mut pack = Pack {
        name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        kind: classify(path),
        ..Default::default()
    };
    match pack.kind {
        ResourceKind::Folder => process_folder(path, &mut pack),
        ResourceKind::ZipFile => process_zip(path, &mut pack),
        _ => {}
    }
    pack
}

/// `processFolder` — a folder pack: `pack.mcmeta` (resource), `pack.txt`
/// (texture), `shaders/` dir (shader).
fn process_folder(dir: &Path, pack: &mut Pack) {
    if dir.join("shaders").is_dir() {
        pack.has_shaders = true;
    }
    // resource pack: pack.mcmeta is required for the description
    if let Ok(mcmeta) = std::fs::read(dir.join("pack.mcmeta"))
        && let Some(meta) = crate::process_mcmeta(&mcmeta)
    {
        pack.pack_format = Some(meta.pack_format);
        pack.description = meta.description;
    }
    // texture pack: pack.txt is the description
    if pack.description.is_empty()
        && let Ok(txt) = std::fs::read_to_string(dir.join("pack.txt"))
    {
        pack.description = txt.trim().to_owned();
    }
}

/// `processZIP` (BasicInfoOnly) — a zip pack: the first `pack.mcmeta` /
/// `pack.txt` / `shaders/` entry anywhere in the archive wins.
fn process_zip(path: &Path, pack: &mut Pack) {
    let Ok(file) = std::fs::File::open(path) else { return };
    let Ok(mut zip) = zip::ZipArchive::new(std::io::BufReader::new(file)) else { return };
    let mut meta_parsed = false;
    let mut txt_parsed = false;
    let mut shaders_parsed = false;
    for i in 0..zip.len() {
        let Ok(mut entry) = zip.by_index(i) else { continue };
        let name = entry.name().to_owned();
        if !meta_parsed && name == "pack.mcmeta" {
            meta_parsed = true;
            let mut data = Vec::with_capacity(entry.size() as usize);
            if std::io::Read::read_to_end(&mut entry, &mut data).is_ok()
                && let Some(meta) = crate::process_mcmeta(&data)
            {
                pack.pack_format = Some(meta.pack_format);
                pack.description = meta.description;
            }
        } else if !txt_parsed && name == "pack.txt" {
            txt_parsed = true;
            let mut data = String::new();
            if std::io::Read::read_to_string(&mut entry, &mut data).is_ok() && pack.description.is_empty() {
                pack.description = data.trim().to_owned();
            }
        } else if !shaders_parsed && (name.starts_with("shaders/") || name.to_lowercase().contains("/shaders/")) {
            shaders_parsed = true;
            pack.has_shaders = true;
        }
    }
}

/// `TexturePackUtils::validate` / `process(BasicInfoOnly)` (port of
/// `minecraft/mod/tasks/LocalTexturePackParseTask.cpp`): a pre-1.6 texture
/// pack is a folder or zip with a `pack.txt`, which is its description
/// (`processPackTXT`: the whole file, untrimmed). `None` when it is not one
/// (`TexturePack::valid`: no description was read). `pack.png` is only read at
/// `ProcessingLevel::Full`, for the icon; it is not needed here.
pub fn texture_pack(path: &Path) -> Option<String> {
    match classify(path) {
        ResourceKind::Folder => {
            let txt = path.join("pack.txt");
            // processFolder: pack.txt must be a file
            txt.is_file().then(|| std::fs::read(&txt).ok()).flatten().map(|d| String::from_utf8_lossy(&d).into_owned())
        }
        ResourceKind::ZipFile => {
            // processZIP: the first entry named exactly `pack.txt`
            let file = std::fs::File::open(path).ok()?;
            let mut zip = zip::ZipArchive::new(std::io::BufReader::new(file)).ok()?;
            let mut entry = zip.by_name("pack.txt").ok()?;
            let mut data = Vec::new();
            std::io::Read::read_to_end(&mut entry, &mut data).ok()?;
            Some(String::from_utf8_lossy(&data).into_owned())
        }
        _ => None,
    }
}

/// The `pack.png` of a resource, texture or data pack (`processPackPNG`,
/// read at `ProcessingLevel::Full` for the icon of the pack lists): the file at
/// the root of the folder or the first entry named exactly `pack.png` in the
/// zip. `None` when there is none; whether it is a valid image is up to the caller.
pub fn pack_png(path: &Path) -> Option<Vec<u8>> {
    match classify(path) {
        ResourceKind::Folder => {
            let png = path.join("pack.png");
            png.is_file().then(|| std::fs::read(&png).ok()).flatten()
        }
        ResourceKind::ZipFile => {
            let file = std::fs::File::open(path).ok()?;
            let mut zip = zip::ZipArchive::new(std::io::BufReader::new(file)).ok()?;
            let mut entry = zip.by_name("pack.png").ok()?;
            let mut data = Vec::new();
            std::io::Read::read_to_end(&mut entry, &mut data).ok()?;
            Some(data)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resources() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/prism-src/Resources")
    }

    #[test]
    fn parse_zip_resource_pack() {
        // Port of ResourcePackParseTest::test_parseZIP.
        let pack = process(&resources().join("test_resource_pack_idk.zip"));
        assert_eq!(pack.pack_format, Some(3));
        assert_eq!(
            pack.description,
            "um dois, feijão com arroz, três quatro, feijão no prato, cinco seis, café inglês, sete oito, comer biscoito, nove dez comer pastéis!!"
        );
        assert_eq!(pack.kind, ResourceKind::ZipFile);
    }

    #[test]
    fn parse_folder_resource_pack() {
        // Port of ResourcePackParseTest::test_parseFolder.
        let pack = process(&resources().join("test_folder"));
        assert_eq!(pack.pack_format, Some(1));
        assert_eq!(pack.description, "Some resource pack maybe");
    }

    #[test]
    fn parse_folder2_resource_pack() {
        // Port of ResourcePackParseTest::test_parseFolder2 — valid without
        // an assets dir (https://minecraft.wiki/w/Resource_pack).
        let pack = process(&resources().join("another_test_folder"));
        assert_eq!(pack.pack_format, Some(6));
        assert_eq!(
            pack.description,
            "o quartel pegou fogo, policia deu sinal, acode acode acode a bandeira nacional"
        );
    }

    fn texture_dir() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/prism-src/TexturePackParse")
    }

    #[test]
    fn texture_pack_zip() {
        // Port of TexturePackParseTest::test_parseZIP.
        assert_eq!(texture_pack(&texture_dir().join("test_texture_pack_idk.zip")).as_deref(), Some("joe biden, wake up"));
    }

    #[test]
    fn texture_pack_folder() {
        // Port of TexturePackParseTest::test_parseFolder.
        assert_eq!(texture_pack(&texture_dir().join("test_texturefolder")).as_deref(), Some("Some texture pack surely"));
    }

    #[test]
    fn texture_pack_folder2() {
        // Port of TexturePackParseTest::test_parseFolder2: the description is
        // the whole file, line breaks included.
        assert_eq!(texture_pack(&texture_dir().join("another_test_texturefolder")).as_deref(), Some("quieres\nfor real"));
    }

    #[test]
    fn not_a_texture_pack() {
        // No pack.txt: TexturePack::valid() is false.
        assert_eq!(texture_pack(&resources().join("test_resource_pack_idk.zip")), None);
        assert_eq!(texture_pack(&resources().join("test_folder")), None);
    }

    #[test]
    fn texture_packs() {
        // TexturePackParse_test's fixtures: pack.txt as the description.
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/prism-src");
        let zip = dir.join("TexturePackParse/test_texture_pack_idk.zip");
        let zip_pack = process(&zip);
        assert!(!zip_pack.description.is_empty(), "pack.txt not parsed from zip");
        let folder = dir.join("TexturePackParse/test_texturefolder");
        let folder_pack = process(&folder);
        assert!(!folder_pack.description.is_empty(), "pack.txt not parsed from folder");
    }

    #[test]
    fn shader_packs() {
        // Port of ShaderPackParse_test: shaderpack1.zip and the shaderpack2
        // folder are VALID (shaders/ dir present); shaderpack3.zip is the
        // negative case (no shaders/ → INVALID → has_shaders false).
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/prism-src");
        let zip1 = process(&dir.join("ShaderPackParse/shaderpack1.zip"));
        assert!(zip1.has_shaders, "shaderpack1.zip should carry shaders/");
        let folder = process(&dir.join("ShaderPackParse/shaderpack2"));
        assert!(folder.has_shaders, "shaderpack2 folder should carry shaders/");
        let zip3 = process(&dir.join("ShaderPackParse/shaderpack3.zip"));
        assert!(!zip3.has_shaders, "shaderpack3.zip is the negative case");
    }
}