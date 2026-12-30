//! A CurseForge pack's `manifest.json`: port of Prism 12.0.0
//! `modplatform/flame/PackManifest.cpp` (`loadManifest`, version 1).

use std::collections::BTreeMap;

use serde_json::Value;

use crate::Error;

/// `Flame::File`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    pub project_id: i64,
    pub file_id: i64,
    /// NOTE: the opposite to 'optional'
    pub required: bool,
}

/// `Flame::Modloader`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModLoader {
    pub id: String,
    pub primary: bool,
}

/// `Flame::Manifest`
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Manifest {
    pub minecraft: String,
    pub mod_loaders: Vec<ModLoader>,
    /// `recommendedRam`, MiB; 0 = none.
    pub recommended_ram: i64,
    pub name: String,
    pub version: String,
    pub author: String,
    /// By file id (`QMap<int, Flame::File>`: sorted, a repeated id once).
    pub files: BTreeMap<i64, File>,
    pub overrides: String,
}

fn bad(what: impl std::fmt::Display) -> Error {
    Error::Pack(what.to_string())
}

/// `Flame::loadManifest`
pub fn parse(data: &[u8]) -> Result<Manifest, Error> {
    let v: Value = serde_json::from_slice(data).map_err(bad)?;
    let text = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).map(str::to_owned);
    if text(&v, "manifestType").ok_or_else(|| bad("manifestType is missing"))? != "minecraftModpack" {
        return Err(bad("Not a modpack manifest!"));
    }
    match v.get("manifestVersion").and_then(Value::as_i64) {
        Some(1) => {}
        Some(other) => return Err(bad(format!("Unknown manifest version ({other})"))),
        None => return Err(bad("manifestVersion is missing")),
    }
    let minecraft = v.get("minecraft").filter(|m| m.is_object()).ok_or_else(|| bad("minecraft is missing"))?;
    let mut mod_loaders = Vec::new();
    for loader in minecraft.get("modLoaders").and_then(Value::as_array).into_iter().flatten() {
        let id = text(loader, "id").ok_or_else(|| bad("a mod loader has no id"))?;
        mod_loaders.push(ModLoader { id, primary: loader.get("primary").and_then(Value::as_bool).unwrap_or(false) });
    }
    let mut files = BTreeMap::new();
    for file in v.get("files").and_then(Value::as_array).into_iter().flatten() {
        let int = |key: &str| file.get(key).and_then(Value::as_i64).ok_or_else(|| bad(format!("a file has no {key}")));
        let file = File { project_id: int("projectID")?, file_id: int("fileID")?, required: file.get("required").and_then(Value::as_bool).unwrap_or(true) };
        files.insert(file.file_id, file);
    }
    Ok(Manifest {
        minecraft: text(minecraft, "version").ok_or_else(|| bad("the Minecraft version is missing"))?,
        mod_loaders,
        recommended_ram: minecraft.get("recommendedRam").and_then(Value::as_i64).unwrap_or(0),
        name: text(&v, "name").unwrap_or_else(|| "Unnamed".into()),
        version: text(&v, "version").unwrap_or_default(),
        author: text(&v, "author").unwrap_or_else(|| "Anonymous".into()),
        files,
        overrides: text(&v, "overrides").unwrap_or_else(|| "overrides".into()),
    })
}

/// `createInstance`'s loader loop: (type, component uid, version); the last
/// known one wins, unknown ones are skipped (Prism warns).
pub fn loader(manifest: &Manifest) -> Option<(&'static str, &'static str, String)> {
    let mut found = None;
    for loader in &manifest.mod_loaders {
        let id = loader.id.as_str();
        found = if let Some(v) = id.strip_prefix("neoforge-") {
            // this is a mess for curseforge
            Some(("neoforge", "net.neoforged", v.strip_prefix("1.20.1-").unwrap_or(v).to_owned()))
        } else if let Some(v) = id.strip_prefix("forge-") {
            Some(("forge", "net.minecraftforge", v.to_owned()))
        } else if let Some(v) = id.strip_prefix("fabric-") {
            Some(("fabric", "net.fabricmc.fabric-loader", v.to_owned()))
        } else if let Some(v) = id.strip_prefix("quilt-") {
            Some(("quilt", "org.quiltmc.quilt-loader", v.to_owned()))
        } else {
            continue;
        };
    }
    found
}

/// "Hack to correct some 'special sauce'...": trailing dots removed.
pub fn minecraft(manifest: &Manifest) -> &str {
    manifest.minecraft.trim_end_matches('.')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifests_are_read_like_prism() {
        let m = parse(
            br#"{"manifestType":"minecraftModpack","manifestVersion":1,"minecraft":{"version":"1.20.1..","modLoaders":[{"id":"neoforge-1.20.1-47.1.84","primary":true}],"recommendedRam":6144},
            "files":[{"projectID":2,"fileID":20},{"projectID":1,"fileID":10,"required":false},{"projectID":3,"fileID":20}]}"#,
        )
        .unwrap();
        assert_eq!((m.name.as_str(), m.author.as_str(), m.overrides.as_str()), ("Unnamed", "Anonymous", "overrides"));
        assert_eq!(minecraft(&m), "1.20.1");
        assert_eq!(m.recommended_ram, 6144);
        assert_eq!(loader(&m), Some(("neoforge", "net.neoforged", "47.1.84".into())));
        // A repeated file id is there once, the last one.
        assert_eq!(m.files.values().map(|f| (f.project_id, f.required)).collect::<Vec<_>>(), [(1, false), (3, true)]);
        assert!(parse(br#"{"manifestType":"other","manifestVersion":1,"minecraft":{"version":"1"}}"#).is_err());
        assert!(parse(br#"{"manifestType":"minecraftModpack","manifestVersion":2,"minecraft":{"version":"1"}}"#).is_err());
        let m = parse(br#"{"manifestType":"minecraftModpack","manifestVersion":1,"minecraft":{"version":"1.12.2","modLoaders":[{"id":"forge-14.23.5.2860"},{"id":"rift-1"}]}}"#).unwrap();
        assert_eq!(loader(&m), Some(("forge", "net.minecraftforge", "14.23.5.2860".into())));
    }
}
