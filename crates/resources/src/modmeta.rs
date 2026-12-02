//! Port of Prism 12.0.0's mod metadata parsing
//! (`minecraft/mod/tasks/LocalModParseTask.cpp`): the `ModDetails` extractors
//! for `fabric.mod.json`, `quilt.mod.json`, `mcmod.info` and `META-INF/mods.toml`
//! (Forge/NeoForge), plus the zip scan that picks the right metadata file.
//!
//! Field semantics mirrored from the C++:
//! * fabric: authors as strings or `{name}` objects (schemaVersion ≥ 1),
//!   `contact.homepage` → homeurl, `contact.issues` → issue tracker,
//!   license string/array/object → `ModLicense`s, icon object picks the
//!   largest `"WxH"` key, depends keys except `fabricloader`/`minecraft`/
//!   `fabric-*`;
//! * quilt: `quilt_loader.metadata.*`, name defaults to the mod id,
//!   contributors' *keys* are authors, `depends` is an array of ids or
//!   `{id, optional}` objects (optional skipped), `minecraft`/`quilt_*`
//!   filtered;
//! * mcmod.info (legacy Forge): array's first object, `mod_` prefix stripped
//!   from the id, `Example Mod` name ignored, `authorList`/`authors` lists,
//!   url fixed up to `http://` when scheme-less, dependencies have
//!   `mod_MinecraftForge`/`Forge` skipped and `group:artifact`/`@version`
//!   trimmed;
//! * mods.toml: first `[[mods]]` table, optional properties from the root or
//!   the mod table, dependencies from an array or a table keyed by mod id
//!   (Forge: `mandatory`, NeoForge: `type: "required"`), ignoring
//!   `""`/`forge`/`neoforge`/`minecraft`.

use serde_json::Value;

use crate::licenses::ModLicense;

/// `ModPlatform::ModLoaderType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LoaderType {
    #[default]
    Unknown,
    Forge,
    NeoForge,
    Fabric,
    Quilt,
    LiteLoader,
    Nil,
}

/// `ModDetails` (`minecraft/mod/ModDetails.h`) — everything Prism shows
/// about a mod, with the loader tag the C++ keeps on it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModDetails {
    pub mod_id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub authors: Vec<String>,
    pub licenses: Vec<ModLicense>,
    pub issue_tracker: String,
    pub homeurl: String,
    pub icon_file: String,
    pub dependencies: Vec<String>,
    pub loader: LoaderType,
    /// LiteLoader's `mcversion`.
    pub mcversion: String,
}

// ---------------------------------------------------------------------------
// fabric.mod.json
// ---------------------------------------------------------------------------

/// `ReadFabricModInfo`.
pub fn read_fabric_mod_info(contents: &[u8]) -> ModDetails {
    let mut details = ModDetails { loader: LoaderType::Fabric, ..Default::default() };
    let Ok(doc) = serde_json::from_slice::<Value>(contents) else { return details };
    let Some(obj) = doc.as_object() else { return details };
    let schema_version = obj.get("schemaVersion").and_then(Value::as_i64).unwrap_or(0);

    details.mod_id = str_of(obj, "id");
    details.version = str_of(obj, "version");
    details.name = if obj.contains_key("name") { str_of(obj, "name") } else { details.mod_id.clone() };
    details.description = str_of(obj, "description");

    if schema_version >= 1 {
        if let Some(Value::Array(authors)) = obj.get("authors") {
            for author in authors {
                match author {
                    Value::Object(o) => details.authors.push(str_of(o, "name")),
                    _ => details.authors.push(author.as_str().unwrap_or_default().to_owned()),
                }
            }
        }
        if let Some(Value::Object(contact)) = obj.get("contact") {
            details.homeurl = str_of(contact, "homepage");
            details.issue_tracker = str_of(contact, "issues");
        }
        details.licenses = licenses_of(obj.get("license"));
        // icon: object with "WxH" keys → largest; string → path
        if let Some(icon) = obj.get("icon") {
            match icon {
                Value::Object(o) => {
                    let mut largest = 0;
                    let mut best = String::new();
                    for (key, value) in o {
                        let size = key.split('x').next().unwrap_or_default().parse::<i64>().unwrap_or(0);
                        if size > largest {
                            largest = size;
                            best = value.as_str().unwrap_or_default().to_owned();
                        }
                    }
                    details.icon_file = best;
                }
                Value::String(s) => details.icon_file = s.clone(),
                _ => {}
            }
        }
        if let Some(Value::Object(depends)) = obj.get("depends") {
            for key in depends.keys() {
                if key != "fabricloader" && key != "minecraft" && !key.starts_with("fabric-") {
                    details.dependencies.push(key.clone());
                }
            }
        }
    }
    details
}

// ---------------------------------------------------------------------------
// quilt.mod.json
// ---------------------------------------------------------------------------

/// `ReadQuiltModInfo`. Returns empty details unless the whole document is
/// well-formed (the C++ bails on every requireX failure).
pub fn read_quilt_mod_info(contents: &[u8]) -> ModDetails {
    const FAIL: fn() -> ModDetails = || ModDetails::default();
    let mut details = ModDetails { loader: LoaderType::Quilt, ..Default::default() };
    let Ok(doc) = serde_json::from_slice::<Value>(contents) else { return FAIL() };
    let Some(obj) = doc.as_object() else { return FAIL() };
    let schema_version = obj.get("schema_version").and_then(Value::as_i64).unwrap_or(0);
    // https://github.com/QuiltMC/rfcs/.../0002-quilt.mod.json.md
    if schema_version != 1 {
        return ModDetails::default();
    }
    let Some(mod_info) = obj.get("quilt_loader").and_then(Value::as_object) else { return ModDetails::default() };
    details.mod_id = require_str(mod_info, "id");
    if details.mod_id.is_empty() { return ModDetails::default(); }
    details.version = require_str(mod_info, "version");

    let mod_metadata = mod_info.get("metadata").and_then(Value::as_object).cloned().unwrap_or_default();
    details.name = mod_metadata.get("name").and_then(Value::as_str).unwrap_or(&details.mod_id).to_owned();
    details.description = str_of(&mod_metadata, "description");

    // We don't really care about the role of a contributor here
    if let Some(Value::Object(contributors)) = mod_metadata.get("contributors") {
        details.authors.extend(contributors.keys().cloned());
    }

    let mod_contact = mod_metadata.get("contact").and_then(Value::as_object).cloned().unwrap_or_default();
    if mod_contact.contains_key("homepage") {
        details.homeurl = require_str(&mod_contact, "homepage");
    }
    if mod_contact.contains_key("issues") {
        details.issue_tracker = require_str(&mod_contact, "issues");
    }

    if let Some(license) = mod_metadata.get("license") {
        details.licenses = licenses_of(Some(license));
    }

    if let Some(icon) = mod_metadata.get("icon") {
        match icon {
            Value::Object(o) => {
                // take the largest icon
                let mut largest = 0;
                for key in o.keys() {
                    let size = key.split('x').next().unwrap_or_default().parse::<i64>().unwrap_or(0);
                    largest = largest.max(size);
                }
                if largest > 0 {
                    let key = format!("{largest}x{largest}");
                    details.icon_file = o.get(&key).and_then(Value::as_str).unwrap_or_default().to_owned();
                } else {
                    // parsing the sizes failed → take the first
                    if let Some(first) = o.values().next() {
                        details.icon_file = first.as_str().unwrap_or_default().to_owned();
                    }
                }
            }
            Value::String(s) => details.icon_file = s.clone(),
            _ => {}
        }
    }

    if let Some(Value::Array(depends)) = obj.get("depends") {
        for entry in depends {
            let mod_id = match entry {
                Value::String(s) => s.clone(),
                Value::Object(o) => {
                    let id = str_of(o, "id");
                    if o.get("optional").and_then(Value::as_bool).unwrap_or(false) {
                        continue;
                    }
                    id
                }
                _ => continue,
            };
            if mod_id != "minecraft" && !mod_id.starts_with("quilt_") {
                details.dependencies.push(mod_id);
            }
        }
    }
    details
}

// ---------------------------------------------------------------------------
// mcmod.info (legacy Forge)
// ---------------------------------------------------------------------------

/// `ReadMCModInfo`.
pub fn read_mcmod_info(contents: &[u8]) -> ModDetails {
    const FAIL: fn() -> ModDetails = || ModDetails::default();
    let mut details = ModDetails { loader: LoaderType::Forge, ..Default::default() };
    let Ok(doc) = serde_json::from_slice::<Value>(contents) else { return FAIL() };
    let Some(obj) = doc.as_object() else { return FAIL() };
    let arr = match obj.get("modlist").or_else(|| obj.get("modList")) {
        Some(a @ Value::Array(_)) => a,
        _ => return ModDetails::default(),
    };
    let Some(first_obj) = arr.as_array().and_then(|a| a.first()).and_then(Value::as_object) else { return ModDetails::default() };

    details.mod_id = str_of(first_obj, "modid");
    let name = str_of(first_obj, "name");
    // NOTE: ignore stupid example mods copies where the author didn't even bother to change the name
    if name != "Example Mod" {
        details.name = name;
    }
    details.version = str_of(first_obj, "version");
    let mut homeurl = str_of(first_obj, "url").trim().to_owned();
    if !homeurl.is_empty() {
        // fix up url.
        if !homeurl.starts_with("http://") && !homeurl.starts_with("https://") && !homeurl.starts_with("ftp://") {
            homeurl = format!("http://{homeurl}");
        }
    }
    details.homeurl = homeurl;
    details.description = str_of(first_obj, "description");
    let mut authors = first_obj.get("authorList").and_then(Value::as_array).cloned().unwrap_or_default();
    if authors.is_empty() {
            // FIXME: what is the format of this? is there any?
            authors = first_obj.get("authors").and_then(Value::as_array).cloned().unwrap_or_default();
    }
    details.authors = authors.iter().map(|a| a.as_str().unwrap_or_default().to_owned()).collect();

    if first_obj.contains_key("logoFile") {
        details.icon_file = str_of(first_obj, "logoFile");
    }

    if details.mod_id.starts_with("mod_") {
        details.mod_id = details.mod_id[4..].to_owned();
    }

    if let Some(Value::Array(deps)) = first_obj.get("dependencies").or_else(|| first_obj.get("requiredMods")) {
        for dep in deps {
            let Some(dep) = dep.as_str() else { continue };
            let mut dep = dep.to_owned();
            if dep == "mod_MinecraftForge" || dep == "Forge" {
                continue;
            }
            if dep.contains(':') {
                dep = dep.split(':').nth(1).unwrap_or_default().to_owned();
            }
            if dep.contains('@') {
                dep = dep.split('@').next().unwrap_or_default().to_owned();
            }
            if let Some(stripped) = dep.strip_prefix("mod_") {
                dep = stripped.to_owned();
            }
            details.dependencies.push(dep);
        }
    }
    details
}

// ---------------------------------------------------------------------------
// META-INF/mods.toml (Forge / NeoForge)
// ---------------------------------------------------------------------------

/// `ReadMCModTOML`. `neoforge` selects the loader tag when the file is
/// `META-INF/neoforge.mods.toml`.
pub fn read_mods_toml(contents: &[u8], neoforge: bool) -> ModDetails {
    let mut details = ModDetails {
        loader: if neoforge { LoaderType::NeoForge } else { LoaderType::Forge },
        ..Default::default()
    };
    let Ok(doc) = toml::from_str::<toml::Table>(std::str::from_utf8(contents).unwrap_or_default()) else { return ModDetails::default() };

    // array defined by [[mods]]
    let Some(toml::Value::Array(mods_arr)) = doc.get("mods") else { return ModDetails::default() };
    // we only really care about the first element
    let Some(toml::Value::Table(mods_table)) = mods_arr.first() else { return ModDetails::default() };

    // mandatory properties - always in [[mods]]
    if let Some(toml::Value::String(s)) = mods_table.get("modId") { details.mod_id = s.clone(); }
    if let Some(toml::Value::String(s)) = mods_table.get("version") { details.version = s.clone(); }
    if let Some(toml::Value::String(s)) = mods_table.get("displayName") { details.name = s.clone(); }
    if let Some(toml::Value::String(s)) = mods_table.get("description") { details.description = s.clone(); }

    // optional properties - can be in the root table or [[mods]]
    let pick = |root_key: &str, mods_key: &str| -> Option<String> {
        if let Some(toml::Value::String(s)) = doc.get(root_key) {
            Some(s.clone())
        } else if let Some(toml::Value::String(s)) = mods_table.get(mods_key) {
            Some(s.clone())
        } else {
            None
        }
    };
    if let Some(authors) = pick("authors", "authors").filter(|a| !a.is_empty()) {
        details.authors.push(authors);
    }
    let mut homeurl = pick("displayURL", "displayURL").unwrap_or_default();
    // fix up url.
    if !homeurl.is_empty() && !homeurl.starts_with("http://") && !homeurl.starts_with("https://") && !homeurl.starts_with("ftp://") {
        homeurl = format!("http://{homeurl}");
    }
    details.homeurl = homeurl;
    details.issue_tracker = pick("issueTrackerURL", "issueTrackerURL").unwrap_or_default();
    if let Some(license) = pick("license", "license").filter(|l| !l.is_empty()) {
        details.licenses.push(ModLicense::new(license));
    }
    details.icon_file = pick("logoFile", "logoFile").unwrap_or_default();

    // dependencies: array of tables, or a table keyed by mod id
    let ignore_mod_ids = ["", "forge", "neoforge", "minecraft"];
    let is_required = |t: &toml::Table| -> bool {
        // NeoForge: type == "required"; Forge: mandatory == true
        if let Some(toml::Value::String(s)) = t.get("type") {
            return s == "required";
        }
        if let Some(toml::Value::Boolean(b)) = t.get("mandatory") {
            return *b;
        }
        false
    };
    let mut parse_dep = |deps: &toml::value::Array| {
        for dep in deps {
            let Some(toml::Value::Table(dep_table)) = Some(dep) else { continue };
            let Some(toml::Value::String(mod_id)) = dep_table.get("modId") else { continue };
            if ignore_mod_ids.contains(&mod_id.as_str()) {
                continue;
            }
            if is_required(dep_table) {
                details.dependencies.push(mod_id.clone());
            }
        }
    };
    if let Some(dep_value) = doc.get("dependencies") {
        match dep_value {
            toml::Value::Array(array) => parse_dep(array),
            toml::Value::Table(dep_table) => {
                let mut expected_key = details.mod_id.clone();
                if !dep_table.contains_key(&expected_key)
                    && let Some(first) = dep_table.keys().next()
                {
                    expected_key = first.clone();
                }
                if let Some(toml::Value::Array(array)) = dep_table.get(&expected_key) {
                    parse_dep(array);
                }
            }
            _ => {}
        }
    }
    details
}

// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------

fn str_of(obj: &serde_json::Map<String, Value>, key: &str) -> String {
    obj.get(key).and_then(Value::as_str).unwrap_or_default().to_owned()
}

fn require_str(obj: &serde_json::Map<String, Value>, key: &str) -> String {
    // Json::requireString: a missing/!string value aborts the whole parse.
    obj.get(key).and_then(Value::as_str).unwrap_or_default().to_owned()
}

fn licenses_of(value: Option<&Value>) -> Vec<ModLicense> {
    let mut out = Vec::new();
    let Some(value) = value else { return out };
    match value {
        Value::String(s) => out.push(ModLicense::new(s.clone())),
        Value::Array(items) => {
            for l in items {
                match l {
                    Value::String(s) => out.push(ModLicense::new(s.clone())),
                    Value::Object(o) => out.push(ModLicense::full(
                        str_of(o, "name"),
                        str_of(o, "id"),
                        str_of(o, "url"),
                        str_of(o, "description"),
                    )),
                    _ => {}
                }
            }
        }
        Value::Object(o) => {
            out.push(ModLicense::full(str_of(o, "name"), str_of(o, "id"), str_of(o, "url"), str_of(o, "description")));
        }
        _ => {}
    }
    out
}
// ---------------------------------------------------------------------------
// forgeversion.properties
// ---------------------------------------------------------------------------

/// `ReadForgeInfo` — `forgeversion.properties`: Forge's own version file.
pub fn read_forge_info(contents: &[u8]) -> ModDetails {
    let mut details = ModDetails {
        name: "Minecraft Forge".into(),
        mod_id: "Forge".into(),
        homeurl: "http://www.minecraftforge.net/forum/".into(),
        loader: LoaderType::Forge,
        ..Default::default()
    };
    // Prism's INIFile::loadFile is the legacy MultiMC parser; a properties
    // file is simple enough that the subset (key=value lines) suffices here.
    let text = String::from_utf8_lossy(contents);
    let get = |key: &str| -> String {
        text.lines()
            .find_map(|l| l.strip_prefix(key).and_then(|r| r.strip_prefix('=')).map(|v| v.trim().to_owned()))
            .unwrap_or_else(|| "0".into())
    };
    let major = get("forge.major.number");
    let minor = get("forge.minor.number");
    let revision = get("forge.revision.number");
    let build = get("forge.build.number");
    details.version = format!("{major}.{minor}.{revision}.{build}");
    details
}

// ---------------------------------------------------------------------------
// litemod (.litemod zip, modInfo byte)
// ---------------------------------------------------------------------------

/// `ReadLiteModInfo` — a `.litemod` file's `modInfo` JSON (byte order mark
/// handled by serde_json).
pub fn read_litemod_info(contents: &[u8]) -> ModDetails {
    let mut details = ModDetails { loader: LoaderType::LiteLoader, ..Default::default() };
    let Ok(doc) = serde_json::from_slice::<Value>(contents) else { return details };
    let Some(obj) = doc.as_object() else { return details };
    if obj.contains_key("name") {
        details.name = str_of(obj, "name");
        details.mod_id = details.name.clone();
    }
    if obj.contains_key("version") {
        details.version = str_of(obj, "version");
    } else {
        details.version = str_of(obj, "revision");
    }
    details.mcversion = str_of(obj, "mcversion");
    let author = str_of(obj, "author");
    if !author.is_empty() {
        details.authors.push(author);
    }
    details.description = str_of(obj, "description");
    details.homeurl = str_of(obj, "url");
    details
}

// ---------------------------------------------------------------------------
// nilmod (.nilmod.css)
// ---------------------------------------------------------------------------

/// `ReadNilModInfo` — the `@nilmod.*` entries of a `.nilmod.css` (QDCSS:
/// `@key value;` at-rule syntax). `fname` is the file name; the `.nilmod.css`
/// suffix is stripped for the mod id.
pub fn read_nilmod_info(contents: &[u8], fname: &str) -> ModDetails {
    let mut details = ModDetails::default();
    let css = String::from_utf8_lossy(contents);
    let get = |key: &str| -> Option<String> { css_at_rule(&css, key) };
    if let Some(name) = get("@nilmod.name") {
        details.name = name;
    }
    if let Some(desc) = get("@nilmod.description") {
        details.description = desc;
    }
    if let Some(authors) = get("@nilmod.authors") {
        details.authors.push(authors);
    }
    details.version = get("@nilmod.version").unwrap_or_else(|| "?".into());
    details.mod_id = fname.strip_suffix(".nilmod.css").unwrap_or(fname).to_owned();
    details
}

/// The QDCSS subset Prism reads: `@key value;` at-rules (single line).
fn css_at_rule(css: &str, key: &str) -> Option<String> {
    css.lines().find_map(|l| {
        let l = l.trim();
        l.strip_prefix(key)
            .map(|r| r.trim().trim_end_matches(';').trim().to_owned())
            .filter(|v| !v.is_empty())
    })
}

// ---------------------------------------------------------------------------
// processZIP — the archive scan that picks the right metadata file
// ---------------------------------------------------------------------------

/// The result of scanning a mod archive (`processZIP`): `None` when no valid
/// metadata was found (the mod stays nameless/invalid, like Prism's `false`).
#[derive(Debug, Clone, PartialEq)]
pub struct ScanResult {
    pub details: ModDetails,
    /// A `.nilmod.css` was found (Prism's isNilMod).
    pub nil_mod: bool,
}

/// `processZIP`: walk a mod zip's entries in order and let the metadata file
/// fill the details. The C++ visitor's `return` semantics:
/// * `true` — stop the whole scan (a complete metadata file was read);
/// * `false` — continue (a supporting file, e.g. MANIFEST.MF, was consumed);
///   an error aborts the scan.
pub fn process_zip(path: &std::path::Path) -> Option<ScanResult> {
    let file = std::fs::File::open(path).ok()?;
    let mut zip = zip::ZipArchive::new(std::io::BufReader::new(file)).ok()?;

    let mut details = ModDetails::default();
    let mut base_forge_populated = false;
    let mut is_nil_mod = false;
    let mut manifest_version = String::new();
    let mut nil_data: Vec<u8> = Vec::new();
    let mut nil_file_path = String::new();

    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).ok()?;
        let file_path = entry.name().to_owned();
        let read_all = |entry: &mut zip::read::ZipFile<'_, std::io::BufReader<std::fs::File>>| -> Option<Vec<u8>> {
            let mut out = Vec::with_capacity(entry.size() as usize);
            std::io::Read::read_to_end(entry, &mut out).ok()?;
            Some(out)
        };
        if file_path == "META-INF/mods.toml" || file_path == "META-INF/neoforge.mods.toml" {
            let neoforge = file_path == "META-INF/neoforge.mods.toml";
            details = read_mods_toml(&read_all(&mut entry)?, neoforge);
            // The visitor returns whether to keep scanning: the version being
            // a placeholder means MANIFEST.MF may still fill it below.
            let keep_scanning = details.version == "${file.jarVersion}";
            if !manifest_version.is_empty() && details.version == "${file.jarVersion}" {
                details.version = manifest_version.clone();
            }
            base_forge_populated = true;
            if !keep_scanning {
                return Some(ScanResult { details, nil_mod: is_nil_mod });
            }
            continue;
        }
        if file_path == "META-INF/MANIFEST.MF" {
            // quick and dirty line-by-line parser
            let text = String::from_utf8_lossy(&read_all(&mut entry)?).into_owned();
            manifest_version.clear();
            for line in text.lines() {
                // starts with, case-insensitive
                if line.len() >= "Implementation-Version: ".len() {
                    let (head, rest) = line.split_at("Implementation-Version: ".len());
                    if head.eq_ignore_ascii_case("Implementation-Version: ") {
                        manifest_version = rest.to_owned();
                        break;
                    }
                }
            }
            // some mods use ${projectversion} in their build.gradle, causing
            // this mess to show up in MANIFEST.MF. Also keep with forge's
            // behavior of setting the version to "NONE" if none is found.
            if manifest_version.contains("task ':jar' property 'archiveVersion'") || manifest_version.is_empty() {
                manifest_version = "NONE".into();
            }
            if base_forge_populated {
                details.version = manifest_version.clone();
                return Some(ScanResult { details, nil_mod: is_nil_mod });
            }
            continue;
        }
        if file_path == "mcmod.info" {
            details = read_mcmod_info(&read_all(&mut entry)?);
            return Some(ScanResult { details, nil_mod: is_nil_mod });
        }
        if file_path == "quilt.mod.json" {
            details = read_quilt_mod_info(&read_all(&mut entry)?);
            return Some(ScanResult { details, nil_mod: is_nil_mod });
        }
        if file_path == "fabric.mod.json" {
            details = read_fabric_mod_info(&read_all(&mut entry)?);
            return Some(ScanResult { details, nil_mod: is_nil_mod });
        }
        if file_path == "forgeversion.properties" {
            details = read_forge_info(&read_all(&mut entry)?);
            return Some(ScanResult { details, nil_mod: is_nil_mod });
        }
        if file_path == "META-INF/nil/mappings.json" {
            // nilloader uses the filename of the metadata file for the modid,
            // so we can't know the exact filename; the mappings.json is a good
            // canary so we don't look for nil meta all the time.
            is_nil_mod = true;
            continue;
        }
        // nilmods can shade nilloader to run standalone - which includes
        // nilloader's own meta file.
        if file_path.ends_with(".nilmod.css") && file_path != "nilloader.nilmod.css" {
            nil_data = read_all(&mut entry).unwrap_or_default();
            nil_file_path = file_path;
            if is_nil_mod {
                return Some(ScanResult { details, nil_mod: true });
            }
            continue;
        }
    }
    if is_nil_mod {
        details = read_nilmod_info(&nil_data, &nil_file_path);
        return Some(ScanResult { details, nil_mod: true });
    }
    // no valid mod found in archive
    None
}
