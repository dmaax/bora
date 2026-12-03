//! Modrinth API v2.

use std::sync::Arc;

use rl_net::{Download, DownloadOutcome, NetJob, Sink};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{Error, LOADERS, safe_file_name};

pub const API: &str = "https://api.modrinth.com/v2";
/// `ResourceAPI::SearchPageSize`
pub const PAGE_SIZE: usize = 25;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Mod,
    ResourcePack,
}

impl Kind {
    fn project_type(self) -> &'static str {
        match self {
            Kind::Mod => "mod",
            Kind::ResourcePack => "resourcepack",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Project {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub description: String,
    pub author: String,
    pub downloads: u64,
    /// `client`, `server`, `both` or empty.
    pub side: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Dependency {
    pub project_id: String,
    pub version_id: String,
    /// Modrinth's `dependency_type` in upper case, as Prism stores it.
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Version {
    pub id: String,
    pub project_id: String,
    pub name: String,
    pub number: String,
    /// `Release`, `Beta`, `Alpha` or `Unknown`.
    pub release_type: &'static str,
    pub date: String,
    pub minecraft: Vec<String>,
    pub loaders: Vec<&'static str>,
    pub dependencies: Vec<Dependency>,
    pub url: String,
    pub file_name: String,
    pub hash_format: &'static str,
    pub hash: String,
}

pub struct Modrinth {
    pub job: Arc<NetJob>,
    pub base: String,
    /// `ModrinthToken`; empty = anonymous.
    pub token: String,
}

fn encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// `mapMCVersionToModrinth`
fn to_modrinth(version: &str) -> String {
    version.replace(" Pre-Release ", "-pre").replace(' ', "-")
}

/// `mapMCVersionFromModrinth`
fn from_modrinth(version: &str) -> String {
    let out = version.replace("-pre", " Pre-Release ").replace('-', " ");
    if version.contains("-pre") { out.replace(" Pre Release ", " Pre-Release ") } else { out }
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key)?.as_str().map(str::to_owned)
}

fn project(v: &Value) -> Option<Project> {
    let on = |key: &str| matches!(v.get(key).and_then(Value::as_str), Some("required" | "optional"));
    Some(Project {
        id: text(v, "project_id").filter(|s| !s.is_empty()).or_else(|| text(v, "id"))?,
        slug: text(v, "slug").unwrap_or_default(),
        name: text(v, "title")?,
        description: text(v, "description").unwrap_or_default(),
        author: text(v, "author").unwrap_or_default(),
        downloads: v.get("downloads").and_then(Value::as_u64).unwrap_or(0),
        side: match (on("client_side"), on("server_side")) {
            (true, true) => "both",
            (true, false) => "client",
            (false, true) => "server",
            (false, false) => "",
        },
    })
}

/// `Modrinth::loadIndexedPackVersion`. `None` = not installable or malformed.
fn version(v: &Value) -> Option<Version> {
    let strings = |key: &str| -> Option<Vec<&str>> { v.get(key)?.as_array().map(|a| a.iter().filter_map(Value::as_str).collect()) };
    let mut minecraft = Vec::new();
    for raw in strings("game_versions")? {
        // Both spellings are kept, so either matches when filtering.
        for name in [from_modrinth(raw), raw.to_owned()] {
            if !minecraft.contains(&name) {
                minecraft.push(name);
            }
        }
    }
    let loaders = strings("loaders")?;
    let files = v.get("files")?.as_array()?;
    let file = files.iter().find(|f| f.get("primary").and_then(Value::as_bool) == Some(true)).or(files.last())?;
    // Unlike Prism, files without a hash are not installed (D-018).
    let (hash_format, hash) = ["sha512", "sha1"].into_iter().find_map(|h| Some((h, text(file.get("hashes")?, h)?)))?;
    let dependencies = v.get("dependencies").and_then(Value::as_array).into_iter().flatten().map(|d| Dependency {
        project_id: text(d, "project_id").unwrap_or_default(),
        version_id: text(d, "version_id").unwrap_or_default(),
        kind: match text(d, "dependency_type").unwrap_or_default().as_str() {
            k @ ("required" | "optional" | "incompatible" | "embedded") => k.to_uppercase(),
            _ => "UNKNOWN".into(),
        },
    });
    Some(Version {
        id: text(v, "id")?,
        project_id: text(v, "project_id")?,
        name: text(v, "name")?,
        number: text(v, "version_number")?,
        release_type: match text(v, "version_type")?.as_str() {
            "release" => "Release",
            "beta" => "Beta",
            "alpha" => "Alpha",
            _ => "Unknown",
        },
        date: text(v, "date_published")?,
        minecraft,
        loaders: LOADERS.into_iter().filter(|l| loaders.contains(l)).collect(),
        dependencies: dependencies.collect(),
        url: text(file, "url")?,
        file_name: safe_file_name(&text(file, "filename")?).ok()?,
        hash_format,
        hash,
    })
}

impl Modrinth {
    async fn get(&self, path: &str) -> Result<Value, Error> {
        let mut d = Download::new(format!("{}{path}", self.base), Sink::Memory);
        d.auto_retry_429 = true;
        if !self.token.is_empty() {
            d.headers.push(("Authorization".into(), self.token.clone()));
        }
        match self.job.run(vec![d], None, CancellationToken::new()).await.remove(0)? {
            DownloadOutcome::Memory(bytes) => serde_json::from_slice(&bytes).map_err(|_| Error::Response),
            _ => Err(Error::Response),
        }
    }

    /// One page of results, best match first. Mods are filtered by loader.
    pub async fn search(&self, kind: Kind, query: &str, minecraft: &str, loaders: &[&str], offset: usize) -> Result<Vec<Project>, Error> {
        let mut facets = Vec::new();
        if kind == Kind::Mod && !loaders.is_empty() {
            facets.push(loaders.iter().map(|l| format!("categories:{l}")).collect());
        }
        facets.push(vec![format!("versions:{}", to_modrinth(minecraft))]);
        facets.push(vec![format!("project_type:{}", kind.project_type())]);
        let path = format!("/search?offset={offset}&limit={PAGE_SIZE}&query={}&index=relevance&facets={}", encode(query), encode(&json!(facets).to_string()));
        let v = self.get(&path).await?;
        v.get("hits").and_then(Value::as_array).ok_or(Error::Response)?.iter().map(|p| project(p).ok_or(Error::Response)).collect()
    }

    pub async fn project(&self, id: &str) -> Result<Project, Error> {
        project(&self.get(&format!("/project/{}", encode(id))).await?).ok_or(Error::Response)
    }

    /// Installable versions for the instance, newest first.
    pub async fn versions(&self, kind: Kind, project: &str, minecraft: &str, loaders: &[&str]) -> Result<Vec<Version>, Error> {
        let mut path = format!("/project/{}/version?game_versions={}", encode(project), encode(&json!([to_modrinth(minecraft)]).to_string()));
        if kind == Kind::Mod {
            path += &format!("&loaders={}", encode(&json!(loaders).to_string()));
        }
        let v = self.get(&(path + "&include_changelog=false")).await?;
        let mut out: Vec<Version> = v.as_array().ok_or(Error::Response)?.iter().filter_map(version).collect();
        out.sort_by(|a, b| b.date.cmp(&a.date));
        Ok(out)
    }

    pub async fn version(&self, id: &str) -> Result<Version, Error> {
        version(&self.get(&format!("/version/{}", encode(id))).await?).ok_or(Error::Response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minecraft_version_names() {
        assert_eq!(to_modrinth("1.14 Pre-Release 1"), "1.14-pre1");
        assert_eq!(from_modrinth("1.14-pre1"), "1.14 Pre-Release 1");
        assert_eq!(to_modrinth("1.21.4"), "1.21.4");
    }

    #[test]
    fn files_without_a_hash_are_skipped() {
        let mut v: Value = serde_json::from_str::<Value>(include_str!("../../../tests/fixtures/modrinth/versions-mOgUt4GM.json")).unwrap()[0].take();
        assert!(version(&v).is_some());
        v["files"][0]["hashes"] = json!({});
        assert!(version(&v).is_none());
    }

    #[test]
    fn file_names_cannot_leave_the_folder() {
        for bad in ["../evil.jar", "a/b.jar", "a\\b.jar", "..", ".hidden", ""] {
            assert!(safe_file_name(bad).is_err(), "{bad}");
        }
        assert_eq!(safe_file_name("fabric-api-0.119.4+1.21.4.jar").unwrap(), "fabric-api-0.119.4+1.21.4.jar");
    }
}
