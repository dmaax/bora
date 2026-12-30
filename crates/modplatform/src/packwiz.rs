//! `<mods>/.index/<slug>.pw.toml`: packwiz metadata with Prism's extensions.

use std::path::{Path, PathBuf};

use toml::{Table, Value};

use crate::modrinth::{Project, Version};
use crate::{Error, safe_file_name};

/// What the launcher needs back from a metadata file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Metadata {
    pub path: PathBuf,
    pub name: String,
    pub file_name: String,
    pub side: String,
    /// `modrinth` or `curseforge`.
    pub provider: &'static str,
    pub project_id: String,
    pub version_id: String,
    pub version_number: String,
    pub loaders: Vec<String>,
    pub hash_format: String,
    pub hash: String,
    /// `download.url`
    pub url: String,
    /// Excluded from updates.
    pub locked: bool,
}

fn id(v: &Value) -> String {
    v.as_str().map(str::to_owned).or_else(|| v.as_integer().map(|i| i.to_string())).unwrap_or_default()
}

/// `V1::getIndexForMod`
pub fn read(path: &Path) -> Option<Metadata> {
    let t: Table = std::fs::read_to_string(path).ok()?.parse().ok()?;
    let text = |key: &str| t.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
    let download = t.get("download")?.as_table()?;
    let hash = |key: &str| download.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
    let loaders = t.get("x-prismlauncher-loaders").and_then(Value::as_array).into_iter().flatten();
    let update = t.get("update")?;
    let (provider, project_id, version_id) = match (update.get("curseforge"), update.get("modrinth")) {
        (Some(c), _) => ("curseforge", id(c.get("project-id")?), id(c.get("file-id")?)),
        (_, Some(m)) => ("modrinth", id(m.get("mod-id")?), id(m.get("version")?)),
        _ => return None,
    };
    Some(Metadata {
        path: path.to_owned(),
        name: text("name"),
        file_name: text("filename"),
        side: text("side"),
        provider,
        project_id,
        version_id,
        version_number: text("x-prismlauncher-version-number"),
        loaders: loaders.filter_map(Value::as_str).map(str::to_owned).collect(),
        hash_format: hash("hash-format"),
        hash: hash("hash"),
        url: hash("url"),
        locked: t.get("x-prismlauncher-lock-update").and_then(Value::as_bool).unwrap_or(false),
    })
}

pub fn read_all(index: &Path) -> Vec<Metadata> {
    let files = std::fs::read_dir(index).into_iter().flatten().flatten();
    files.map(|e| e.path()).filter(|p| p.to_string_lossy().ends_with(".pw.toml")).filter_map(|p| read(&p)).collect()
}

/// `V1::createModFormat` + `V1::updateModIndex`
pub fn write(index: &Path, project: &Project, version: &Version, locked: bool) -> Result<(), Error> {
    let s = |v: &str| Value::String(v.to_owned());
    let table = |entries: Vec<(&str, Value)>| Value::Table(entries.into_iter().map(|(k, v)| (k.to_owned(), v)).collect());
    let mut minecraft = version.minecraft.clone();
    minecraft.sort_by(|a, b| bora_meta::version::Version::new(a).cmp(&bora_meta::version::Version::new(b)).then_with(|| a.cmp(b)));
    let dependencies = version.dependencies.iter().map(|d| {
        let mut entries = vec![("addonId", s(&d.project_id)), ("type", s(&d.kind))];
        if !d.version_id.is_empty() {
            entries.push(("version", s(&d.version_id)));
        }
        table(entries)
    });
    let provider = project.provider;
    let (mode, url, update) = match provider {
        crate::Provider::Flame => {
            let (Ok(file), Ok(id)) = (version.id.parse::<i64>(), project.id.parse::<i64>()) else {
                return Err(Error::Pack(format!("Did not write file {} because missing information!", version.file_name)));
            };
            ("metadata:curseforge", "", table(vec![("file-id", Value::Integer(file)), ("project-id", Value::Integer(id))]))
        }
        crate::Provider::Modrinth => ("url", version.url.as_str(), table(vec![("mod-id", s(&project.id)), ("version", s(&version.id))])),
    };
    let doc = table(vec![
        ("name", s(&project.name)),
        ("filename", s(&version.file_name)),
        ("side", s(if version.side.is_empty() { project.side } else { version.side })),
        ("x-prismlauncher-loaders", Value::Array(version.loaders.iter().map(|l| s(l)).collect())),
        ("x-prismlauncher-mc-versions", Value::Array(minecraft.iter().map(|v| s(v)).collect())),
        ("x-prismlauncher-release-type", s(version.release_type)),
        ("x-prismlauncher-version-number", s(&version.number)),
        ("x-prismlauncher-dependencies", Value::Array(dependencies.collect())),
        ("x-prismlauncher-lock-update", Value::Boolean(locked)),
        ("download", table(vec![("mode", s(mode)), ("url", s(url)), ("hash-format", s(version.hash_format)), ("hash", s(&version.hash))])),
        ("update", table(vec![(provider.name(), update)])),
    ]);
    let slug = if project.slug.is_empty() { &project.id } else { &project.slug };
    let path = index.join(format!("{}.pw.toml", safe_file_name(slug)?));
    std::fs::create_dir_all(index)?;
    bora_config::fsx::atomic_write(&path, toml::to_string(&doc).map_err(std::io::Error::other)?.as_bytes())?;
    // The project may have been renamed since it was installed.
    for old in read_all(index).into_iter().filter(|m| m.provider == provider.name() && m.project_id == project.id && m.path != path) {
        std::fs::remove_file(old.path)?;
    }
    Ok(())
}
