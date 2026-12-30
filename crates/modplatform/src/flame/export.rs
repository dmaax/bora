//! CurseForge modpack export: port of Prism 12.0.0
//! `modplatform/flame/FlamePackExportTask.cpp` and the CurseForge half of
//! `ui/dialogs/ExportPackDialog.cpp`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use bora_instance::export::{PackIgnore, ZipContents, collect_files, write_zip};
use bora_instance::pack::PackProfileFile;
use bora_resources::modfolder::{ResourceFolder, ResourceKind};
use serde_json::{Value, json};

use super::{Flame, meta_url, murmur2};
use crate::{Error, packwiz};

/// `FlamePackExportTask::FILE_EXTENSIONS`
const FILE_EXTENSIONS: [&str; 2] = ["jar", "zip"];
/// `FlamePackExportTask::TEMPLATE`
const TEMPLATE: &str = "<li><a href=\"{url}\">{name}{authors}</a></li>\n";

/// `FlamePackExportOptions`, what the dialog asks for.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Options {
    pub name: String,
    pub version: String,
    pub author: String,
    /// "Mark disabled files as optional" (`ExportOptionalFiles`).
    pub optional_files: bool,
    /// `ExportRecommendedRAM`, MiB; 0 = left out.
    pub recommended_ram: i64,
}

/// `ResolvedFile`
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Resolved {
    pub addon_id: i64,
    pub version: i64,
    pub enabled: bool,
    pub is_mod: bool,
    pub name: String,
    pub slug: String,
    pub authors: String,
}

/// `HashInfo`: a file to find by fingerprint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub name: String,
    pub path: PathBuf,
    pub enabled: bool,
    pub is_mod: bool,
}

fn relative(game_root: &Path, file: &Path) -> String {
    let rel = file.strip_prefix(game_root).unwrap_or(file);
    rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")
}

/// `collectHashes`: by absolute path (Prism's `QMap` keys), the files the
/// metadata resolves, and the fingerprints of the others among the resource
/// packs and the mods of `mods/`. `indexed` = `ModMetadataDisabled` is off.
pub fn hashes(game_root: &Path, files: &[PathBuf], indexed: bool) -> std::io::Result<(BTreeMap<PathBuf, Resolved>, BTreeMap<u32, Pending>)> {
    let mods_dir = game_root.join("mods");
    let mods = ResourceFolder::new(&mods_dir);
    let metadata = if indexed { packwiz::read_all(&mods_dir.join(".index")) } else { Vec::new() };
    let (mut resolved, mut pending) = (BTreeMap::new(), BTreeMap::new());
    for file in files {
        let rel = relative(game_root, file);
        // require sensible file types
        if !FILE_EXTENSIONS.iter().any(|e| rel.ends_with(&format!(".{e}")) || rel.ends_with(&format!(".{e}.disabled"))) {
            continue;
        }
        if rel.starts_with("resourcepacks/") && (rel.ends_with(".zip") || rel.ends_with(".zip.disabled")) {
            let hash = murmur2::file(file)?;
            pending.insert(hash, Pending { name: rel.clone(), path: file.clone(), enabled: rel.ends_with(".zip"), is_mod: true });
            continue;
        }
        let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let found = mods.resources().iter().find(|r| file.parent() == Some(mods_dir.as_path()) && r.file_name == name);
        let Some(m) = found.filter(|m| m.kind != ResourceKind::Folder) else { continue };
        let authors = m.details.as_ref().map(|d| d.authors.join(", ")).unwrap_or_default();
        let known = metadata.iter().find(|x| x.file_name == m.effective_name());
        if let Some(meta) = known.filter(|x| x.provider == "curseforge") {
            let slug = meta.path.file_name().unwrap_or_default().to_string_lossy().trim_end_matches(".pw.toml").to_owned();
            resolved.insert(
                file.clone(),
                Resolved {
                    addon_id: meta.project_id.parse().unwrap_or(0),
                    version: meta.version_id.parse().unwrap_or(0),
                    enabled: m.enabled,
                    is_mod: true,
                    name: meta.name.clone(),
                    slug,
                    authors,
                },
            );
            continue;
        }
        let mod_name = m.details.as_ref().map(|d| d.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| m.effective_name().to_owned());
        pending.insert(murmur2::file(file)?, Pending { name: mod_name, path: file.clone(), enabled: m.enabled, is_mod: true });
    }
    Ok((resolved, pending))
}

/// `generateIndex`: `manifest.json`, as `QJsonDocument::Compact`.
pub fn index(options: &Options, pack: &PackProfileFile, resolved: &BTreeMap<PathBuf, Resolved>) -> String {
    // `getComponent` does not look at whether it is disabled.
    let component = |uid: &str| pack.components.iter().find(|c| c.uid == uid).map(|c| c.version.clone());
    let minecraft = component("net.minecraft");
    let mut version = json!({});
    if let Some(m) = &minecraft {
        version["version"] = json!(m);
    }
    let id = if let Some(v) = component("org.quiltmc.quilt-loader") {
        format!("quilt-{v}")
    } else if let Some(v) = component("net.fabricmc.fabric-loader") {
        format!("fabric-{v}")
    } else if let Some(v) = component("net.minecraftforge") {
        format!("forge-{v}")
    } else if let Some(v) = component("net.neoforged") {
        let infix = if minecraft.as_deref() == Some("1.20.1") { "1.20.1-" } else { "" };
        format!("neoforge-{infix}{v}")
    } else {
        String::new()
    };
    version["modLoaders"] = if id.is_empty() { json!([]) } else { json!([{ "id": id, "primary": true }]) };
    if options.recommended_ram > 0 {
        version["recommendedRam"] = json!(options.recommended_ram);
    }
    let files: Vec<Value> = resolved
        .values()
        .map(|m| json!({ "projectID": m.addon_id, "fileID": m.version, "required": m.enabled || !options.optional_files }))
        .collect();
    let out = json!({
        "manifestType": "minecraftModpack",
        "manifestVersion": 1,
        "name": options.name,
        "version": options.version,
        "author": options.author,
        "overrides": "overrides",
        "minecraft": version,
        "files": files,
    });
    bora_qtjson::to_compact(&out)
}

/// `QString::toHtmlEscaped`
fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// `generateHTML`: `modlist.html`.
pub fn html(resolved: &BTreeMap<PathBuf, Resolved>) -> String {
    let mut content = String::new();
    for m in resolved.values().filter(|m| m.is_mod) {
        let authors = if m.authors.is_empty() { String::new() } else { escape(&format!(" (by {})", m.authors)) };
        content += &TEMPLATE.replace("{name}", &escape(&m.name)).replace("{url}", &escape(&meta_url(&m.addon_id.to_string()))).replace("{authors}", &authors);
    }
    format!("<ul>{content}</ul>")
}

/// `makeApiRequest`'s answer: available matches become resolved files.
pub fn apply_matches(matches: &[super::Match], pending: &BTreeMap<u32, Pending>, resolved: &mut BTreeMap<PathBuf, Resolved>) {
    for m in matches.iter().filter(|m| m.available) {
        let Some(p) = pending.get(&m.fingerprint) else { continue };
        let (Ok(addon_id), Ok(version)) = (m.version.project_id.parse(), m.version.id.parse()) else { continue };
        resolved.insert(p.path.clone(), Resolved { addon_id, version, enabled: p.enabled, is_mod: p.is_mod, ..Resolved::default() });
    }
}

/// The whole export into `output` (`executeTask` … `buildZip`). Files the
/// metadata does not resolve are looked up by fingerprint; what CurseForge
/// does not know goes into `overrides/`. `progress` gets the files added and
/// their total.
#[allow(clippy::too_many_arguments)]
pub async fn export(
    api: &Flame,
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
        // `connect(task.get(), &Task::failed, this, &FlamePackExportTask::getProjectsInfo)`
        if let Ok(matches) = api.fingerprints(&pending.keys().copied().collect::<Vec<_>>()).await {
            apply_matches(&matches, &pending, &mut resolved);
        }
    }
    // `getProjectsInfo`
    let mut ids: Vec<String> = resolved.values().filter(|r| r.slug.is_empty()).map(|r| r.addon_id.to_string()).collect();
    ids.sort();
    ids.dedup();
    let projects = match ids.as_slice() {
        [] => Vec::new(),
        [one] => vec![api.project(one).await?],
        _ => api.projects(&ids).await?.into_iter().map(|(p, _)| p).collect(),
    };
    for project in projects {
        for r in resolved.values_mut().filter(|r| r.addon_id.to_string() == project.id) {
            r.name = project.name.clone();
            r.slug = project.slug.clone();
            r.authors = project.author.clone();
        }
    }
    let contents = ZipContents {
        base: game_root,
        files: &files,
        prefix: "overrides/",
        extra: vec![("manifest.json".into(), index(options, pack, &resolved).into_bytes()), ("modlist.html".into(), html(&resolved).into_bytes())],
        exclude: resolved.keys().map(|p| relative(game_root, p)).collect(),
    };
    Ok(write_zip(output, &contents, progress)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_and_mod_list() {
        let pack = PackProfileFile::parse(
            br#"{"components":[{"uid":"net.minecraft","version":"1.20.1"},{"uid":"net.neoforged","version":"47.1.84"}],"formatVersion":1}"#,
        )
        .unwrap();
        let mut resolved = BTreeMap::new();
        resolved.insert(PathBuf::from("/g/mods/b.jar"), Resolved { addon_id: 2, version: 20, enabled: false, is_mod: true, name: "B & <C>".into(), slug: "b".into(), authors: "X".into() });
        resolved.insert(PathBuf::from("/g/mods/a.jar"), Resolved { addon_id: 1, version: 10, enabled: true, is_mod: true, name: "A".into(), ..Default::default() });
        let options = Options { name: "P".into(), version: "1".into(), author: "Me".into(), optional_files: true, recommended_ram: 4096 };
        assert_eq!(
            index(&options, &pack, &resolved),
            r#"{"author":"Me","files":[{"fileID":10,"projectID":1,"required":true},{"fileID":20,"projectID":2,"required":false}],"manifestType":"minecraftModpack","manifestVersion":1,"minecraft":{"modLoaders":[{"id":"neoforge-1.20.1-47.1.84","primary":true}],"recommendedRam":4096,"version":"1.20.1"},"name":"P","overrides":"overrides","version":"1"}"#
        );
        assert_eq!(
            html(&resolved),
            "<ul><li><a href=\"https://www.curseforge.com/projects/1\">A</a></li>\n<li><a href=\"https://www.curseforge.com/projects/2\">B &amp; &lt;C&gt; (by X)</a></li>\n</ul>"
        );
        let options = Options { optional_files: false, recommended_ram: 0, ..options };
        let vanilla = PackProfileFile::parse(br#"{"components":[{"uid":"net.minecraft","version":"1.21.4"}],"formatVersion":1}"#).unwrap();
        assert!(index(&options, &vanilla, &resolved).contains(r#""minecraft":{"modLoaders":[],"version":"1.21.4"}"#));
        assert!(!index(&options, &vanilla, &resolved).contains(r#""required":false"#));
    }
}
