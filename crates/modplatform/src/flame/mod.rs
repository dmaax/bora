//! CurseForge ("Flame") API v1: port of Prism 12.0.0
//! `modplatform/flame/FlameAPI.cpp`, `FlameModIndex.cpp` and
//! `FlamePackIndex.cpp`, into the same [`Project`] and [`Version`] Modrinth
//! uses (`ModPlatform::IndexedPack`, `ModPlatform::IndexedVersion`).
//!
//! The API needs a key (`x-api-key`). Prism's built-in one is never used
//! (D-007): it comes from the `FlameKeyOverride` setting or a key built in
//! with `BORA_CURSEFORGE_KEY`; without one CurseForge is off (D-049).
//!
//! * [`murmur2`] — fingerprints (`modplatform/helpers/HashUtils.cpp`).
//! * [`manifest`] — `manifest.json` (`PackManifest.cpp`).
//! * [`pack`] — modpacks (`FlameInstanceCreationTask.cpp`, `FileResolvingTask.cpp`).
//! * [`export`] — export (`FlamePackExportTask.cpp`).

pub mod export;
pub mod manifest;
pub mod murmur2;
pub mod pack;

use std::sync::Arc;

use bora_net::{Download, DownloadOutcome, NetJob, Sink};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::modrinth::{Dependency, Kind, Project, Version, encode};
use crate::{Error, LOADERS, Provider, clean, safe_file_name};

/// `BuildConfig.FLAME_BASE_URL`
pub const API: &str = "https://api.curseforge.com/v1";
/// `ResourceAPI::SearchPageSize`
pub const PAGE_SIZE: usize = 25;
/// The game id of Minecraft.
const GAME: u32 = 432;

/// `FlameAPI::getSortingMethods`: (`sortField`, label).
pub const SORTING: [(u8, &str); 8] = [
    (1, "Featured"),
    (2, "Popularity"),
    (3, "Last Updated"),
    (4, "Name"),
    (5, "Author"),
    (6, "Downloads"),
    (7, "Category"),
    (8, "Game Version"),
];

/// `g_classIDMappings`. Prism has no class for texture packs (its search
/// sends `classId=0`); they are resource packs here (D-049b).
pub fn class_id(kind: Kind) -> u32 {
    match kind {
        Kind::Mod => 6,
        Kind::ResourcePack | Kind::TexturePack => 12,
        Kind::ShaderPack => 6552,
        Kind::Modpack => 4471,
        Kind::DataPack => 6945,
    }
}

/// The class ids of [`class_id`] and worlds (17), as folders of the game
/// directory (`FileResolvingTask::getFlameProjects`, `validateOtherResources`).
pub fn class_folder(class: i64) -> &'static str {
    match class {
        12 => "resourcepacks",
        17 => "saves",
        6552 => "shaderpacks",
        6945 => "datapacks",
        _ => "mods",
    }
}

/// `getMappedModLoader`: CurseForge's `ModLoaderType`.
fn loader_type(loader: &str) -> Option<u8> {
    match loader {
        "forge" => Some(1),
        "cauldron" => Some(2),
        "liteloader" => Some(3),
        "fabric" => Some(4),
        "quilt" => Some(5),
        "neoforge" => Some(6),
        _ => None,
    }
}

/// `FlameAPI::validateModLoaders`: CurseForge only knows these.
pub fn supports_loaders(loaders: &[&str]) -> bool {
    loaders.iter().any(|l| ["neoforge", "forge", "fabric", "quilt"].contains(l))
}

/// `ModPlatform::getMetaURL` for CurseForge.
pub fn meta_url(project: &str) -> String {
    format!("https://www.curseforge.com/projects/{project}")
}

/// A pack's page and the file in it (`BlockedMod::websiteUrl`).
pub fn download_page(website: &str, file: &str) -> String {
    format!("{website}/download/{file}")
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key)?.as_str().map(str::to_owned)
}

/// `Json::requireInteger`: CurseForge ids are numbers.
fn int(v: &Value, key: &str) -> Option<i64> {
    v.get(key)?.as_i64()
}

/// `Flame::Parse::loadIndexedPack`
pub(crate) fn project(v: &Value) -> Option<Project> {
    let authors = v.get("authors").and_then(Value::as_array).into_iter().flatten();
    let authors: Vec<String> = authors.filter_map(|a| text(a, "name")).collect();
    Some(Project {
        id: int(v, "id")?.to_string(),
        slug: text(v, "slug")?,
        name: text(v, "name")?,
        description: text(v, "summary").unwrap_or_default(),
        author: authors.join(", "),
        downloads: v.get("downloadCount").and_then(Value::as_f64).map_or(0, |d| d as u64),
        side: "",
        provider: Provider::Flame,
        website_url: v.pointer("/links/websiteUrl").and_then(Value::as_str).unwrap_or_default().to_owned(),
    })
}

/// `FlameMod::loadIndexedPackVersion`. `None` = malformed. A file whose
/// author does not allow other launchers to download it has no `url`.
pub(crate) fn version(v: &Value) -> Option<Version> {
    let mut minecraft = Vec::new();
    let mut loaders = Vec::new();
    let mut side = "";
    for name in v.get("gameVersions")?.as_array()?.iter().filter_map(Value::as_str) {
        if name.contains('.') {
            minecraft.push(name.to_owned());
        }
        match name.to_lowercase().as_str() {
            l @ ("neoforge" | "forge" | "cauldron" | "liteloader" | "fabric" | "quilt") => loaders.push(LOADERS.into_iter().find(|x| *x == l)?),
            s @ ("server" | "client") => {
                let s = if s == "client" { "client" } else { "server" };
                side = if side.is_empty() || side == s { s } else { "both" };
            }
            _ => {}
        }
    }
    // `enumToString`: 2 is md5, anything else sha1; the first one counts.
    let first = v.get("hashes").and_then(Value::as_array).and_then(|h| h.first());
    let (hash_format, hash) = match first {
        Some(h) => (if int(h, "algo") == Some(2) { "md5" } else { "sha1" }, text(h, "value")?),
        None => ("", String::new()),
    };
    let dependencies = v.get("dependencies").and_then(Value::as_array).into_iter().flatten().map(|d| {
        Some(Dependency {
            project_id: int(d, "modId")?.to_string(),
            version_id: String::new(),
            kind: match int(d, "relationType")? {
                1 => "EMBEDDED",
                2 => "OPTIONAL",
                3 => "REQUIRED",
                4 => "TOOL",
                5 => "INCOMPATIBLE",
                6 => "INCLUDE",
                _ => "UNKNOWN",
            }
            .into(),
        })
    });
    let name = text(v, "displayName")?;
    Some(Version {
        id: int(v, "id")?.to_string(),
        project_id: int(v, "modId")?.to_string(),
        number: name.clone(),
        name,
        release_type: match int(v, "releaseType")? {
            1 => "Release",
            2 => "Beta",
            3 => "Alpha",
            _ => "Unknown",
        },
        date: text(v, "fileDate")?,
        minecraft,
        loaders: LOADERS.into_iter().filter(|l| loaders.contains(l)).collect(),
        dependencies: dependencies.collect::<Option<Vec<_>>>()?,
        url: text(v, "downloadUrl").unwrap_or_default(),
        // `FS::RemoveInvalidPathChars`; separators are refused too (D-018).
        file_name: safe_file_name(&clean(&text(v, "fileName")?)).ok()?,
        hash_format,
        hash,
        changelog: String::new(),
        side,
    })
}

/// A CurseForge file that may only be downloaded from its website.
pub fn blocked(version: &Version) -> bool {
    version.url.is_empty()
}

/// `FlameAPI::getLatestVersion`: the newest file for the first of
/// `instance_loaders` (then `fallback`, then files without a loader) that has
/// one; `check_loaders` false = the newest of all.
pub fn latest(versions: &[Version], instance_loaders: &[&str], fallback: &[String], check_loaders: bool, release_types: &[String]) -> Option<Version> {
    let allowed = |v: &Version| release_types.is_empty() || release_types.iter().any(|t| t.eq_ignore_ascii_case(v.release_type));
    let newer = |a: &Version, b: &Version| a.date > b.date;
    if !check_loaders {
        let mut best: Option<&Version> = None;
        for v in versions.iter().filter(|v| allowed(v)) {
            if best.is_none_or(|b| newer(v, b)) {
                best = Some(v);
            }
        }
        return best.cloned();
    }
    // By loader; "" = the file names none.
    let mut best: Vec<(&str, &Version)> = Vec::new();
    for v in versions.iter().filter(|v| allowed(v)) {
        let loaders: Vec<&str> = if v.loaders.is_empty() { vec![""] } else { v.loaders.clone() };
        for loader in loaders {
            match best.iter_mut().find(|(l, _)| *l == loader) {
                Some((_, b)) if newer(v, b) => *b = v,
                Some(_) => {}
                None => best.push((loader, v)),
            }
        }
    }
    let found = |l: &str| best.iter().find(|(x, _)| *x == l).map(|(_, v)| *v);
    let order = instance_loaders.iter().copied().chain(fallback.iter().map(String::as_str)).chain(std::iter::once(""));
    for loader in order {
        let Some(for_loader) = found(loader) else { continue };
        // awkward case where the mod has only two loaders and one of them is not specified
        if let Some(no_loader) = found("").filter(|n| !loader.is_empty() && best.len() == 2 && newer(n, for_loader)) {
            return Some(no_loader.clone());
        }
        return Some(for_loader.clone());
    }
    None
}

/// The CurseForge API.
pub struct Flame {
    pub job: Arc<NetJob>,
    pub base: String,
    /// `x-api-key`; empty = no key: every request fails with
    /// [`Error::NoFlameKey`] before anything is sent.
    pub key: String,
}

/// A fingerprint match (`POST /fingerprints`, `exactMatches`).
#[derive(Debug, Clone, PartialEq)]
pub struct Match {
    pub fingerprint: u32,
    pub version: Version,
    /// `isAvailable`
    pub available: bool,
}

impl Flame {
    pub fn new(job: Arc<NetJob>, base: &str, key: &str) -> Flame {
        Flame { job, base: base.trim_end_matches('/').to_owned(), key: key.trim().to_owned() }
    }

    /// `Application::SupportsFlame`
    pub fn has_key(&self) -> bool {
        !self.key.is_empty()
    }

    async fn request(&self, path: &str, body: Option<Value>) -> Result<Value, Error> {
        if !self.has_key() {
            return Err(Error::NoFlameKey);
        }
        let mut d = Download::new(format!("{}{path}", self.base), Sink::Memory);
        d.auto_retry_429 = true;
        // `QJsonDocument::toJson` (indented), as Prism sends it.
        d.body = body.map(|b| serde_json::to_vec_pretty(&b).unwrap_or_default());
        // `ApiHeaderProxy`
        d.headers.push(("x-api-key".into(), self.key.clone()));
        match self.job.run(vec![d], None, CancellationToken::new()).await.remove(0)? {
            DownloadOutcome::Memory(bytes) => serde_json::from_slice(&bytes).map_err(|_| Error::FlameResponse),
            _ => Err(Error::FlameResponse),
        }
    }

    async fn data(&self, path: &str, body: Option<Value>) -> Result<Value, Error> {
        let mut v = self.request(path, body).await?;
        v.get_mut("data").map(Value::take).ok_or(Error::FlameResponse)
    }

    /// `searchProjectsURL`: one page, `sort` a `sortField` of [`SORTING`];
    /// mods are filtered by loader, an empty `minecraft` means any version.
    pub async fn search(&self, kind: Kind, query: &str, minecraft: &str, loaders: &[&str], offset: usize, sort: u8) -> Result<Vec<Project>, Error> {
        let mut args = vec![format!("classId={}", class_id(kind)), format!("index={offset}"), format!("pageSize={PAGE_SIZE}")];
        if !query.is_empty() {
            args.push(format!("searchFilter={}", encode(query)));
        }
        args.push(format!("sortField={sort}"));
        args.push("sortOrder=desc".into());
        // `getModLoaderStrings`: NeoForge, Forge, Fabric, Quilt.
        let types: Vec<String> = ["neoforge", "forge", "fabric", "quilt"].iter().filter(|l| kind == Kind::Mod && loaders.contains(l)).filter_map(|l| loader_type(l)).map(|t| t.to_string()).collect();
        if !types.is_empty() {
            args.push(format!("modLoaderTypes={}", encode(&format!("[{}]", types.join(",")))));
        }
        if !minecraft.is_empty() {
            args.push(format!("gameVersion={}", encode(minecraft)));
        }
        let data = self.data(&format!("/mods/search?gameId={GAME}&{}", args.join("&")), None).await?;
        data.as_array().ok_or(Error::FlameResponse)?.iter().map(|p| project(p).ok_or(Error::FlameResponse)).collect()
    }

    /// `getProject`
    pub async fn project(&self, id: &str) -> Result<Project, Error> {
        project(&self.data(&format!("/mods/{}", encode(id)), None).await?).ok_or(Error::FlameResponse)
    }

    /// `getProjects` (`POST /mods`); the class id comes along.
    pub async fn projects(&self, ids: &[String]) -> Result<Vec<(Project, i64)>, Error> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let data = self.data("/mods", Some(json!({ "modIds": ids }))).await?;
        Ok(data.as_array().ok_or(Error::FlameResponse)?.iter().filter_map(|p| Some((project(p)?, int(p, "classId").unwrap_or(0)))).collect())
    }

    /// `getVersionsURL` (and `getDependencyURL`): the files that fit, newest
    /// first. Only a single loader is sent; mods are checked against all of
    /// them here.
    pub async fn versions(&self, kind: Kind, project: &str, minecraft: &str, loaders: &[&str]) -> Result<Vec<Version>, Error> {
        let mut path = format!("/mods/{}/files?pageSize=10000", encode(project));
        if !minecraft.is_empty() && kind != Kind::TexturePack {
            path += &format!("&gameVersion={}", encode(minecraft));
        }
        let loaders: &[&str] = if kind == Kind::Mod { loaders } else { &[] };
        if let [single] = loaders
            && let Some(t) = loader_type(single)
        {
            path += &format!("&modLoaderType={t}");
        }
        let data = self.data(&path, None).await?;
        let mut out: Vec<Version> = data.as_array().ok_or(Error::FlameResponse)?.iter().filter_map(version).collect();
        out.retain(|v| kind.accepts(v));
        if kind == Kind::Mod && !loaders.is_empty() {
            out.retain(|v| v.loaders.is_empty() || v.loaders.iter().any(|l| loaders.contains(l)));
        }
        if kind == Kind::TexturePack {
            // `loadIndexedPackVersion`: "Client-side version filtering".
            let newest = bora_meta::version::Version::new("1.6");
            out.retain(|v| v.minecraft.iter().any(|m| bora_meta::version::Version::new(m) <= newest));
        }
        // dates are in RFC 3339 format
        out.sort_by(|a, b| b.date.cmp(&a.date));
        Ok(out)
    }

    /// `getFile`
    pub async fn file(&self, project: &str, file: &str) -> Result<Version, Error> {
        version(&self.data(&format!("/mods/{}/files/{}", encode(project), encode(file)), None).await?).ok_or(Error::FlameResponse)
    }

    /// `getFiles` (`POST /mods/files`), in the order of the answer.
    pub async fn files(&self, ids: &[String]) -> Result<Vec<Version>, Error> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let data = self.data("/mods/files", Some(json!({ "fileIds": ids }))).await?;
        // A single file may come back as an object (`executeTask`'s update path).
        let list = match data {
            Value::Array(a) => a,
            o @ Value::Object(_) => vec![o],
            _ => return Err(Error::FlameResponse),
        };
        list.iter().map(|v| version(v).ok_or(Error::FlameResponse)).collect()
    }

    /// `matchFingerprints`
    pub async fn fingerprints(&self, fingerprints: &[u32]) -> Result<Vec<Match>, Error> {
        if fingerprints.is_empty() {
            return Ok(Vec::new());
        }
        let list: Vec<String> = fingerprints.iter().map(u32::to_string).collect();
        let data = self.data("/fingerprints", Some(json!({ "fingerprints": list }))).await?;
        let matches = data.get("exactMatches").and_then(Value::as_array).ok_or(Error::FlameResponse)?;
        Ok(matches
            .iter()
            .filter_map(|m| {
                let file = m.get("file")?;
                Some(Match {
                    fingerprint: u32::try_from(int(file, "fileFingerprint")?).ok()?,
                    available: file.get("isAvailable").and_then(Value::as_bool).unwrap_or(false),
                    version: version(file)?,
                })
            })
            .collect())
    }

    /// `getCategories`: (id, name).
    pub async fn categories(&self, kind: Kind) -> Result<Vec<(String, String)>, Error> {
        let data = self.data(&format!("/categories?gameId={GAME}&classId={}", class_id(kind)), None).await?;
        let list = data.as_array().ok_or(Error::FlameResponse)?;
        list.iter().map(|c| (|| Some((int(c, "id")?.to_string(), text(c, "name")?)))().ok_or(Error::FlameResponse)).collect()
    }

    /// `getModFileChangelog` (HTML); empty when it cannot be had.
    pub async fn changelog(&self, project: &str, file: &str) -> String {
        let path = format!("/mods/{}/files/{}/changelog", encode(project), encode(file));
        self.data(&path, None).await.ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(id: i64, date: &str, versions: &[&str]) -> Value {
        json!({
            "id": id, "modId": 1, "displayName": format!("v{id}"), "fileName": format!("m-{id}.jar"), "releaseType": 1,
            "fileDate": date, "downloadUrl": format!("https://edge.forgecdn.net/{id}"), "gameVersions": versions,
            "hashes": [{ "value": "aa", "algo": 1 }, { "value": "bb", "algo": 2 }], "dependencies": [{ "modId": 9, "relationType": 3 }]
        })
    }

    #[test]
    fn files_are_read_as_prism_does() {
        let v = version(&file(5, "2024-01-01T00:00:00Z", &["1.20.1", "Forge", "NeoForge", "Client", "Server"])).unwrap();
        assert_eq!((v.id.as_str(), v.project_id.as_str(), v.name.as_str(), v.number.as_str()), ("5", "1", "v5", "v5"));
        assert_eq!(v.minecraft, ["1.20.1"]);
        assert_eq!(v.loaders, ["neoforge", "forge"]);
        assert_eq!(v.side, "both");
        assert_eq!((v.hash_format, v.hash.as_str()), ("sha1", "aa"));
        assert_eq!(v.dependencies, [Dependency { project_id: "9".into(), version_id: String::new(), kind: "REQUIRED".into() }]);
        let mut raw = file(6, "d", &[]);
        raw["downloadUrl"] = Value::Null;
        raw["fileName"] = json!("../evil.jar");
        assert!(version(&raw).is_none(), "names that leave the folder are refused (D-018)");
        raw["fileName"] = json!("ok.jar");
        assert!(blocked(&version(&raw).unwrap()));
    }

    #[test]
    fn latest_prefers_the_instance_loader() {
        let v = |id: i64, date: &str, versions: &[&str]| version(&file(id, date, versions)).unwrap();
        let all = [v(1, "2024-01-03", &["1.20.1", "Fabric"]), v(2, "2024-01-02", &["1.20.1", "Forge"]), v(3, "2024-01-01", &["1.20.1"])];
        assert_eq!(latest(&all, &["forge"], &[], true, &[]).unwrap().id, "2");
        assert_eq!(latest(&all, &["quilt"], &["fabric".into()], true, &[]).unwrap().id, "1");
        assert_eq!(latest(&all, &["quilt"], &[], true, &[]).unwrap().id, "3");
        assert_eq!(latest(&all, &[], &[], false, &[]).unwrap().id, "1");
        // Two loaders, one unspecified: the newer one wins.
        let two = [v(1, "2024-01-01", &["1.20.1", "Forge"]), v(3, "2024-01-05", &["1.20.1"])];
        assert_eq!(latest(&two, &["forge"], &[], true, &[]).unwrap().id, "3");
        assert!(latest(&all, &["forge"], &[], true, &["beta".into()]).is_none());
    }
}
