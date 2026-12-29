//! FTB modpacks: port of Prism 12.0.0's `modplatform/ftb/*`
//! (`FTBPackManifest.cpp`, `FTBPackInstallTask.cpp`) and of the network and
//! model side of `ui/pages/modplatform/ftb/*` (`FtbListModel.cpp`,
//! `FtbFilterModel.cpp`, `FtbPage.cpp`). [`app`] imports FTB App instances
//! (`modplatform/import_ftb/*`), [`legacy`] installs the old FTB launcher's
//! packs (`modplatform/legacy_ftb/*`).
//!
//! The API is `BuildConfig.FTB_API_BASE_URL` (`modpack/all`, `modpack/<id>`,
//! `modpack/<id>/<version>`); it needs no credential. Files that FTB does not
//! host have only CurseForge ids: Prism resolves them with its CurseForge
//! key, which we must not use (D-007), so they are treated as Prism treats
//! files CurseForge blocks — the user downloads them, they are found by hash
//! in the downloads folder, and the rest is skipped only when the user agrees
//! (D-040).

pub mod app;
pub mod legacy;

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rl_instance::create::{Staging, VanillaCreate};
use rl_instance::managed::ManagedPack;
use rl_net::{Algorithm, Download, DownloadOutcome, NetJob, Sink};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::Error;
use crate::mrpack::{Created, safe_path};

/// `BuildConfig.FTB_API_BASE_URL`
pub const API: &str = "https://api.feed-the-beast.com/v1/modpacks/public";

pub(crate) fn bad(what: impl std::fmt::Display) -> Error {
    Error::Pack(what.to_string())
}

// ---- Json:: helpers (`Json::require*`) -------------------------------------

pub(crate) fn field<'a>(v: &'a Value, key: &str) -> Result<&'a Value, Error> {
    v.get(key).ok_or_else(|| bad(format!("'{key}' is missing")))
}

pub(crate) fn req_str(v: &Value, key: &str) -> Result<String, Error> {
    field(v, key)?.as_str().map(str::to_owned).ok_or_else(|| bad(format!("{key} is not a string")))
}

/// `requireIsType<int>`: a number without a fraction.
pub(crate) fn req_int(v: &Value, key: &str) -> Result<i64, Error> {
    let n = field(v, key)?.as_f64().ok_or_else(|| bad(format!("{key} is not a number")))?;
    if n.fract() != 0.0 {
        return Err(bad(format!("{key} is not an integer")));
    }
    Ok(n as i64)
}

pub(crate) fn req_bool(v: &Value, key: &str) -> Result<bool, Error> {
    field(v, key)?.as_bool().ok_or_else(|| bad(format!("{key} is not a bool")))
}

pub(crate) fn req_array<'a>(v: &'a Value, key: &str) -> Result<&'a Vec<Value>, Error> {
    field(v, key)?.as_array().ok_or_else(|| bad(format!("{key} is not an array")))
}

fn req_object<'a>(v: &'a Value, what: &str) -> Result<&'a Value, Error> {
    if v.is_object() { Ok(v) } else { Err(bad(format!("{what} is not an object"))) }
}

/// `QJsonValue::toInt()`: 0 unless an integral number.
fn to_int(v: Option<&Value>) -> i64 {
    v.and_then(Value::as_f64).filter(|n| n.fract() == 0.0).map_or(0, |n| n as i64)
}

// ---- FTBPackManifest.h ------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Specs {
    pub id: i64,
    pub minimum: i64,
    pub recommended: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tag {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Art {
    pub id: i64,
    pub url: String,
    /// `square`, `logo`, `splash`…
    pub kind: String,
    pub width: i64,
    pub height: i64,
    pub compressed: bool,
    pub sha1: String,
    pub size: i64,
    pub updated: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Author {
    pub id: i64,
    pub name: String,
    pub kind: String,
    pub website: String,
    pub updated: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VersionInfo {
    pub id: i64,
    pub name: String,
    pub kind: String,
    pub updated: i64,
    pub specs: Specs,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Modpack {
    pub id: i64,
    pub name: String,
    pub synopsis: String,
    /// Markdown.
    pub description: String,
    pub kind: String,
    pub featured: bool,
    pub installs: i64,
    pub plays: i64,
    pub updated: i64,
    pub refreshed: i64,
    pub art: Vec<Art>,
    pub authors: Vec<Author>,
    /// Oldest first, as the API lists them.
    pub versions: Vec<VersionInfo>,
    pub tags: Vec<Tag>,
    /// The logo's file name: the name's letters and digits, lowercase, `.png`.
    pub safe_name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VersionTarget {
    pub id: i64,
    /// `game` or `modloader`.
    pub kind: String,
    pub name: String,
    pub version: String,
    pub updated: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VersionFile {
    pub id: i64,
    pub kind: String,
    /// The folder, relative to the game folder (`./mods/`).
    pub path: String,
    pub name: String,
    pub version: String,
    /// Empty when the file is only on CurseForge.
    pub url: String,
    pub sha1: String,
    pub size: i64,
    pub client_only: bool,
    pub server_only: bool,
    pub optional: bool,
    pub updated: i64,
    /// `curseforge.project` / `curseforge.file`, 0 when absent.
    pub curseforge_project: i64,
    pub curseforge_file: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Version {
    pub id: i64,
    pub parent: i64,
    pub name: String,
    pub kind: String,
    pub installs: i64,
    pub plays: i64,
    pub updated: i64,
    pub refreshed: i64,
    pub specs: Specs,
    pub targets: Vec<VersionTarget>,
    pub files: Vec<VersionFile>,
}

// ---- FTBPackManifest.cpp ----------------------------------------------------

fn load_specs(v: &Value) -> Result<Specs, Error> {
    Ok(Specs { id: req_int(v, "id")?, minimum: req_int(v, "minimum")?, recommended: req_int(v, "recommended")? })
}

fn load_art(v: &Value) -> Result<Art, Error> {
    Ok(Art {
        id: req_int(v, "id")?,
        url: req_str(v, "url")?,
        kind: req_str(v, "type")?,
        width: req_int(v, "width")?,
        height: req_int(v, "height")?,
        compressed: req_bool(v, "compressed")?,
        sha1: req_str(v, "sha1")?,
        size: to_int(v.get("size")),
        updated: req_int(v, "updated")?,
    })
}

fn load_author(v: &Value) -> Result<Author, Error> {
    Ok(Author { id: req_int(v, "id")?, name: req_str(v, "name")?, kind: req_str(v, "type")?, website: req_str(v, "website")?, updated: req_int(v, "updated")? })
}

fn load_version_info(v: &Value) -> Result<VersionInfo, Error> {
    Ok(VersionInfo {
        id: req_int(v, "id")?,
        name: req_str(v, "name")?,
        kind: req_str(v, "type")?,
        updated: req_int(v, "updated")?,
        specs: load_specs(req_object(field(v, "specs")?, "specs")?)?,
    })
}

fn list<T>(v: &Value, key: &str, load: fn(&Value) -> Result<T, Error>) -> Result<Vec<T>, Error> {
    req_array(v, key)?.iter().map(|item| load(req_object(item, key)?)).collect()
}

/// The logo's file name (`Modpack::safeName`).
pub fn safe_name(name: &str) -> String {
    let kept: String = name.chars().filter(char::is_ascii_alphanumeric).collect();
    format!("{}.png", kept.to_lowercase())
}

/// `FTB::loadModpack`. Prism's `m.name.replace(…)` also strips the pack's own
/// name of everything but letters and digits; the name is kept here (D-040).
pub fn parse_modpack(data: &[u8]) -> Result<Modpack, Error> {
    let v: Value = serde_json::from_slice(data).map_err(bad)?;
    let v = req_object(&v, "FTB modpack")?;
    let name = req_str(v, "name")?;
    Ok(Modpack {
        id: req_int(v, "id")?,
        safe_name: safe_name(&name),
        name,
        synopsis: req_str(v, "synopsis")?,
        description: req_str(v, "description")?,
        kind: req_str(v, "type")?,
        featured: req_bool(v, "featured")?,
        installs: req_int(v, "installs")?,
        plays: req_int(v, "plays")?,
        updated: req_int(v, "updated")?,
        refreshed: to_int(v.get("refreshed")),
        art: list(v, "art", load_art)?,
        authors: list(v, "authors", load_author)?,
        versions: list(v, "versions", load_version_info)?,
        tags: list(v, "tags", |t| Ok(Tag { id: req_int(t, "id")?, name: req_str(t, "name")? }))?,
    })
}

fn load_target(v: &Value) -> Result<VersionTarget, Error> {
    Ok(VersionTarget { id: req_int(v, "id")?, name: req_str(v, "name")?, kind: req_str(v, "type")?, version: req_str(v, "version")?, updated: req_int(v, "updated")? })
}

fn load_file(v: &Value) -> Result<VersionFile, Error> {
    let curseforge = v.get("curseforge").filter(|c| c.is_object());
    Ok(VersionFile {
        id: req_int(v, "id")?,
        kind: req_str(v, "type")?,
        path: req_str(v, "path")?,
        name: req_str(v, "name")?,
        version: req_str(v, "version")?,
        url: v.get("url").and_then(Value::as_str).unwrap_or_default().to_owned(),
        sha1: req_str(v, "sha1")?,
        size: to_int(v.get("size")),
        client_only: req_bool(v, "clientonly")?,
        server_only: req_bool(v, "serveronly")?,
        optional: req_bool(v, "optional")?,
        updated: req_int(v, "updated")?,
        curseforge_project: to_int(curseforge.and_then(|c| c.get("project"))),
        curseforge_file: to_int(curseforge.and_then(|c| c.get("file"))),
    })
}

/// `FTB::loadVersion`
pub fn parse_version(data: &[u8]) -> Result<Version, Error> {
    let v: Value = serde_json::from_slice(data).map_err(bad)?;
    let v = req_object(&v, "FTB pack manifest")?;
    Ok(Version {
        id: req_int(v, "id")?,
        parent: req_int(v, "parent")?,
        name: req_str(v, "name")?,
        kind: req_str(v, "type")?,
        installs: req_int(v, "installs")?,
        plays: req_int(v, "plays")?,
        updated: req_int(v, "updated")?,
        refreshed: to_int(v.get("refreshed")),
        specs: load_specs(req_object(field(v, "specs")?, "specs")?)?,
        targets: list(v, "targets", load_target)?,
        files: list(v, "files", load_file)?,
    })
}

/// `ListModel::requestFinished`: the ids in `modpack/all`.
pub fn parse_list(data: &[u8]) -> Result<Vec<i64>, Error> {
    let v: Value = serde_json::from_slice(data).map_err(bad)?;
    let v = req_object(&v, "FTB pack list")?;
    Ok(v.get("packs").and_then(Value::as_array).into_iter().flatten().map(|id| to_int(Some(id))).collect())
}

// ---- FtbFilterModel.cpp -----------------------------------------------------

/// `FilterModel::Sorting`; the combo box lists them by name, plays first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sorting {
    #[default]
    ByPlays,
    ByInstalls,
    ByName,
}

impl Sorting {
    /// The `QMap` order of the combo box: "Sort by Installs", "… Name", "… Plays".
    pub const ALL: [Sorting; 3] = [Sorting::ByInstalls, Sorting::ByName, Sorting::ByPlays];

    pub fn label(self) -> &'static str {
        match self {
            Sorting::ByPlays => "Sort by Plays",
            Sorting::ByInstalls => "Sort by Installs",
            Sorting::ByName => "Sort by Name",
        }
    }
}

/// `FilterModel::filterAcceptsRow`
pub fn matches(name: &str, term: &str) -> bool {
    let term = term.trim();
    term.is_empty() || name.to_lowercase().contains(&term.to_lowercase())
}

/// The order the tree view shows: its header sorts descending, so the most
/// played and installed come first and names go A to Z.
pub fn sort(packs: &mut [Modpack], sorting: Sorting) {
    match sorting {
        Sorting::ByPlays => packs.sort_by_key(|p| std::cmp::Reverse(p.plays)),
        Sorting::ByInstalls => packs.sort_by_key(|p| std::cmp::Reverse(p.installs)),
        Sorting::ByName => packs.sort_by(|a, b| natural_compare(&a.name, &b.name, true)),
    }
}

/// `StringUtils::naturalCompare`
pub fn natural_compare(s1: &str, s2: &str, case_sensitive: bool) -> Ordering {
    let (a, b): (Vec<char>, Vec<char>) = (s1.chars().collect(), s2.chars().collect());
    let at = |s: &[char], i: usize| s.get(i).copied().unwrap_or('\0');
    let digit = |c: char| c.to_digit(10);
    let (mut l1, mut l2) = (0, 0);
    while l1 <= a.len() && l2 <= b.len() {
        let mut c1 = at(&a, l1);
        while c1.is_whitespace() {
            l1 += 1;
            c1 = at(&a, l1);
        }
        let mut c2 = at(&b, l2);
        while c2.is_whitespace() {
            l2 += 1;
            c2 = at(&b, l2);
        }
        if digit(c1).is_some() && digit(c2).is_some() {
            while digit(c1) == Some(0) {
                l1 += 1;
                c1 = at(&a, l1);
            }
            while digit(c2) == Some(0) {
                l2 += 1;
                c2 = at(&b, l2);
            }
            let (mut k1, mut k2) = (l1, l2);
            let (mut n1, mut n2) = (c1, c2);
            let mut current = Ordering::Equal;
            while k1 <= a.len() && k2 <= b.len() {
                let (d1, d2) = (digit(n1).is_some(), digit(n2).is_some());
                if !d1 && !d2 {
                    break;
                }
                if !d1 {
                    return Ordering::Less;
                }
                if !d2 {
                    return Ordering::Greater;
                }
                if current == Ordering::Equal {
                    current = n1.cmp(&n2);
                }
                k1 += 1;
                k2 += 1;
                n1 = at(&a, k1);
                n2 = at(&b, k2);
            }
            if current != Ordering::Equal {
                return current;
            }
        }
        if !case_sensitive {
            c1 = c1.to_lowercase().next().unwrap_or(c1);
            c2 = c2.to_lowercase().next().unwrap_or(c2);
        }
        let text = |c: char| if c == '\0' { String::new() } else { c.to_string() };
        match rl_instance::sort::locale_cmp(&text(c1), &text(c2)) {
            Ordering::Equal => {}
            other => return other,
        }
        l1 += 1;
        l2 += 1;
    }
    // `QString::compare`
    if case_sensitive {
        s1.encode_utf16().cmp(s2.encode_utf16())
    } else {
        s1.to_lowercase().encode_utf16().cmp(s2.to_lowercase().encode_utf16())
    }
}

// ---- FTBPackInstallTask.cpp -------------------------------------------------

/// A file Prism would have to fetch from CurseForge (`BlockedMod`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Blocked {
    pub name: String,
    /// The folder it goes to, relative to the game folder.
    pub folder: String,
    pub sha1: String,
    pub project: i64,
    pub file: i64,
    /// Where the user can download it.
    pub url: String,
    /// The matching local file, once found.
    pub local: Option<PathBuf>,
}

/// A version ready to install: its manifest and the files to bring.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub pack: Modpack,
    pub version: Version,
    pub blocked: Vec<Blocked>,
}

/// `resolveMods`: files without a URL need CurseForge.
pub fn plan(pack: &Modpack, version: Version) -> Result<Plan, Error> {
    let mut blocked = Vec::new();
    for file in &version.files {
        if file.server_only || !file.url.is_empty() {
            continue;
        }
        if file.curseforge_file <= 0 {
            return Err(bad(format!("Invalid manifest: There's no information available to download the file '{}'!", file.name)));
        }
        blocked.push(Blocked {
            name: file.name.clone(),
            folder: file.path.clone(),
            sha1: file.sha1.clone(),
            project: file.curseforge_project,
            file: file.curseforge_file,
            // Without the CurseForge API the project's slug is not known; this
            // address redirects to the project (D-040).
            url: format!("https://www.curseforge.com/projects/{}", file.curseforge_project),
            local: None,
        });
    }
    Ok(Plan { pack: pack.clone(), version, blocked })
}

/// `BlockedModsDialog::checkValidPath`'s lax compare: case and the
/// separators `-+._` do not matter.
fn lax(name: &str) -> String {
    let lower: String = name.to_lowercase().chars().map(|c| if "-+._".contains(c) { ' ' } else { c }).collect();
    lower.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn files_in(dir: &Path, recursive: bool, out: &mut Vec<PathBuf>, seen: &mut Vec<PathBuf>) {
    let Ok(real) = dir.canonicalize() else { return };
    if seen.contains(&real) {
        return;
    }
    seen.push(real);
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        if path.is_file() {
            out.push(path);
        } else if recursive && path.is_dir() {
            files_in(&path, recursive, out, seen);
        }
    }
}

/// `BlockedModsDialog::scanPath` + `checkMatchHash`: files in `folders`
/// (with whether to look into subfolders) whose name looks like a blocked
/// file's and whose sha1 is the expected one.
pub fn find_blocked(blocked: &mut [Blocked], folders: &[(PathBuf, bool)]) {
    let (mut files, mut seen) = (Vec::new(), Vec::new());
    for (folder, recursive) in folders {
        files_in(folder, *recursive, &mut files, &mut seen);
    }
    for path in files {
        let file_name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let named = |b: &Blocked| b.name.to_lowercase() == file_name.to_lowercase() || lax(&b.name) == lax(&file_name);
        if !blocked.iter().any(|b| b.local.is_none() && named(b)) {
            continue;
        }
        if let Some(b) = blocked.iter_mut().find(|b| b.local.is_none() && b.sha1.is_empty() && b.name.to_lowercase() == file_name.to_lowercase()) {
            b.local = Some(path);
            continue;
        }
        let Ok(data) = std::fs::read(&path) else { continue };
        let hash = rl_net::checksum::digest_hex(Algorithm::Sha1, &data);
        if let Some(b) = blocked.iter_mut().find(|b| b.local.is_none() && b.sha1.eq_ignore_ascii_case(&hash)) {
            b.local = Some(path);
        }
    }
}

/// What a new instance gets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Request {
    pub name: String,
    /// `default`, or the key of the pack's installed logo.
    pub icon: String,
    pub group: Option<String>,
}

/// The game folder the files go to (`.minecraft`, which `gameRoot` uses
/// when there is no `minecraft`).
const GAME: &str = ".minecraft";

/// `createInstance`: the components Prism sets, in order: Minecraft
/// (important), then each mod loader target.
pub fn components(version: &Version) -> Result<(String, Vec<(String, String)>), Error> {
    let minecraft = version.targets.iter().find(|t| t.kind == "game" && t.name == "minecraft").map(|t| t.version.clone());
    // Prism makes an instance without Minecraft, which cannot start (D-040).
    let minecraft = minecraft.ok_or_else(|| bad("The pack names no Minecraft version"))?;
    let mut loaders: Vec<(String, String)> = Vec::new();
    for target in version.targets.iter().filter(|t| t.kind == "modloader") {
        let uid = match target.name.as_str() {
            "forge" => "net.minecraftforge",
            "fabric" => "net.fabricmc.fabric-loader",
            "neoforge" => "net.neoforged",
            "quilt" => "org.quiltmc.quilt-loader",
            _ => continue,
        };
        // `setComponentVersion` on a component already there changes its version.
        match loaders.iter_mut().find(|(u, _)| u == uid) {
            Some(existing) => existing.1 = target.version.clone(),
            None => loaders.push((uid.to_owned(), target.version.clone())),
        }
    }
    Ok((minecraft, loaders))
}

/// Rewrites the components of a created instance (more than the one loader
/// [`VanillaCreate`] knows, or `important` ones).
pub(crate) fn write_components(instance: &Path, list: &[(String, String, bool)]) -> Result<(), Error> {
    use rl_instance::pack::{ComponentEntry, PackProfileFile};
    let components = list.iter().map(|(uid, version, important)| ComponentEntry { uid: uid.clone(), version: version.clone(), important: *important, ..Default::default() }).collect();
    let pack = PackProfileFile { components };
    rl_config::fsx::atomic_write(&instance.join("mmc-pack.json"), &pack.to_bytes())?;
    Ok(())
}

pub struct Ftb {
    pub job: Arc<NetJob>,
    /// [`API`], without a trailing `/`.
    pub base: String,
}

impl Ftb {
    async fn get(&self, url: &str) -> Result<Vec<u8>, Error> {
        match self.job.run(vec![Download::new(url, Sink::Memory)], None, CancellationToken::new()).await.remove(0)? {
            DownloadOutcome::Memory(bytes) => Ok(bytes),
            _ => Err(bad("FTB's response could not be understood")),
        }
    }

    /// `ListModel::request`: the ids of all packs.
    pub async fn list(&self) -> Result<Vec<i64>, Error> {
        parse_list(&self.get(&format!("{}/modpack/all", self.base)).await?)
    }

    /// `requestPack`. `None` = a pack without versions, which Prism leaves out.
    pub async fn pack(&self, id: i64) -> Result<Option<Modpack>, Error> {
        let pack = parse_modpack(&self.get(&format!("{}/modpack/{id}", self.base)).await?)?;
        Ok(Some(pack).filter(|p| !p.versions.is_empty()))
    }

    /// `requestLogo`: the `square` art, in `cache` (Prism's
    /// `cache/FTBPacks/logos`), downloaded unless it is there.
    pub async fn logo(&self, pack: &Modpack, cache: &Path) -> Option<PathBuf> {
        // `data()` asks for every square art; the first request takes the entry.
        let art = pack.art.iter().find(|a| a.kind == "square")?;
        let path = cache.join(&pack.safe_name);
        if !path.is_file() {
            let d = Download::new(&art.url, Sink::File(path.clone()));
            self.job.run(vec![d], None, CancellationToken::new()).await.remove(0).ok()?;
        }
        Some(path)
    }

    /// `executeTask` + `onManifestDownloadSucceeded` + `resolveMods`: the
    /// version named `version` of the pack.
    pub async fn prepare(&self, pack: &Modpack, version: &str) -> Result<Plan, Error> {
        let info = pack.versions.iter().find(|v| v.name == version).ok_or_else(|| bad(format!("Failed to find pack version {version}")))?;
        let data = self.get(&format!("{}/modpack/{}/{}", self.base, pack.id, info.id)).await?;
        let manifest = parse_version(&data).map_err(|e| bad(format!("Could not understand pack manifest:\n{e}")))?;
        plan(pack, manifest)
    }

    /// `createInstance` + `downloadPack` + `copyBlockedMods`. Blocked files
    /// without a local copy are left out: the caller asked the user first.
    pub async fn install(&self, data: &Path, plan: &Plan, request: &Request, progress: &dyn Fn(usize, usize)) -> Result<Created, Error> {
        let (minecraft, loaders) = components(&plan.version)?;
        let staging = Staging::new(data)?;
        let game = staging.path().join(GAME);
        std::fs::create_dir_all(&game)?;
        let target = |folder: &str, name: &str| {
            let joined = format!("{folder}/{name}");
            safe_path(&joined).map(|p| game.join(p)).map_err(|_| bad(format!("Blocked path traversal in {joined}")))
        };
        let files: Vec<(&VersionFile, PathBuf)> =
            plan.version.files.iter().filter(|f| !f.server_only && !f.url.is_empty()).map(|f| Ok((f, target(&f.path, &f.name)?))).collect::<Result<_, Error>>()?;
        let copies: Vec<(&Blocked, PathBuf)> = plan.blocked.iter().filter(|b| b.local.is_some()).map(|b| Ok((b, target(&b.folder, &b.name)?))).collect::<Result<_, Error>>()?;
        // "FTB blocks multiple requests at a time": one after the other.
        for (done, (file, path)) in files.iter().enumerate() {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let d = Download::new(&file.url, Sink::File(path.clone()));
            let d = if file.sha1.is_empty() { d } else { d.checksum(Algorithm::Sha1, &file.sha1) };
            self.job.run(vec![d], None, CancellationToken::new()).await.remove(0).map_err(|e| bad(format!("{}: {e}", file.name)))?;
            progress(done + 1, files.len());
        }
        for (blocked, path) in copies {
            if let (Some(local), Some(parent)) = (&blocked.local, path.parent()) {
                std::fs::create_dir_all(parent)?;
                // Prism logs a failed copy and goes on.
                let _ = std::fs::copy(local, &path);
            }
        }
        let name = request.name.clone();
        let create = VanillaCreate {
            minecraft_version: minecraft.clone(),
            loader: loaders.first().cloned(),
            name: name.clone(),
            icon_key: if request.icon.is_empty() { "default".into() } else { request.icon.clone() },
            group: request.group.clone(),
            managed: Some(ManagedPack {
                kind: "ftb".into(),
                id: plan.pack.id.to_string(),
                name: plan.pack.name.clone(),
                version_id: plan.version.id.to_string(),
                version_name: plan.version.name.clone(),
            }),
        };
        let id = staging.free_id(&name);
        let instance = staging.commit(&id, &create)?;
        if loaders.len() > 1 {
            let mut list = vec![("net.minecraft".to_owned(), minecraft, true)];
            list.extend(loaders.into_iter().map(|(uid, v)| (uid, v, false)));
            write_components(&instance, &list)?;
        }
        Ok(Created { id, name, optional: 0 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) const PACK: &str = r#"{"id":79,"name":"FTB Skies 2","synopsis":"Sky","description":"**Big**","type":"modpack","featured":true,"installs":5,"plays":9,"updated":1700000000,"refreshed":1700000001,
        "art":[{"id":1,"url":"https://cdn/x.webp","type":"square","width":256,"height":256,"compressed":false,"sha1":"","size":10,"updated":1}],
        "authors":[{"id":1,"name":"FTB","type":"team","website":"","updated":1}],
        "versions":[{"id":100,"name":"1.0.0","type":"release","updated":1,"specs":{"id":1,"minimum":4096,"recommended":6144}},{"id":101,"name":"1.1.0","type":"beta","updated":2,"specs":{"id":2,"minimum":4096,"recommended":6144}}],
        "tags":[{"id":1,"name":"Skyblock"}]}"#;

    #[test]
    fn modpacks() {
        let pack = parse_modpack(PACK.as_bytes()).unwrap();
        assert_eq!((pack.id, pack.name.as_str(), pack.safe_name.as_str()), (79, "FTB Skies 2", "ftbskies2.png"));
        assert_eq!((pack.installs, pack.plays, pack.refreshed), (5, 9, 1700000001));
        assert_eq!(pack.versions.iter().map(|v| v.name.as_str()).collect::<Vec<_>>(), ["1.0.0", "1.1.0"]);
        assert_eq!(pack.art[0].kind, "square");
        // Every listed key is required, except `refreshed` and `size`.
        let without = |key: &str| PACK.replace(&format!("\"{key}\":"), "\"x\":");
        for key in ["synopsis", "featured", "art", "tags", "website"] {
            assert!(parse_modpack(without(key).as_bytes()).is_err(), "{key}");
        }
        assert!(parse_modpack(without("refreshed").as_bytes()).is_ok());
        assert!(parse_modpack(PACK.replace("\"installs\":5", "\"installs\":5.5").as_bytes()).is_err());
        assert_eq!(parse_list(br#"{"packs":[79,"x",3]}"#).unwrap(), [79, 0, 3]);
    }

    pub(crate) const VERSION: &str = r#"{"id":101,"parent":79,"name":"1.1.0","type":"beta","installs":1,"plays":2,"updated":3,
        "specs":{"id":2,"minimum":4096,"recommended":6144},
        "targets":[{"id":1,"type":"modloader","name":"neoforge","version":"21.1.77","updated":1},{"id":2,"type":"game","name":"minecraft","version":"1.21.1","updated":1}],
        "files":[{"id":1,"type":"mod","path":"./mods/","name":"a.jar","version":"1","url":"https://x/a.jar","sha1":"","size":1,"clientonly":false,"serveronly":false,"optional":false,"updated":1},
                 {"id":2,"type":"mod","path":"./mods/","name":"cf.jar","version":"1","sha1":"aa","size":1,"clientonly":false,"serveronly":false,"optional":false,"updated":1,"curseforge":{"project":238222,"file":5000}},
                 {"id":3,"type":"mod","path":"./mods/","name":"server.jar","version":"1","sha1":"","size":1,"clientonly":false,"serveronly":true,"optional":false,"updated":1}]}"#;

    #[test]
    fn versions_and_blocked_files() {
        let version = parse_version(VERSION.as_bytes()).unwrap();
        assert_eq!(version.files[1].curseforge_project, 238222);
        assert_eq!(version.files[0].curseforge_file, 0);
        let (minecraft, loaders) = components(&version).unwrap();
        assert_eq!((minecraft.as_str(), loaders), ("1.21.1", vec![("net.neoforged".to_owned(), "21.1.77".to_owned())]));
        let pack = parse_modpack(PACK.as_bytes()).unwrap();
        let plan = plan(&pack, version.clone()).unwrap();
        // The server-only file is not needed; the CurseForge one is blocked.
        assert_eq!(plan.blocked.len(), 1);
        assert_eq!((plan.blocked[0].name.as_str(), plan.blocked[0].url.as_str()), ("cf.jar", "https://www.curseforge.com/projects/238222"));
        // A file with neither a URL nor a CurseForge file fails the install.
        let mut broken = version;
        broken.files[1].curseforge_file = 0;
        let err = super::plan(&pack, broken).unwrap_err().to_string();
        assert!(err.contains("There's no information available to download the file 'cf.jar'"), "{err}");
    }

    #[test]
    fn sorting_and_filter() {
        let pack = |name: &str, plays, installs| Modpack { name: name.into(), plays, installs, ..Default::default() };
        let mut packs = vec![pack("b 10", 1, 3), pack("b 9", 3, 1), pack("A", 2, 2)];
        sort(&mut packs, Sorting::ByPlays);
        assert_eq!(packs.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["b 9", "A", "b 10"]);
        sort(&mut packs, Sorting::ByInstalls);
        assert_eq!(packs[0].name, "b 10");
        sort(&mut packs, Sorting::ByName);
        assert_eq!(packs.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["A", "b 9", "b 10"]);
        assert!(matches("FTB Skies", " skies ") && matches("x", "") && !matches("x", "y"));
        assert_eq!(natural_compare("pack 02", "pack 2", true), Ordering::Less);
        assert_eq!(natural_compare("a10", "a9", true), Ordering::Greater);
    }

    #[test]
    fn blocked_files_are_found_by_name_and_hash() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub/Cool_Mod-1.0.jar"), b"abc").unwrap();
        std::fs::write(dir.path().join("other.jar"), b"abc").unwrap();
        std::fs::write(dir.path().join("plain.jar"), b"zzz").unwrap();
        let sha1 = rl_net::checksum::digest_hex(Algorithm::Sha1, b"abc");
        let blocked = |name: &str, sha1: &str| Blocked { name: name.into(), sha1: sha1.into(), ..Default::default() };
        let mut list = vec![blocked("cool-mod-1.0.jar", &sha1), blocked("plain.jar", ""), blocked("wrong.jar", "00")];
        find_blocked(&mut list, &[(dir.path().to_owned(), false)]);
        // Not recursive: the cool mod is in a subfolder.
        assert_eq!(list[0].local, None);
        assert_eq!(list[1].local.as_deref(), Some(dir.path().join("plain.jar").as_path()));
        find_blocked(&mut list, &[(dir.path().to_owned(), true)]);
        assert_eq!(list[0].local.as_deref(), Some(dir.path().join("sub/Cool_Mod-1.0.jar").as_path()));
        assert_eq!(list[2].local, None);
    }
}
