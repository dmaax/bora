//! Port of `ModMinecraftJar` + `MMCZip::createModdedJar` (Prism 12.0.0):
//! building the jar-modded `<game>/bin/minecraft.jar` for legacy instances.
//!
//! The merge semantics that matter for compatibility:
//! * jar mods are processed in **reverse** component order, so later
//!   components' files take precedence;
//! * a file already added by an earlier merge is skipped (`addedFiles`);
//! * the source `minecraft.jar` is merged last with every `META-INF` entry
//!   filtered out (signatures would break the modified classes);
//! * mods whose file name ends in `.disabled` are skipped entirely.
//!
//! The result is a rebuild artifact (recreated on every launch, removed again
//! when the game exits — `ModMinecraftJar::finalize`), so the jar's bytes do
//! not need to match Prism's; the entry names and contents do.

use std::collections::HashSet;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

use zip::read::ZipArchive;
use zip::write::{SimpleFileOptions, ZipWriter};
use zip::CompressionMethod;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModKind {
    ZipFile,
    SingleFile,
    Folder,
    /// Missing file, or an otherwise unsupported mod type (`.litemod`): Prism's
    /// `createModdedJar` fails the launch for these.
    Unknown,
}

/// `Resource::parseFile` type detection plus `Mod::Mod`'s enabled check.
fn mod_kind(path: &Path) -> (ModKind, bool) {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_owned();
    // `Mod::Mod`: `file.suffix() != "disabled"`.
    let enabled = path.extension().map(|e| e != "disabled").unwrap_or(true);
    if path.is_dir() {
        return (ModKind::Folder, enabled);
    }
    if !path.is_file() {
        return (ModKind::Unknown, enabled);
    }
    // `parseFile` chops a `.disabled` suffix before looking at the extension.
    let base = name.strip_suffix(".disabled").unwrap_or(&name);
    let kind = if base.ends_with(".zip") || base.ends_with(".jar") || base.ends_with(".nilmod") {
        ModKind::ZipFile
    } else if base.ends_with(".litemod") {
        ModKind::Unknown // ResourceType::LITEMOD has no jar-mod support
    } else {
        ModKind::SingleFile
    };
    (kind, enabled)
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn write_entry(writer: &mut ZipWriter<BufWriter<std::fs::File>>, name: &str, data: &[u8], method: CompressionMethod) -> Result<(), String> {
    let r = writer
        .start_file(name, SimpleFileOptions::default().compression_method(method))
        .and_then(|_| writer.write_all(data).map_err(zip::result::ZipError::from));
    r.map_err(|e| format!("Error writing data to archive: {e}"))
}

/// `MMCZip::mergeZipFiles`: copy every entry of `zip_path` into `writer`,
/// skipping filtered names and names already present in `added` (which is
/// updated as entries are taken).
fn merge_zip(
    writer: &mut ZipWriter<BufWriter<std::fs::File>>,
    zip_path: &Path,
    added: &mut HashSet<String>,
    filter: Option<fn(&str) -> bool>,
) -> Result<(), String> {
    let file = std::fs::File::open(zip_path)
        .map_err(|e| format!("Failed to open archive file {}: {e}", zip_path.display()))?;
    let mut zip = ZipArchive::new(BufReader::new(file))
        .map_err(|e| format!("Failed to open archive file {}: {e}", zip_path.display()))?;
    for i in 0..zip.len() {
        let mut entry = zip
            .by_index(i)
            .map_err(|e| format!("Failed reading entry {i} of {}: {e}", zip_path.display()))?;
        let name = entry.name().to_owned();
        if filter.is_some_and(|f| !f(&name)) || added.contains(&name) {
            continue;
        }
        added.insert(name.clone());
        let options = SimpleFileOptions::default().compression_method(entry.compression());
        if entry.is_dir() {
            writer.add_directory(name, options).map_err(|e| format!("Failed to write header: {e}"))?;
        } else {
            let mut data = Vec::with_capacity(entry.size() as usize);
            entry.read_to_end(&mut data).map_err(|e| format!("Failed reading data block: {e}"))?;
            write_entry(writer, &name, &data, entry.compression())?;
        }
    }
    Ok(())
}

/// `collectFileListRecursively` + `compressDirFiles`: every file under `dir`,
/// stored relative to the folder's parent (so the folder itself becomes the
/// top-level prefix inside the jar).
fn add_folder(writer: &mut ZipWriter<BufWriter<std::fs::File>>, dir: &Path, written: &mut HashSet<String>) -> Result<(), String> {
    let parent = dir.parent().unwrap_or(Path::new("."));
    let mut files = Vec::new();
    collect_files(dir, &mut files)?;
    for f in files {
        let rel = f.strip_prefix(parent).unwrap_or(&f).to_string_lossy().replace('\\', "/");
        // Prism does not update its `addedFiles` set here (it compares absolute
        // host paths against jar entry names, which never match) — see the
        // "FIXME: buggy" in MMCZip.cpp. We keep the entries unique because a
        // jar with duplicate names would fail to load where Prism's build
        // merely shadows entries.
        if !written.insert(rel.clone()) {
            continue;
        }
        let data = std::fs::read(&f).map_err(|e| format!("Could not read file {}: {e}", f.display()))?;
        write_entry(writer, &rel, &data, CompressionMethod::Deflated)?;
    }
    Ok(())
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    if !dir.is_dir() {
        return Err(format!("Directory does not exist: {}", dir.display()));
    }
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| e.to_string())?
        .map(|e| e.map(|e| e.path()))
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    entries.sort();
    for p in entries {
        if p.is_dir() {
            collect_files(&p, out)?;
        } else {
            out.push(p);
        }
    }
    Ok(())
}

/// `MMCZip::createModdedJar`. On any failure the target jar is deleted again.
pub fn create_modded_jar(source_jar: &Path, target_jar: &Path, mods: &[PathBuf]) -> Result<(), String> {
    let file = match std::fs::File::create(target_jar) {
        Ok(f) => f,
        Err(e) => {
            let _ = std::fs::remove_file(target_jar);
            return Err(format!("Could not open minecraft.jar for modding: {e}"));
        }
    };
    let mut writer = ZipWriter::new(BufWriter::new(file));
    // Names already written to the target (Prism's `addedFiles`, plus the
    // folder case, which Prism does not track).
    let mut added: HashSet<String> = HashSet::new();

    // Modify the jar in reverse component order to respect loading order.
    let mut result = Ok(());
    for m in mods.iter().rev() {
        let (kind, enabled) = mod_kind(m);
        if !enabled {
            continue;
        }
        let name = file_name(m);
        result = match kind {
            ModKind::ZipFile => merge_zip(&mut writer, m, &mut added, None).map_err(|e| format!("Failed to add {name} to the jar: {e}")),
            ModKind::SingleFile => std::fs::read(m)
                .map_err(|e| format!("Failed to add {name} to the jar: {e}"))
                .and_then(|data| {
                    write_entry(&mut writer, &name, &data, CompressionMethod::Deflated)
                        .map_err(|e| format!("Failed to add {name} to the jar: {e}"))?;
                    added.insert(name.clone());
                    Ok(())
                }),
            ModKind::Folder => add_folder(&mut writer, m, &mut added).map_err(|e| format!("Failed to add {name} to the jar: {e}")),
            ModKind::Unknown => Err(format!("Failed to add unknown mod type {name} to the jar.")),
        };
        if result.is_err() {
            break;
        }
    }

    // Insert the original minecraft.jar contents, minus META-INF (signatures).
    if result.is_ok() {
        result = merge_zip(&mut writer, source_jar, &mut added, Some(|key: &str| !key.contains("META-INF")))
            .map_err(|e| format!("Failed to insert minecraft.jar contents: {e}"));
    }

    match result.and_then(|_| writer.finish().map_err(|e| format!("Failed to finalize minecraft.jar: {e}"))) {
        Ok(_) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(target_jar);
            Err(e)
        }
    }
}

/// `ModMinecraftJar::executeTask`. `bin_root` is the game dir's `bin/`; the
/// target is `bin/minecraft.jar`. With no jar mods this is a no-op (Prism
/// returns before even creating the bin folder).
pub fn mod_minecraft_jar(source_jar: &Path, bin_root: &Path, jar_mods: &[PathBuf]) -> Result<(), String> {
    if jar_mods.is_empty() {
        return Ok(());
    }
    std::fs::create_dir_all(bin_root).map_err(|_| "Couldn't create the bin folder for Minecraft.jar".to_owned())?;
    let target = bin_root.join("minecraft.jar");
    if target.exists() && std::fs::remove_file(&target).is_err() {
        return Err(format!("Couldn't remove stale jar file: {}", target.display()));
    }
    create_modded_jar(source_jar, &target, jar_mods).map_err(|e| format!("Failed to create the custom Minecraft jar file: {e}"))
}

/// `ModMinecraftJar::finalize`: remove the modded jar again after the game
/// exits (failures are ignored, like Prism's caller does).
pub fn remove_modded_jar(bin_root: &Path) {
    let _ = std::fs::remove_file(bin_root.join("minecraft.jar"));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join(tag);
        std::fs::create_dir_all(&p).unwrap();
        (d, p)
    }

    fn make_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let f = std::fs::File::create(path).unwrap();
        let mut w = ZipWriter::new(BufWriter::new(f));
        for (name, data) in entries {
            w.start_file(*name, SimpleFileOptions::default()).unwrap();
            w.write_all(data).unwrap();
        }
        w.finish().unwrap();
    }

    fn read_zip(path: &Path) -> Vec<(String, i64, u32)> {
        let mut z = ZipArchive::new(BufReader::new(std::fs::File::open(path).unwrap())).unwrap();
        (0..z.len())
            .map(|i| {
                let e = z.by_index(i).unwrap();
                (e.name().to_owned(), e.size() as i64, e.crc32())
            })
            .collect()
    }

    fn crc32_of(data: &[u8]) -> u32 {
        let mut h = crc32fast::Hasher::new();
        h.update(data);
        h.finalize()
    }

    #[test]
    fn merge_semantics_reverse_order_added_files_and_meta_inf_filter() {
        let (_d, p) = dir("t");
        let source = p.join("client.jar");
        let mod1 = p.join("mod1.jar");
        let mod2 = p.join("mod2.jar");
        make_zip(&source, &[("META-INF/MANIFEST.MF", b"manifest"), ("net/mc/Start.class", b"S0"), ("shared.txt", b"orig")]);
        make_zip(&mod1, &[("net/mc/Start.class", b"S1"), ("mod1.txt", b"one")]);
        make_zip(&mod2, &[("net/mc/Start.class", b"S2"), ("shared.txt", b"mod2")]);
        let target = p.join("bin").join("minecraft.jar");
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        create_modded_jar(&source, &target, &[mod1, mod2]).unwrap();
        let got = read_zip(&target);
        // Reverse order: mod2's entries are written first and win. Source jar:
        // META-INF filtered, everything already taken is skipped.
        assert_eq!(
            got,
            vec![
                ("net/mc/Start.class".into(), 2, crc32_of(b"S2")),
                ("shared.txt".into(), 4, crc32_of(b"mod2")),
                ("mod1.txt".into(), 3, crc32_of(b"one")),
            ]
        );
    }

    #[test]
    fn disabled_mods_are_skipped() {
        let (_d, p) = dir("t");
        let source = p.join("client.jar");
        let mod1 = p.join("mod1.jar.disabled");
        make_zip(&source, &[("a.txt", b"a")]);
        make_zip(&mod1, &[("b.txt", b"b")]);
        let target = p.join("out.jar");
        create_modded_jar(&source, &target, &[mod1]).unwrap();
        assert_eq!(read_zip(&target), vec![("a.txt".into(), 1, crc32_of(b"a"))]);
    }

    #[test]
    fn single_file_and_folder_mods() {
        let (_d, p) = dir("t");
        let source = p.join("client.jar");
        make_zip(&source, &[("a.txt", b"a")]);
        let single = p.join("payload.txt");
        std::fs::write(&single, b"payload").unwrap();
        let folder = p.join("respacks");
        std::fs::create_dir_all(folder.join("sub")).unwrap();
        std::fs::write(folder.join("x.txt"), b"x").unwrap();
        std::fs::write(folder.join("sub").join("y.txt"), b"y").unwrap();
        let target = p.join("out.jar");
        create_modded_jar(&source, &target, &[single, folder]).unwrap();
        let mut got = read_zip(&target);
        got.sort();
        assert_eq!(
            got,
            vec![
                ("a.txt".into(), 1, crc32_of(b"a")),
                ("payload.txt".into(), 7, crc32_of(b"payload")),
                ("respacks/sub/y.txt".into(), 1, crc32_of(b"y")),
                ("respacks/x.txt".into(), 1, crc32_of(b"x")),
            ]
        );
    }

    #[test]
    fn unknown_type_fails_and_cleans_up() {
        let (_d, p) = dir("t");
        let source = p.join("client.jar");
        make_zip(&source, &[("a.txt", b"a")]);
        let unknown = p.join("weird.litemod");
        std::fs::write(&unknown, b"nope").unwrap();
        let target = p.join("out.jar");
        let err = create_modded_jar(&source, &target, &[unknown]).unwrap_err();
        assert_eq!(err, "Failed to add unknown mod type weird.litemod to the jar.");
        assert!(!target.exists(), "failed build must delete the target jar");

        // A missing file is also an unknown type (Resource::parseFile finds
        // neither a dir nor a file).
        let missing = p.join("missing.jar");
        let err = create_modded_jar(&source, &target, &[missing]).unwrap_err();
        assert_eq!(err, "Failed to add unknown mod type missing.jar to the jar.");
    }

    #[test]
    fn stale_jar_is_rebuilt_and_finalize_removes_it() {
        let (_d, p) = dir("t");
        let source = p.join("client.jar");
        make_zip(&source, &[("a.txt", b"a")]);
        let mod1 = p.join("mod1.jar");
        make_zip(&mod1, &[("b.txt", b"b")]);
        let bin = p.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("minecraft.jar"), b"stale").unwrap();
        mod_minecraft_jar(&source, &bin, &[mod1]).unwrap();
        assert_eq!(read_zip(&bin.join("minecraft.jar")).len(), 2);
        remove_modded_jar(&bin);
        assert!(!bin.join("minecraft.jar").exists());
    }

    #[test]
    fn no_jar_mods_is_a_no_op() {
        let (_d, p) = dir("t");
        let source = p.join("client.jar");
        make_zip(&source, &[("a.txt", b"a")]);
        // No bin folder is created at all.
        mod_minecraft_jar(&source, &p.join("bin"), &[]).unwrap();
        assert!(!p.join("bin").exists());
    }
}
