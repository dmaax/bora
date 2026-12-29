//! Modrinth modpack export: port of `modplatform/modrinth/ModrinthPackExportTask.cpp`
//! and the Modrinth half of `ui/dialogs/ExportPackDialog.cpp`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use bora_instance::export::{PackIgnore, ZipContents, collect_files, write_zip};
use bora_instance::pack::PackProfileFile;
use bora_net::Algorithm;
use bora_net::checksum::digest_hex;
use serde_json::{Map, Value, json};

use crate::{Error, packwiz};

/// `ModrinthPackExportTask::PREFIXES`
const PREFIXES: [&str; 5] = ["mods/", "coremods/", "resourcepacks/", "texturepacks/", "shaderpacks/"];
/// `ModrinthPackExportTask::FILE_EXTENSIONS`
const FILE_EXTENSIONS: [&str; 3] = ["jar", "litemod", "zip"];
/// `BuildConfig.MODRINTH_MRPACK_HOSTS`
const MRPACK_HOSTS: [&str; 4] = ["cdn.modrinth.com", "github.com", "raw.githubusercontent.com", "gitlab.com"];

/// What the export dialog asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub name: String,
    pub version: String,
    /// Left out of the index when empty.
    pub summary: String,
    /// "Mark disabled files as optional" (`ExportOptionalFiles`).
    pub optional_files: bool,
}

/// `ResolvedFile`: a file the pack downloads instead of carrying it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub sha1: String,
    pub sha512: String,
    pub url: String,
    pub size: i64,
    /// The metadata says `side = "client"`.
    pub client_only: bool,
}

/// The exclusions of `ExportPackDialog`: those of every export, packwiz
/// metadata, and the `.index` folders of the given resource folders.
pub fn filter(instance_root: &Path, game_root: &Path, folders: &[PathBuf]) -> PackIgnore {
    let mut filter = PackIgnore::new(instance_root, game_root);
    filter.ignore_suffix(".pw.toml");
    for index in folders.iter().map(|f| f.join(".index")).filter(|i| i.exists()) {
        filter.ignore_path(&index);
    }
    filter
}

fn relative(game_root: &Path, file: &Path) -> String {
    let rel = file.strip_prefix(game_root).unwrap_or(file);
    rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")
}

/// `QUrl::host`, enough for `MODRINTH_MRPACK_HOSTS`.
fn host(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = host.rsplit_once(':').filter(|(_, port)| port.chars().all(|c| c.is_ascii_digit())).map_or(host, |(h, _)| h);
    Some(host.to_lowercase())
}

/// `collectHashes`: files resolved from the mods' metadata, and the sha512 of
/// the others to look up, by path in the game folder. Only mods have their
/// metadata read (`loaderModList`); `indexed` = `ModMetadataDisabled` is off.
pub fn hashes(game_root: &Path, files: &[PathBuf], indexed: bool) -> std::io::Result<(BTreeMap<String, Resolved>, BTreeMap<String, String>)> {
    let mods = game_root.join("mods");
    let metadata = if indexed { packwiz::read_all(&mods.join(".index")) } else { Vec::new() };
    let (mut resolved, mut pending) = (BTreeMap::new(), BTreeMap::new());
    for file in files {
        let rel = relative(game_root, file);
        // require sensible file types
        if !PREFIXES.iter().any(|p| rel.starts_with(p)) {
            continue;
        }
        if !FILE_EXTENSIONS.iter().any(|e| rel.ends_with(&format!(".{e}")) || rel.ends_with(&format!(".{e}.disabled"))) {
            continue;
        }
        // Prism warns and goes on.
        let Ok(data) = std::fs::read(file) else { continue };
        let sha512 = digest_hex(Algorithm::Sha512, &data);
        let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let effective = name.strip_suffix(".disabled").unwrap_or(&name);
        let known = metadata.iter().find(|m| file.parent() == Some(mods.as_path()) && m.file_name == effective);
        if let Some(m) = known.filter(|m| host(&m.url).is_some_and(|h| MRPACK_HOSTS.contains(&h.as_str()))) {
            let sha1 = digest_hex(Algorithm::Sha1, &data);
            resolved.insert(rel, Resolved { sha1, sha512, url: m.url.clone(), size: data.len() as i64, client_only: m.side == "client" });
            continue;
        }
        pending.insert(rel, sha512);
    }
    Ok((resolved, pending))
}

/// `parseApiResponse` for the answer of `POST /version_files`.
pub fn parse_lookup(found: &Map<String, Value>, pending: &BTreeMap<String, String>, resolved: &mut BTreeMap<String, Resolved>) {
    for (rel, sha512) in pending {
        let Some(version) = found.get(sha512).and_then(Value::as_object).filter(|o| !o.is_empty()) else { continue };
        let files = version.get("files").and_then(Value::as_array).into_iter().flatten();
        let Some(file) = files.into_iter().find(|f| f.pointer("/hashes/sha512").and_then(Value::as_str) == Some(sha512)) else { continue };
        let text = |pointer: &str| file.pointer(pointer).and_then(Value::as_str).unwrap_or_default().to_owned();
        resolved.insert(
            rel.clone(),
            Resolved { sha1: text("/hashes/sha1"), sha512: sha512.clone(), url: text("/url"), size: file.get("size").and_then(Value::as_i64).unwrap_or(0), client_only: false },
        );
    }
}

/// `generateIndex`: `modrinth.index.json`, written like `QJsonDocument::Compact`.
pub fn index(options: &Options, pack: &PackProfileFile, resolved: &BTreeMap<String, Resolved>) -> String {
    let mut out = json!({ "formatVersion": 1, "game": "minecraft", "name": options.name, "versionId": options.version });
    if !options.summary.is_empty() {
        out["summary"] = json!(options.summary);
    }
    let mut dependencies = Map::new();
    for (uid, key) in [
        ("net.minecraft", "minecraft"),
        ("org.quiltmc.quilt-loader", "quilt-loader"),
        ("net.fabricmc.fabric-loader", "fabric-loader"),
        ("net.minecraftforge", "forge"),
        ("net.neoforged", "neoforge"),
    ] {
        // `getComponent` does not look at whether it is disabled.
        if let Some(c) = pack.components.iter().find(|c| c.uid == uid) {
            dependencies.insert(key.to_owned(), json!(c.version));
        }
    }
    out["dependencies"] = Value::Object(dependencies);
    let files = resolved.iter().map(|(path, file)| {
        // detect disabled mod
        let (path, mut env) = match path.strip_suffix(".disabled").filter(|p| options.optional_files && !p.ends_with('/')) {
            Some(enabled) => (enabled, json!({ "client": "optional", "server": "optional" })),
            None => (path.as_str(), json!({ "client": "required", "server": "required" })),
        };
        // if a mrpack mod is marked as server-only it will not install on the client
        if file.client_only {
            env["server"] = json!("unsupported");
        }
        json!({
            "env": env,
            "path": path,
            "downloads": [file.url],
            "hashes": { "sha1": file.sha1, "sha512": file.sha512 },
            "fileSize": file.size,
        })
    });
    out["files"] = Value::Array(files.collect());
    bora_qtjson::to_compact(&out)
}

/// The whole export into `output` (`executeTask` … `buildZip`). Files the
/// metadata does not resolve are looked up on Modrinth by hash; the rest go
/// into `overrides/`. `progress` gets the files added and their total.
#[allow(clippy::too_many_arguments)]
pub async fn export(
    api: &crate::Modrinth,
    options: &Options,
    game_root: &Path,
    pack: &PackProfileFile,
    filter: &PackIgnore,
    indexed: bool,
    output: &Path,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<(), Error> {
    let files = collect_files(game_root, &|f| filter.excludes(f)).map_err(|e| Error::Pack(format!("Could not search for files: {e}")))?;
    let (mut resolved, pending) = hashes(game_root, &files, indexed)?;
    if !pending.is_empty() {
        let found = api.post("/version_files", json!({ "hashes": pending.values().collect::<Vec<_>>(), "algorithm": "sha512" })).await?;
        parse_lookup(&found, &pending, &mut resolved);
    }
    let contents = ZipContents {
        base: game_root,
        files: &files,
        prefix: "overrides/",
        extra: vec![("modrinth.index.json".into(), index(options, pack, &resolved).into_bytes())],
        exclude: resolved.keys().cloned().collect(),
    };
    Ok(write_zip(output, &contents, progress)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mrpack;

    fn pack() -> PackProfileFile {
        PackProfileFile::parse(
            br#"{"components":[{"uid":"net.minecraft","version":"1.21.4","important":true},{"uid":"net.fabricmc.intermediary","version":"1.21.4"},{"uid":"net.fabricmc.fabric-loader","version":"0.16.10"}],"formatVersion":1}"#,
        )
        .unwrap()
    }

    fn options() -> Options {
        Options { name: "Pack".into(), version: "1.0.0".into(), summary: String::new(), optional_files: true }
    }

    const META: &str = r#"name = "Mod Menu"
filename = "modmenu.jar"
side = "client"

[download]
url = "https://cdn.modrinth.com/data/mOgUt4GM/versions/x/modmenu.jar"
hash-format = "sha512"
hash = "abc"

[update.modrinth]
mod-id = "mOgUt4GM"
version = "x"
"#;

    /// An instance with a mod known from metadata (disabled), one from elsewhere,
    /// one unknown, a config file, logs and `.packignore`.
    fn instance(dir: &Path) -> (PathBuf, PathBuf) {
        let root = dir.join("inst");
        let game = root.join("minecraft");
        for (path, data) in [
            ("mods/modmenu.jar.disabled", "menu"),
            ("mods/.index/modmenu.pw.toml", META),
            ("mods/other.jar", "other"),
            ("mods/cf.jar", "cf"),
            ("mods/.index/cf.pw.toml", &META.replace("modmenu.jar", "cf.jar").replace("https://cdn.modrinth.com/data/mOgUt4GM/versions/x/", "https://edge.forgecdn.net/")),
            ("config/a.txt", "a"),
            ("logs/latest.log", "log"),
            ("saves/w/level.dat", "w"),
            ("options.txt", "o"),
        ] {
            std::fs::create_dir_all(game.join(path).parent().unwrap()).unwrap();
            std::fs::write(game.join(path), data).unwrap();
        }
        std::fs::write(root.join(".packignore"), "minecraft/saves\n").unwrap();
        (root, game)
    }

    #[test]
    fn hosts() {
        assert_eq!(host("https://cdn.modrinth.com/data/x").as_deref(), Some("cdn.modrinth.com"));
        assert_eq!(host("https://u:p@GitHub.com:443/x").as_deref(), Some("github.com"));
        assert_eq!(host("cdn.modrinth.com/x"), None);
    }

    #[test]
    fn files_are_resolved_from_metadata_or_looked_up() {
        let dir = tempfile::tempdir().unwrap();
        let (root, game) = instance(dir.path());
        let filter = filter(&root, &game, &[game.join("mods")]);
        let files = collect_files(&game, &|f| filter.excludes(f)).unwrap();
        let rel: Vec<String> = files.iter().map(|f| relative(&game, f)).collect();
        // Folders first, `QDir` order; no logs, no metadata, no `.packignore`d world.
        assert_eq!(rel, ["config/a.txt", "mods/cf.jar", "mods/modmenu.jar.disabled", "mods/other.jar", "options.txt"]);
        let (resolved, pending) = hashes(&game, &files, true).unwrap();
        assert_eq!(resolved.keys().collect::<Vec<_>>(), ["mods/modmenu.jar.disabled"]);
        let menu = &resolved["mods/modmenu.jar.disabled"];
        assert_eq!((menu.size, menu.client_only, menu.sha1.as_str()), (4, true, digest_hex(Algorithm::Sha1, b"menu").as_str()));
        // CurseForge's host is not allowed in a Modrinth pack.
        assert_eq!(pending.keys().collect::<Vec<_>>(), ["mods/cf.jar", "mods/other.jar"]);
        // Without metadata, everything is looked up.
        assert_eq!(hashes(&game, &files, false).unwrap().1.len(), 3);
    }

    #[test]
    fn index_follows_prism() {
        let mut resolved = BTreeMap::new();
        let file = |client_only| Resolved { sha1: "s1".into(), sha512: "s5".into(), url: "https://cdn.modrinth.com/a.jar".into(), size: 3, client_only };
        resolved.insert("mods/a.jar.disabled".to_owned(), file(true));
        resolved.insert("mods/b.jar".to_owned(), file(false));
        let text = index(&Options { summary: "Hi".into(), ..options() }, &pack(), &resolved);
        // Keys sorted as in a `QJsonObject`, compact.
        assert_eq!(
            text,
            concat!(
                r#"{"dependencies":{"fabric-loader":"0.16.10","minecraft":"1.21.4"},"files":["#,
                r#"{"downloads":["https://cdn.modrinth.com/a.jar"],"env":{"client":"optional","server":"unsupported"},"fileSize":3,"hashes":{"sha1":"s1","sha512":"s5"},"path":"mods/a.jar"},"#,
                r#"{"downloads":["https://cdn.modrinth.com/a.jar"],"env":{"client":"required","server":"required"},"fileSize":3,"hashes":{"sha1":"s1","sha512":"s5"},"path":"mods/b.jar"}"#,
                r#"],"formatVersion":1,"game":"minecraft","name":"Pack","summary":"Hi","versionId":"1.0.0"}"#
            )
        );
        // Not optional: the path keeps `.disabled`; no summary when empty.
        let text = index(&Options { optional_files: false, ..options() }, &pack(), &resolved);
        assert!(text.contains(r#""env":{"client":"required","server":"unsupported"},"fileSize":3,"hashes":{"sha1":"s1","sha512":"s5"},"path":"mods/a.jar.disabled""#));
        assert!(!text.contains("summary"));
    }

    #[test]
    fn lookup_takes_the_file_with_the_hash() {
        let pending: BTreeMap<String, String> = [("mods/a.jar".to_owned(), "h1".to_owned()), ("mods/b.jar".to_owned(), "h2".to_owned())].into();
        let found = json!({
            "h1": { "files": [
                { "hashes": { "sha512": "other", "sha1": "x" }, "url": "https://cdn.modrinth.com/other.jar", "size": 1 },
                { "hashes": { "sha512": "h1", "sha1": "s1" }, "url": "https://cdn.modrinth.com/a.jar", "size": 7 },
            ] },
        });
        let mut resolved = BTreeMap::new();
        parse_lookup(found.as_object().unwrap(), &pending, &mut resolved);
        assert_eq!(resolved.len(), 1);
        assert_eq!(resolved["mods/a.jar"], Resolved { sha1: "s1".into(), sha512: "h1".into(), url: "https://cdn.modrinth.com/a.jar".into(), size: 7, client_only: false });
    }

    /// Export, then read it back with our importer (`mrpack::parse` and the
    /// extraction of `overrides/`).
    #[test]
    fn round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let (root, game) = instance(dir.path());
        let filter = filter(&root, &game, &[game.join("mods")]);
        let files = collect_files(&game, &|f| filter.excludes(f)).unwrap();
        let (mut resolved, pending) = hashes(&game, &files, true).unwrap();
        let other = &pending["mods/other.jar"];
        let found = json!({ other: { "files": [{ "hashes": { "sha512": other, "sha1": "s1" }, "url": "https://cdn.modrinth.com/other.jar", "size": 5 }] } });
        parse_lookup(found.as_object().unwrap(), &pending, &mut resolved);
        let output = dir.path().join("out.mrpack");
        let contents = ZipContents {
            base: &game,
            files: &files,
            prefix: "overrides/",
            extra: vec![("modrinth.index.json".into(), index(&options(), &pack(), &resolved).into_bytes())],
            exclude: resolved.keys().cloned().collect(),
        };
        write_zip(&output, &contents, &mut |_, _| {}).unwrap();

        let mut zip = zip::ZipArchive::new(std::fs::File::open(&output).unwrap()).unwrap();
        let names: Vec<&str> = zip.file_names().collect();
        assert_eq!(names, ["modrinth.index.json", "overrides/config/a.txt", "overrides/mods/cf.jar", "overrides/options.txt"]);
        let mut data = Vec::new();
        std::io::Read::read_to_end(&mut zip.by_name("modrinth.index.json").unwrap(), &mut data).unwrap();
        let parsed = mrpack::parse(&data).unwrap();
        assert_eq!(parsed.minecraft, "1.21.4");
        assert_eq!(parsed.loader, Some(("net.fabricmc.fabric-loader".into(), "0.16.10".into())));
        let paths: Vec<_> = parsed.files.iter().map(|f| (f.path.clone(), f.sha512.clone())).collect();
        // The optional mod comes back disabled.
        assert_eq!(
            paths,
            [
                (PathBuf::from("mods/modmenu.jar.disabled"), digest_hex(Algorithm::Sha512, b"menu")),
                (PathBuf::from("mods/other.jar"), other.clone()),
            ]
        );
        assert_eq!(parsed.optional, 1);
    }
}
