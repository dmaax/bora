//! ATLauncher modpacks: port of Prism 12.0.0's `modplatform/atlauncher/*`
//! (`ATLPackIndex.cpp`, `ATLPackManifest.cpp`, `ATLShareCode.cpp`,
//! [`install`] = `ATLPackInstallTask.cpp`) and of the models of
//! `ui/pages/modplatform/atlauncher/*` (`AtlListModel.cpp`'s pack list and
//! logos, `AtlFilterModel.cpp`'s search and sorting, [`optional`] =
//! `AtlOptionalModDialog.cpp`'s selection rules).
//!
//! Everything is downloaded from ATLauncher's CDN
//! (`BuildConfig.ATL_DOWNLOAD_SERVER_URL`); share codes come from its API
//! (`BuildConfig.ATL_API_BASE_URL`). Neither needs a credential.

pub mod install;
pub mod optional;

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bora_net::{Download, DownloadOutcome, NetJob, Sink};
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

use crate::Error;

/// `BuildConfig.ATL_DOWNLOAD_SERVER_URL`
pub const DOWNLOAD: &str = "https://download.nodecdn.net/containers/atl/";
/// `BuildConfig.ATL_API_BASE_URL`
pub const API: &str = "https://api.atlauncher.com/v1/";

type Obj = Map<String, Value>;

pub(crate) fn bad(what: impl std::fmt::Display) -> Error {
    Error::Pack(what.to_string())
}

// `Json::require*` and `QJsonValue::to*` over an object.

fn req<'a>(o: &'a Obj, key: &str) -> Result<&'a Value, Error> {
    o.get(key).ok_or_else(|| bad(format!("'{key}' is missing")))
}

fn req_str(o: &Obj, key: &str) -> Result<String, Error> {
    req(o, key)?.as_str().map(str::to_owned).ok_or_else(|| bad(format!("'{key}' is not a string")))
}

/// `requireIsType<int>`: a number without a fractional part.
fn req_int(o: &Obj, key: &str) -> Result<i64, Error> {
    let n = req(o, key)?.as_f64().ok_or_else(|| bad(format!("'{key}' is not a number")))?;
    if n.fract() != 0.0 {
        return Err(bad(format!("'{key}' is not an integer")));
    }
    Ok(n as i64)
}

fn req_bool(o: &Obj, key: &str) -> Result<bool, Error> {
    req(o, key)?.as_bool().ok_or_else(|| bad(format!("'{key}' is not a boolean")))
}

fn req_obj<'a>(o: &'a Obj, key: &str) -> Result<&'a Obj, Error> {
    req(o, key)?.as_object().ok_or_else(|| bad(format!("'{key}' is not an object")))
}

fn req_arr<'a>(o: &'a Obj, key: &str) -> Result<&'a Vec<Value>, Error> {
    req(o, key)?.as_array().ok_or_else(|| bad(format!("'{key}' is not an array")))
}

fn as_obj<'a>(v: &'a Value, what: &str) -> Result<&'a Obj, Error> {
    v.as_object().ok_or_else(|| bad(format!("{what} is not an object")))
}

/// `toString("")`: only strings convert.
fn text(o: &Obj, key: &str) -> String {
    o.get(key).and_then(Value::as_str).unwrap_or_default().to_owned()
}

/// `toBool()`: only `true` is true.
fn flag(o: &Obj, key: &str) -> bool {
    o.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// `QString::toObject()` of a missing or other value is empty.
fn object_or_empty(o: &Obj, key: &str) -> Obj {
    o.get(key).and_then(Value::as_object).cloned().unwrap_or_default()
}

fn document(data: &[u8]) -> Result<Value, Error> {
    serde_json::from_slice(data).map_err(|e| bad(e.to_string()))
}

/// The `[^A-Za-z0-9]` characters removed (`PackInstallTask`'s `m_packSafeName`).
pub fn safe_name(name: &str) -> String {
    name.chars().filter(char::is_ascii_alphanumeric).collect()
}

// ---------------------------------------------------------------- pack index

/// `ATLauncher::PackType`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PackType {
    #[default]
    Public,
    Private,
}

/// `ATLauncher::IndexedVersion`
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IndexedVersion {
    pub version: String,
    pub minecraft: String,
}

/// `ATLauncher::IndexedPack`
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IndexedPack {
    pub id: i64,
    pub position: i64,
    pub name: String,
    pub kind: PackType,
    pub versions: Vec<IndexedVersion>,
    pub system: bool,
    pub description: String,
    /// The logo's file name: the name without `[^A-Za-z0-9]`, lowercase, `.png`.
    pub safe_name: String,
}

/// `ATLauncher::loadIndexedPack`
pub fn load_indexed_pack(obj: &Obj) -> Result<IndexedPack, Error> {
    let name = req_str(obj, "name")?;
    let versions = req_arr(obj, "versions")?
        .iter()
        .map(|v| {
            let v = as_obj(v, "version")?;
            Ok(IndexedVersion { version: req_str(v, "version")?, minecraft: req_str(v, "minecraft")? })
        })
        .collect::<Result<_, Error>>()?;
    Ok(IndexedPack {
        id: req_int(obj, "id")?,
        position: req_int(obj, "position")?,
        kind: if req_str(obj, "type")? == "private" { PackType::Private } else { PackType::Public },
        versions,
        system: flag(obj, "system"),
        description: text(obj, "description"),
        safe_name: format!("{}.png", safe_name(&name).to_lowercase()),
        name,
    })
}

/// `Atl::ListModel::requestFinished`: the packs the page shows — public ones
/// with a published version that are not "system" packs (Vanilla, …). One
/// broken pack fails the list, as in Prism (which then shows nothing).
pub fn parse_index(data: &[u8]) -> Result<Vec<IndexedPack>, Error> {
    let doc = document(data)?;
    // `QJsonDocument::array()` of an object is empty.
    let empty = Vec::new();
    let mut out = Vec::new();
    for raw in doc.as_array().unwrap_or(&empty) {
        let pack = load_indexed_pack(raw.as_object().unwrap_or(&Obj::new()))
            .map_err(|e| bad(format!("Error while reading pack manifest from ATLauncher: {e}")))?;
        if pack.versions.is_empty() || pack.kind != PackType::Public || pack.system {
            continue;
        }
        out.push(pack);
    }
    Ok(out)
}

/// `AtlListModel`'s tool tip: long descriptions are cut.
pub fn tooltip(description: &str) -> String {
    let chars: Vec<char> = description.chars().collect();
    if chars.len() <= 100 {
        return description.to_owned();
    }
    // `edit.left(edit.lastIndexOf("<br>")).left(edit.lastIndexOf(" "))` on the
    // first 97 characters: both positions are found in those (`left` of -1
    // keeps everything).
    let edit = &chars[..97];
    let last = |pat: &[char]| edit.windows(pat.len()).rposition(|w| w == pat).unwrap_or(edit.len());
    let keep = last(&['<', 'b', 'r', '>']).min(last(&[' ']));
    edit[..keep].iter().collect::<String>() + "..."
}

/// `Atl::FilterModel::Sorting`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sorting {
    #[default]
    ByPopularity,
    ByName,
    ByGameVersion,
}

impl Sorting {
    /// The sort box's entries, in its order (the keys of a `QMap`).
    pub const ALL: [(&'static str, Sorting); 3] =
        [("Sort by Game Version", Sorting::ByGameVersion), ("Sort by Name", Sorting::ByName), ("Sort by Popularity", Sorting::ByPopularity)];
}

/// `QChar::isDigit` for what pack names hold.
fn digit(c: Option<char>) -> bool {
    c.is_some_and(|c| c.is_ascii_digit())
}

/// `StringUtils::naturalCompare(s1, s2, Qt::CaseSensitive)`, which this page
/// uses (not the `QCollator` of the instance list).
pub fn natural_compare(s1: &str, s2: &str) -> Ordering {
    let (a, b): (Vec<char>, Vec<char>) = (s1.chars().collect(), s2.chars().collect());
    let at = |s: &[char], i: usize| s.get(i).copied();
    let one = |c: Option<char>| c.map(String::from).unwrap_or_default();
    let (mut l1, mut l2) = (0, 0);
    while l1 <= a.len() && l2 <= b.len() {
        let mut c1 = at(&a, l1);
        while c1.is_some_and(char::is_whitespace) {
            l1 += 1;
            c1 = at(&a, l1);
        }
        let mut c2 = at(&b, l2);
        while c2.is_some_and(char::is_whitespace) {
            l2 += 1;
            c2 = at(&b, l2);
        }
        if digit(c1) && digit(c2) {
            while c1 == Some('0') {
                l1 += 1;
                c1 = at(&a, l1);
            }
            while c2 == Some('0') {
                l2 += 1;
                c2 = at(&b, l2);
            }
            let (mut la1, mut la2, mut current) = (l1, l2, Ordering::Equal);
            let (mut x1, mut x2) = (c1, c2);
            while la1 <= a.len() && la2 <= b.len() {
                let (d1, d2) = (digit(x1), digit(x2));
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
                    current = x1.cmp(&x2);
                }
                la1 += 1;
                la2 += 1;
                x1 = at(&a, la1);
                x2 = at(&b, la2);
            }
            if current != Ordering::Equal {
                return current;
            }
        }
        match bora_instance::sort::locale_cmp(&one(c1), &one(c2)) {
            Ordering::Equal => {}
            other => return other,
        }
        l1 += 1;
        l2 += 1;
    }
    // `QString::compare`: UTF-16 code units.
    s1.encode_utf16().cmp(s2.encode_utf16())
}

/// `Atl::FilterModel::filterAcceptsRow`: `#<id>` finds a pack by its id,
/// anything else is part of the name, ignoring case.
pub fn matches(pack: &IndexedPack, term: &str) -> bool {
    let term = term.trim();
    if term.is_empty() {
        return true;
    }
    if let Some(id) = term.strip_prefix('#') {
        return pack.id.to_string() == id;
    }
    pack.name.to_lowercase().contains(&term.to_lowercase())
}

/// The packs the page shows for a search term, in the order of the sorting.
/// The view sorts its column in descending order (`QHeaderView`'s default
/// indicator), so `lessThan` reads backwards: most popular (lowest
/// position) first, names A to Z, newest Minecraft first.
pub fn filter<'a>(packs: &'a [IndexedPack], term: &str, sorting: Sorting) -> Vec<&'a IndexedPack> {
    let mut out: Vec<&IndexedPack> = packs.iter().filter(|p| matches(p, term)).collect();
    let minecraft = |p: &IndexedPack| bora_meta::version::Version::new(p.versions.first().map(|v| v.minecraft.as_str()).unwrap_or_default());
    match sorting {
        Sorting::ByPopularity => out.sort_by_key(|p| p.position),
        Sorting::ByName => out.sort_by(|a, b| natural_compare(&a.name, &b.name)),
        Sorting::ByGameVersion => out.sort_by_key(|p| std::cmp::Reverse(minecraft(p))),
    }
    out
}

// ---------------------------------------------------------------- manifest

/// `ATLauncher::ModType` (<https://wiki.atlauncher.com/mod_types>).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ModType {
    /// Also what a mod without `extractTo` / `decompType` gets.
    #[default]
    Root,
    Forge,
    Jar,
    Mods,
    Flan,
    Dependency,
    Ic2Lib,
    DenLib,
    Coremods,
    Mcpc,
    Plugins,
    Extract,
    Decomp,
    TexturePack,
    ResourcePack,
    ShaderPack,
    TexturePackExtract,
    ResourcePackExtract,
    Millenaire,
    Unknown,
}

/// `parseModType`
pub fn parse_mod_type(raw: &str) -> ModType {
    match raw {
        "root" => ModType::Root,
        "forge" => ModType::Forge,
        "jar" => ModType::Jar,
        "mods" => ModType::Mods,
        "flan" => ModType::Flan,
        "dependency" | "depandency" => ModType::Dependency,
        "ic2lib" => ModType::Ic2Lib,
        "denlib" => ModType::DenLib,
        "coremods" => ModType::Coremods,
        "mcpc" => ModType::Mcpc,
        "plugins" => ModType::Plugins,
        "extract" => ModType::Extract,
        "decomp" => ModType::Decomp,
        "texturepack" => ModType::TexturePack,
        "resourcepack" => ModType::ResourcePack,
        "shaderpack" => ModType::ShaderPack,
        "texturepackextract" => ModType::TexturePackExtract,
        "resourcepackextract" => ModType::ResourcePackExtract,
        "millenaire" => ModType::Millenaire,
        _ => ModType::Unknown,
    }
}

/// `ATLauncher::DownloadType`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DownloadType {
    Server,
    Browser,
    Direct,
    #[default]
    Unknown,
}

/// `parseDownloadType`
pub fn parse_download_type(raw: &str) -> DownloadType {
    match raw {
        "server" => DownloadType::Server,
        "browser" => DownloadType::Browser,
        "direct" => DownloadType::Direct,
        _ => DownloadType::Unknown,
    }
}

/// The loaders `loadVersionLoader` accepts (`ModPlatform::ModLoaderType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LoaderType {
    #[default]
    None,
    NeoForge,
    Forge,
    Fabric,
}

impl LoaderType {
    /// `getModLoaderAsString`
    pub fn as_str(self) -> &'static str {
        match self {
            LoaderType::None => "",
            LoaderType::NeoForge => "neoforge",
            LoaderType::Forge => "forge",
            LoaderType::Fabric => "fabric",
        }
    }

    /// The component it becomes (`PackInstallTask::install`).
    pub fn uid(self) -> Option<&'static str> {
        match self {
            LoaderType::None => None,
            LoaderType::NeoForge => Some("net.neoforged"),
            LoaderType::Forge => Some("net.minecraftforge"),
            LoaderType::Fabric => Some("net.fabricmc.fabric-loader"),
        }
    }
}

/// `ATLauncher::VersionLoader`
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VersionLoader {
    pub kind: LoaderType,
    pub latest: bool,
    pub recommended: bool,
    pub choose: bool,
    pub version: String,
}

/// `ATLauncher::VersionLibrary`
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VersionLibrary {
    pub url: String,
    pub file: String,
    pub server: String,
    pub md5: String,
    pub download: DownloadType,
    pub download_raw: String,
}

/// `ATLauncher::VersionMod`
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VersionMod {
    pub name: String,
    pub version: String,
    pub url: String,
    pub file: String,
    pub md5: String,
    pub download: DownloadType,
    pub download_raw: String,
    pub kind: ModType,
    pub kind_raw: String,
    pub extract_to: ModType,
    pub extract_to_raw: String,
    pub extract_folder: String,
    pub decomp_type: ModType,
    pub decomp_type_raw: String,
    pub decomp_file: String,
    pub description: String,
    pub optional: bool,
    pub recommended: bool,
    pub selected: bool,
    pub hidden: bool,
    pub library: bool,
    pub group: String,
    pub depends: Vec<String>,
    pub colour: String,
    pub warning: String,
    pub client: bool,
    /// `hidden || library`
    pub effectively_hidden: bool,
}

/// `ATLauncher::VersionConfigs`
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VersionConfigs {
    pub filesize: i64,
    pub sha1: String,
}

/// `ATLauncher::VersionMessages`
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VersionMessages {
    pub install: String,
    pub update: String,
}

/// `ATLauncher::VersionKeep` / `VersionDelete`: `target` uses `%s%` for `/`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PathRule {
    pub base: String,
    pub target: String,
}

/// `ATLauncher::VersionKeeps` / `VersionDeletes`
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PathRules {
    pub files: Vec<PathRule>,
    pub folders: Vec<PathRule>,
}

/// `PackVersionMainClass` / `PackVersionExtraArguments`: a value that only
/// counts when the mod named in `depends` is part of the pack.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Depending {
    pub value: String,
    pub depends: String,
}

/// `ATLauncher::PackVersion`: a version's `Configs.json`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PackVersion {
    pub version: String,
    pub minecraft: String,
    pub no_configs: bool,
    pub main_class: Depending,
    pub extra_arguments: Depending,
    pub loader: VersionLoader,
    pub libraries: Vec<VersionLibrary>,
    pub mods: Vec<VersionMod>,
    pub configs: VersionConfigs,
    pub colours: BTreeMap<String, String>,
    pub warnings: BTreeMap<String, String>,
    pub messages: VersionMessages,
    pub keeps: PathRules,
    pub deletes: PathRules,
}

/// `loadVersionLoader`: only Forge, NeoForge and Fabric are known; an empty
/// type is no loader.
fn load_loader(obj: &Obj) -> Result<VersionLoader, Error> {
    let mut p = VersionLoader { choose: flag(obj, "choose"), ..Default::default() };
    let metadata = req_obj(obj, "metadata")?;
    p.latest = flag(metadata, "latest");
    p.recommended = flag(metadata, "recommended");
    let kind = req_str(obj, "type")?;
    if kind.is_empty() {
        return Ok(p);
    }
    (p.kind, p.version) = match kind.as_str() {
        "neoforge" => (LoaderType::NeoForge, text(metadata, "version")),
        "forge" => (LoaderType::Forge, text(metadata, "version")),
        "fabric" => (LoaderType::Fabric, text(metadata, "loader")),
        _ => return Err(bad(format!("unknown launcher: {kind}"))),
    };
    Ok(p)
}

fn load_library(obj: &Obj) -> Result<VersionLibrary, Error> {
    let download_raw = req_str(obj, "download")?;
    Ok(VersionLibrary {
        url: req_str(obj, "url")?,
        file: req_str(obj, "file")?,
        md5: req_str(obj, "md5")?,
        download: parse_download_type(&download_raw),
        download_raw,
        server: text(obj, "server"),
    })
}

/// `loadVersionMod`
fn load_mod(obj: &Obj) -> Result<VersionMod, Error> {
    let mut p = VersionMod {
        name: req_str(obj, "name")?,
        version: req_str(obj, "version")?,
        url: req_str(obj, "url")?,
        file: req_str(obj, "file")?,
        md5: text(obj, "md5"),
        download_raw: req_str(obj, "download")?,
        kind_raw: req_str(obj, "type")?,
        ..Default::default()
    };
    p.download = parse_download_type(&p.download_raw);
    p.kind = parse_mod_type(&p.kind_raw);
    // Forge detection relies on the type being "forge"; some packs use "jar".
    if p.name == "Minecraft Forge" && p.kind == ModType::Jar {
        p.kind_raw = "forge".into();
        p.kind = ModType::Forge;
    }
    if obj.contains_key("extractTo") {
        p.extract_to_raw = req_str(obj, "extractTo")?;
        p.extract_to = parse_mod_type(&p.extract_to_raw);
        p.extract_folder = text(obj, "extractFolder").replace("%s%", "/");
    }
    if obj.contains_key("decompType") {
        p.decomp_type_raw = req_str(obj, "decompType")?;
        p.decomp_type = parse_mod_type(&p.decomp_type_raw);
        p.decomp_file = req_str(obj, "decompFile")?;
    }
    p.description = text(obj, "description");
    p.optional = flag(obj, "optional");
    p.recommended = flag(obj, "recommended");
    p.selected = flag(obj, "selected");
    p.hidden = flag(obj, "hidden");
    p.library = flag(obj, "library");
    p.group = text(obj, "group");
    if obj.contains_key("depends") {
        for d in req_arr(obj, "depends")? {
            p.depends.push(d.as_str().ok_or_else(|| bad("'depends' holds a value that is not a string"))?.to_owned());
        }
    }
    p.colour = text(obj, "colour");
    p.warning = text(obj, "warning");
    p.client = flag(obj, "client");
    p.effectively_hidden = p.hidden || p.library;
    Ok(p)
}

fn load_rules(obj: &Obj) -> Result<PathRules, Error> {
    let list = |key: &str| -> Result<Vec<PathRule>, Error> {
        if !obj.contains_key(key) {
            return Ok(Vec::new());
        }
        req_arr(obj, key)?
            .iter()
            .map(|v| {
                let v = as_obj(v, key)?;
                Ok(PathRule { base: req_str(v, "base")?, target: req_str(v, "target")? })
            })
            .collect()
    };
    Ok(PathRules { files: list("files")?, folders: list("folders")? })
}

/// `ATLauncher::loadVersion`
pub fn load_version(obj: &Obj) -> Result<PackVersion, Error> {
    let mut v = PackVersion { version: req_str(obj, "version")?, minecraft: req_str(obj, "minecraft")?, no_configs: flag(obj, "noConfigs"), ..Default::default() };
    if obj.contains_key("mainClass") {
        let main = req_obj(obj, "mainClass")?;
        v.main_class = Depending { value: text(main, "mainClass"), depends: text(main, "depends") };
    }
    if obj.contains_key("extraArguments") {
        let args = req_obj(obj, "extraArguments")?;
        v.extra_arguments = Depending { value: text(args, "arguments"), depends: text(args, "depends") };
    }
    if obj.contains_key("loader") {
        v.loader = load_loader(req_obj(obj, "loader")?)?;
    }
    if obj.contains_key("libraries") {
        v.libraries = req_arr(obj, "libraries")?.iter().map(|l| load_library(as_obj(l, "library")?)).collect::<Result<_, _>>()?;
    }
    if obj.contains_key("mods") {
        v.mods = req_arr(obj, "mods")?.iter().map(|m| load_mod(as_obj(m, "mod")?)).collect::<Result<_, _>>()?;
    }
    if obj.contains_key("configs") {
        let configs = req_obj(obj, "configs")?;
        v.configs = VersionConfigs { filesize: req_int(configs, "filesize")?, sha1: req_str(configs, "sha1")? };
    }
    // `Json::requireString(value, "colour")` names the value, it is not a key.
    for (key, value) in object_or_empty(obj, "colours") {
        v.colours.insert(key, value.as_str().ok_or_else(|| bad("colour is not a string"))?.to_owned());
    }
    for (key, value) in object_or_empty(obj, "warnings") {
        v.warnings.insert(key, value.as_str().ok_or_else(|| bad("warning is not a string"))?.to_owned());
    }
    let messages = object_or_empty(obj, "messages");
    v.messages = VersionMessages { install: text(&messages, "install"), update: text(&messages, "update") };
    v.keeps = load_rules(&object_or_empty(obj, "keeps"))?;
    v.deletes = load_rules(&object_or_empty(obj, "deletes"))?;
    Ok(v)
}

/// `PackInstallTask::onDownloadSucceeded`'s parse of `Configs.json`.
pub fn parse_version(data: &[u8]) -> Result<PackVersion, Error> {
    let doc = document(data).map_err(|e| bad(format!("Could not understand pack manifest:\n{e}")))?;
    // `v.object()` of an array is empty.
    load_version(doc.as_object().unwrap_or(&Obj::new())).map_err(|e| bad(format!("Could not understand pack manifest:\n{e}")))
}

// ---------------------------------------------------------------- share codes

/// `ATLauncher::ShareCodeMod`
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ShareCodeMod {
    pub selected: bool,
    pub name: String,
}

/// `ATLauncher::ShareCode`
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ShareCode {
    pub pack: String,
    pub version: String,
    pub mods: Vec<ShareCodeMod>,
}

/// `ATLauncher::ShareCodeResponse`
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ShareCodeResponse {
    pub error: bool,
    pub code: i64,
    pub message: String,
    pub data: ShareCode,
}

/// `ATLauncher::loadShareCodeResponse`
pub fn load_share_code_response(obj: &Obj) -> Result<ShareCodeResponse, Error> {
    let mut r = ShareCodeResponse { error: req_bool(obj, "error")?, code: req_int(obj, "code")?, ..Default::default() };
    if obj.get("message").is_some_and(|m| !m.is_null()) {
        r.message = req_str(obj, "message")?;
    }
    if !r.error {
        let data = req_obj(obj, "data")?;
        let optional = req_arr(req_obj(data, "mods")?, "optional")?;
        let mods = optional
            .iter()
            .map(|m| {
                let m = as_obj(m, "mod")?;
                Ok(ShareCodeMod { selected: req_bool(m, "selected")?, name: req_str(m, "name")? })
            })
            .collect::<Result<_, Error>>()?;
        r.data = ShareCode { pack: req_str(data, "pack")?, version: req_str(data, "version")?, mods };
    }
    Ok(r)
}

/// `AtlOptionalModListModel::shareCodeSuccess`: the share code, or why it
/// cannot be used (Prism only logs it).
pub fn parse_share_code(data: &[u8]) -> Result<ShareCode, Error> {
    let doc = document(data)?;
    let response = load_share_code_response(doc.as_object().unwrap_or(&Obj::new()))
        .map_err(|e| bad(format!("Error while reading response from ATLauncher: {e}")))?;
    if response.error {
        return Err(bad(format!("ATLauncher API Response Error: {}", response.message)));
    }
    Ok(response.data)
}

// ---------------------------------------------------------------- client

/// Percent-encoding of a URL path part.
pub(crate) fn encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

pub struct Atl {
    pub job: Arc<NetJob>,
    /// [`DOWNLOAD`], with its trailing `/`.
    pub download: String,
    /// [`API`], with its trailing `/`.
    pub api: String,
}

impl Atl {
    pub fn new(job: Arc<NetJob>) -> Atl {
        Atl { job, download: DOWNLOAD.into(), api: API.into() }
    }

    pub(crate) async fn get(&self, url: &str) -> Result<Vec<u8>, Error> {
        match self.job.run(vec![Download::new(url, Sink::Memory)], None, CancellationToken::new()).await.remove(0)? {
            DownloadOutcome::Memory(bytes) => Ok(bytes),
            _ => Err(bad("ATLauncher's response could not be understood")),
        }
    }

    /// `Atl::ListModel::request`: `launcher/json/packsnew.json`.
    pub async fn packs(&self) -> Result<Vec<IndexedPack>, Error> {
        parse_index(&self.get(&format!("{}launcher/json/packsnew.json", self.download)).await?)
    }

    /// `PackInstallTask::executeTask`: `packs/<safe name>/versions/<version>/Configs.json`.
    pub async fn manifest(&self, pack_name: &str, version: &str) -> Result<PackVersion, Error> {
        let url = format!("{}packs/{}/versions/{}/Configs.json", self.download, safe_name(pack_name), encode(version));
        parse_version(&self.get(&url).await?)
    }

    /// `AtlOptionalModListModel::useShareCode`: `share-codes/<code>`.
    pub async fn share_code(&self, code: &str) -> Result<ShareCode, Error> {
        let code = code.trim();
        if code.is_empty() {
            return Err(bad("No share code specified!"));
        }
        parse_share_code(&self.get(&format!("{}share-codes/{}", self.api, encode(code))).await?)
    }

    /// `Atl::ListModel::requestLogo`: `launcher/images/<safe name>` into
    /// `cache` (Prism's `cache/ATLauncherPacks/logos`), unless it is there.
    pub async fn logo(&self, pack: &IndexedPack, cache: &Path) -> Option<PathBuf> {
        let name = &pack.safe_name;
        if name.is_empty() || name.contains(['/', '\\']) || name.starts_with('.') {
            return None;
        }
        let path = cache.join(name);
        if !path.is_file() {
            let d = Download::new(format!("{}launcher/images/{}", self.download, encode(name)), Sink::File(path.clone()));
            self.job.run(vec![d], None, CancellationToken::new()).await.remove(0).ok()?;
        }
        Some(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack(id: i64, position: i64, name: &str, minecraft: &str) -> IndexedPack {
        IndexedPack { id, position, name: name.into(), versions: vec![IndexedVersion { version: "1".into(), minecraft: minecraft.into() }], ..Default::default() }
    }

    #[test]
    fn index() {
        let data = br#"[
            {"id":1,"position":3,"name":"Sky Factory 4!","type":"public","versions":[{"version":"4.2.4","minecraft":"1.12.2"}],"description":"d"},
            {"id":2,"position":1,"name":"Vanilla Minecraft","type":"public","system":true,"versions":[{"version":"1","minecraft":"1.21"}]},
            {"id":3,"position":2,"name":"Secret","type":"private","versions":[{"version":"1","minecraft":"1.21"}]},
            {"id":4,"position":4,"name":"Unreleased","type":"public","versions":[]},
            {"id":5,"position":5,"name":"Semi","type":"semipublic","versions":[{"version":"1","minecraft":"1.7.10"}]}
        ]"#;
        let packs = parse_index(data).unwrap();
        // "semipublic" is not "private": shown.
        assert_eq!(packs.iter().map(|p| p.id).collect::<Vec<_>>(), [1, 5]);
        assert_eq!(packs[0].safe_name, "skyfactory4.png");
        assert_eq!(packs[0].description, "d");
        assert_eq!(packs[1].description, "");
        // One broken pack fails the list; an object is no list.
        assert!(parse_index(br#"[{"id":1.5,"position":1,"name":"x","type":"public","versions":[]}]"#).is_err());
        assert!(parse_index(br#"[{"id":1,"position":1,"type":"public","versions":[]}]"#).is_err());
        assert!(parse_index(br#"{"id":1}"#).unwrap().is_empty());
        assert!(parse_index(b"<html>").is_err());
    }

    #[test]
    fn search_and_sorting() {
        let packs = [pack(10, 2, "Pack 10", "1.12.2"), pack(9, 3, "pack 9", "1.20.1"), pack(2, 1, "Pack 2", "1.7.10")];
        let ids = |list: Vec<&IndexedPack>| list.iter().map(|p| p.id).collect::<Vec<_>>();
        assert_eq!(ids(filter(&packs, "", Sorting::ByPopularity)), [2, 10, 9]);
        assert_eq!(ids(filter(&packs, "", Sorting::ByGameVersion)), [9, 10, 2]);
        // Numbers compare as numbers; lower case first (the locale's order).
        assert_eq!(ids(filter(&packs, "", Sorting::ByName)), [9, 2, 10]);
        assert_eq!(ids(filter(&packs, " PACK 1 ", Sorting::ByPopularity)), [10]);
        assert_eq!(ids(filter(&packs, "#9", Sorting::ByPopularity)), [9]);
        assert!(filter(&packs, "#pack", Sorting::ByPopularity).is_empty());
        assert_eq!(Sorting::ALL.map(|(label, _)| label), ["Sort by Game Version", "Sort by Name", "Sort by Popularity"]);
    }

    #[test]
    fn natural_order() {
        assert_eq!(natural_compare("a2", "a10"), Ordering::Less);
        assert_eq!(natural_compare("a010", "a9"), Ordering::Greater);
        // Leading zeros and spaces are skipped, then the plain comparison decides.
        assert_eq!(natural_compare("a02", "a2"), Ordering::Less);
        assert_eq!(natural_compare("a b", "ab"), Ordering::Less);
        assert_eq!(natural_compare("abc", "abc"), Ordering::Equal);
    }

    #[test]
    fn tooltips() {
        assert_eq!(tooltip("short"), "short");
        let long = format!("{}<br>{}", "word ".repeat(10), "x".repeat(100));
        assert_eq!(tooltip(&long), format!("{}...", "word ".repeat(9) + "word"));
        // The last space is looked for before the cut at "<br>".
        let long = format!("{}<br>{}", "x".repeat(10), "y ".repeat(60));
        assert_eq!(tooltip(&long), "x".repeat(10) + "...");
    }

    #[test]
    fn manifest() {
        let data = br#"{
            "version":"1.0.0","minecraft":"1.12.2","noConfigs":true,
            "mainClass":{"mainClass":"net.minecraft.launchwrapper.Launch","depends":"LiteLoader"},
            "extraArguments":{"arguments":"--tweakClass=a.B","depends":""},
            "loader":{"type":"forge","choose":false,"metadata":{"version":"14.23.5.2860","recommended":true}},
            "libraries":[{"url":"libraries/a.jar","file":"a.jar","md5":"00","download":"server","server":"com/x/a/1.0/a.jar"}],
            "mods":[
                {"name":"Minecraft Forge","version":"1","url":"u","file":"f.jar","download":"direct","type":"jar","client":true},
                {"name":"E","version":"1","url":"u","file":"e.zip","md5":"aa","download":"browser","type":"extract","extractTo":"mods","extractFolder":"%s%x%s%","optional":true,"depends":["A"],"colour":"red","warning":"w"},
                {"name":"D","version":"1","url":"u","file":"d.zip","download":"server","type":"decomp","decompType":"coremods","decompFile":"x/y.jar","library":true},
                {"name":"T","version":"1","url":"u","file":"t.zip","download":"weird","type":"depandency"}
            ],
            "configs":{"filesize":12,"sha1":"ab"},
            "colours":{"red":"ff0000"},
            "warnings":{"w":"careful"},
            "messages":{"install":"hi"},
            "keeps":{"files":[{"base":"root","target":"a%s%b"}]},
            "deletes":{"folders":[{"base":"config","target":"x%s%"}]}
        }"#;
        let v = parse_version(data).unwrap();
        assert_eq!((v.version.as_str(), v.minecraft.as_str(), v.no_configs), ("1.0.0", "1.12.2", true));
        assert_eq!(v.main_class, Depending { value: "net.minecraft.launchwrapper.Launch".into(), depends: "LiteLoader".into() });
        assert_eq!(v.loader, VersionLoader { kind: LoaderType::Forge, recommended: true, version: "14.23.5.2860".into(), ..Default::default() });
        assert_eq!(v.libraries[0].server, "com/x/a/1.0/a.jar");
        assert_eq!(v.libraries[0].download, DownloadType::Server);
        // "Minecraft Forge" of type "jar" is Forge.
        assert_eq!((v.mods[0].kind, v.mods[0].kind_raw.as_str()), (ModType::Forge, "forge"));
        let e = &v.mods[1];
        assert_eq!((e.kind, e.extract_to, e.extract_folder.as_str(), e.download), (ModType::Extract, ModType::Mods, "/x/", DownloadType::Browser));
        assert_eq!((e.depends.clone(), e.colour.as_str(), e.optional, e.client), (vec!["A".to_owned()], "red", true, false));
        let d = &v.mods[2];
        assert_eq!((d.decomp_type, d.decomp_file.as_str(), d.effectively_hidden, d.md5.as_str()), (ModType::Coremods, "x/y.jar", true, ""));
        assert_eq!((v.mods[3].kind, v.mods[3].download), (ModType::Dependency, DownloadType::Unknown));
        // Defaults: Root.
        assert_eq!(v.mods[0].extract_to, ModType::Root);
        assert_eq!(v.configs, VersionConfigs { filesize: 12, sha1: "ab".into() });
        assert_eq!(v.colours["red"], "ff0000");
        assert_eq!(v.warnings["w"], "careful");
        assert_eq!(v.messages, VersionMessages { install: "hi".into(), update: String::new() });
        assert_eq!(v.keeps.files, [PathRule { base: "root".into(), target: "a%s%b".into() }]);
        assert_eq!(v.deletes.folders, [PathRule { base: "config".into(), target: "x%s%".into() }]);

        // Fabric's version is "loader"; an empty type is no loader; others fail.
        let loader = |l: &str| parse_version(format!(r#"{{"version":"1","minecraft":"1","loader":{l}}}"#).as_bytes());
        let fabric = loader(r#"{"type":"fabric","choose":true,"metadata":{"loader":"0.16.5","version":"x"}}"#).unwrap().loader;
        assert_eq!((fabric.kind, fabric.version.as_str(), fabric.choose), (LoaderType::Fabric, "0.16.5", true));
        assert_eq!(loader(r#"{"type":"","metadata":{"latest":true}}"#).unwrap().loader.kind, LoaderType::None);
        assert!(loader(r#"{"type":"quilt","metadata":{}}"#).unwrap_err().to_string().contains("unknown launcher: quilt"));
        assert!(loader(r#"{"type":"forge"}"#).is_err());
        // Required fields.
        assert!(parse_version(br#"{"version":"1"}"#).unwrap_err().to_string().starts_with("invalid modpack: Could not understand pack manifest:\n"));
        assert!(parse_version(br#"{"version":"1","minecraft":"1","mods":[{"name":"a"}]}"#).is_err());
        assert!(parse_version(br#"{"version":"1","minecraft":"1","colours":{"a":1}}"#).is_err());
        assert!(parse_version(br#"{"version":"1","minecraft":"1","configs":{"sha1":"x"}}"#).is_err());
        // A mod's md5 may be missing.
        assert!(parse_version(br#"{"version":"1","minecraft":"1","mods":[{"name":"a","version":"1","url":"u","file":"f","download":"direct","type":"mods"}]}"#).is_ok());
    }

    #[test]
    fn share_codes() {
        let ok = br#"{"error":false,"code":200,"message":null,"data":{"pack":"SkyFactory4","version":"4.2.4","mods":{"optional":[{"name":"A","selected":true},{"name":"B","selected":false}]}}}"#;
        let code = parse_share_code(ok).unwrap();
        assert_eq!((code.pack.as_str(), code.version.as_str()), ("SkyFactory4", "4.2.4"));
        assert_eq!(code.mods[1], ShareCodeMod { selected: false, name: "B".into() });
        let err = parse_share_code(br#"{"error":true,"code":404,"message":"Share code not found"}"#).unwrap_err();
        assert!(err.to_string().contains("Share code not found"), "{err}");
        assert!(parse_share_code(br#"{"error":false,"code":200,"data":{"pack":"x","version":"1","mods":{}}}"#).is_err());
        assert!(parse_share_code(br#"{"error":false,"code":200,"message":1,"data":{}}"#).is_err());
    }

    #[test]
    fn safe_names() {
        assert_eq!(safe_name("Sky Factory 4!"), "SkyFactory4");
        assert_eq!(encode("1.0 b/c"), "1.0%20b%2Fc");
    }
}
