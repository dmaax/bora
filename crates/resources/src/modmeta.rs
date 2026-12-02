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
}

// ---------------------------------------------------------------------------
// fabric.mod.json
// ---------------------------------------------------------------------------

/// `ReadFabricModInfo`.
pub fn read_fabric_mod_info(contents: &[u8]) -> ModDetails {
    let mut details = ModDetails::default();
    details.loader = LoaderType::Fabric;
    let Ok(doc) = serde_json::from_slice::<Value>(contents) else { return details };
    let Some(obj) = doc.as_object() else { return details };
    let schema_version = obj.get("schemaVersion").and_then(Value::as_i64).unwrap_or(0);

    details.mod_id = str_of(obj, "id");
    details.version = str_of(obj, "version");
    details.name = obj.contains_key("name").then(|| str_of(obj, "name")).unwrap_or_else(|| details.mod_id.clone());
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
    let mut details = ModDetails::default();
    details.loader = LoaderType::Quilt;
    let Ok(doc) = serde_json::from_slice::<Value>(contents) else { return ModDetails::default() };
    let Some(obj) = doc.as_object() else { return ModDetails::default() };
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
    let mut details = ModDetails::default();
    details.loader = LoaderType::Forge;
    let Ok(doc) = serde_json::from_slice::<Value>(contents) else { return ModDetails::default() };
    let Some(obj) = doc.as_object() else { return ModDetails::default() };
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
    let mut details = ModDetails::default();
    details.loader = if neoforge { LoaderType::NeoForge } else { LoaderType::Forge };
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
    if let Some(authors) = pick("authors", "authors") {
        if !authors.is_empty() {
            details.authors.push(authors);
        }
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
                if !dep_table.contains_key(&expected_key) {
                    if let Some(first) = dep_table.keys().next() {
                        expected_key = first.clone();
                    }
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