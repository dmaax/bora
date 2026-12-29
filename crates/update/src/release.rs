//! GitHub releases: the JSON format, the latest and newer releases and
//! whether one is an update.
//!
//! Port of `updater/prismupdater/GitHubRelease.h` and of
//! `PrismUpdaterApp::parseReleasePage`, `getLatestRelease`, `nonDraftReleases`,
//! `newerReleases` and `needUpdate` (`updater/prismupdater/PrismUpdater.cpp`).

use bora_meta::version::Version;
use serde_json::Value;

use crate::Error;

/// `GitHubReleaseAsset`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub id: i64,
    pub name: String,
    pub label: String,
    pub content_type: String,
    pub size: i64,
    pub created_at: String,
    pub updated_at: String,
    pub browser_download_url: String,
}

impl Asset {
    /// `GitHubReleaseAsset::isValid`.
    pub fn is_valid(&self) -> bool {
        self.id > 0
    }
}

/// `GitHubRelease`.
#[derive(Debug, Clone)]
pub struct Release {
    pub id: i64,
    pub name: String,
    pub tag_name: String,
    pub created_at: String,
    pub published_at: String,
    pub prerelease: bool,
    pub draft: bool,
    pub body: String,
    pub assets: Vec<Asset>,
    /// `Version(tag_name)`, without a leading `v` (D-047).
    pub version: Version,
}

impl Release {
    /// `GitHubRelease::isValid`.
    pub fn is_valid(&self) -> bool {
        self.id > 0
    }
}

/// The version a tag stands for. Prism uses `Version(tag_name)`; a leading
/// `v` (`v1.2.0`, GitHub's usual tag) would make every such tag newer than
/// any number (a textual section beats a numeric one), so it is dropped (D-047).
pub fn tag_version(tag: &str) -> Version {
    let bytes = tag.as_bytes();
    let plain = match bytes {
        [b'v' | b'V', d, ..] if d.is_ascii_digit() => &tag[1..],
        _ => tag,
    };
    Version::new(plain)
}

fn require<'a>(obj: &'a serde_json::Map<String, Value>, key: &str) -> Result<&'a Value, Error> {
    obj.get(key).ok_or_else(|| Error::Format(format!("'{key}' is missing")))
}

fn require_int(obj: &serde_json::Map<String, Value>, key: &str) -> Result<i64, Error> {
    // Json::requireInteger: a whole number
    match require(obj, key)? {
        Value::Number(n) => n.as_i64().ok_or_else(|| Error::Format(format!("'{key}' is not an integer"))),
        _ => Err(Error::Format(format!("'{key}' is not a number"))),
    }
}

fn require_str(obj: &serde_json::Map<String, Value>, key: &str) -> Result<String, Error> {
    require(obj, key)?.as_str().map(str::to_owned).ok_or_else(|| Error::Format(format!("'{key}' is not a string")))
}

fn require_bool(obj: &serde_json::Map<String, Value>, key: &str) -> Result<bool, Error> {
    require(obj, key)?.as_bool().ok_or_else(|| Error::Format(format!("'{key}' is not a boolean")))
}

/// `obj["key"].toString()`: empty when missing or not a string.
fn opt_str(obj: &serde_json::Map<String, Value>, key: &str) -> String {
    obj.get(key).and_then(Value::as_str).unwrap_or_default().to_owned()
}

/// `parseReleasePage`: one page of `GET /repos/{owner}/{repo}/releases`. An
/// empty body is an empty page.
pub fn parse_page(body: &[u8]) -> Result<Vec<Release>, Error> {
    if body.is_empty() {
        return Ok(Vec::new());
    }
    let doc: Value = serde_json::from_slice(body).map_err(|e| Error::Format(e.to_string()))?;
    let Value::Array(items) = doc else { return Err(Error::Format("the release list is not an array".into())) };
    let mut out = Vec::new();
    for item in items {
        let Value::Object(obj) = item else { return Err(Error::Format("a release is not an object".into())) };
        let tag_name = require_str(&obj, "tag_name")?;
        let mut release = Release {
            id: require_int(&obj, "id")?,
            name: opt_str(&obj, "name"),
            version: tag_version(&tag_name),
            tag_name,
            created_at: require_str(&obj, "created_at")?,
            published_at: opt_str(&obj, "published_at"),
            draft: require_bool(&obj, "draft")?,
            prerelease: require_bool(&obj, "prerelease")?,
            body: opt_str(&obj, "body"),
            assets: Vec::new(),
        };
        let Value::Array(assets) = require(&obj, "assets")? else { return Err(Error::Format("'assets' is not an array".into())) };
        for a in assets {
            let Value::Object(a) = a else { return Err(Error::Format("an asset is not an object".into())) };
            release.assets.push(Asset {
                id: require_int(a, "id")?,
                name: require_str(a, "name")?,
                label: opt_str(a, "label"),
                content_type: require_str(a, "content_type")?,
                size: require_int(a, "size")?,
                created_at: require_str(a, "created_at")?,
                updated_at: require_str(a, "updated_at")?,
                browser_download_url: require_str(a, "browser_download_url")?,
            });
        }
        out.push(release);
    }
    Ok(out)
}

/// `getLatestRelease`: the highest version that is not a draft (nor a
/// pre-release unless allowed); the first of equal versions wins.
pub fn latest(releases: &[Release], allow_pre_release: bool) -> Option<&Release> {
    let mut best: Option<&Release> = None;
    for r in releases {
        if r.draft || (r.prerelease && !allow_pre_release) {
            continue;
        }
        if best.is_none_or(|b| r.version > b.version) {
            best = Some(r);
        }
    }
    best
}

/// `nonDraftReleases`.
pub fn non_draft(releases: &[Release]) -> Vec<&Release> {
    releases.iter().filter(|r| r.is_valid() && !r.draft).collect()
}

/// `newerReleases`: non-draft releases newer than the running version.
pub fn newer<'a>(releases: &'a [Release], current: &CurrentVersion) -> Vec<&'a Release> {
    non_draft(releases).into_iter().filter(|r| r.version > Version::new(&current.full)).collect()
}

/// The running launcher's version, as the updater splits it
/// (`loadPrismVersionFromExe`, the `--prism-version` option).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrentVersion {
    /// As given, e.g. `1.2.3-beta`.
    pub full: String,
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    /// After the first `-`; `stable` without one.
    pub channel: String,
}

impl CurrentVersion {
    /// `MAJOR.MINOR[.PATCH][-CHANNEL]`; `None` without a minor part.
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        let (numbers, channel) = match s.split_once('-') {
            Some((n, c)) => (n, c.to_owned()),
            None => (s, "stable".to_owned()),
        };
        let mut parts = numbers.split('.');
        // QString::toInt: 0 when it is not a number
        let mut next = || parts.next().map(|p| p.parse::<u64>().unwrap_or(0));
        let major = next()?;
        let minor = next()?;
        let patch = next().unwrap_or(0);
        Some(CurrentVersion { full: s.to_owned(), major, minor, patch, channel })
    }
}

/// `needUpdate`: `MAJOR.MINOR.PATCH` of the running version is older than
/// the release's (the channel is not compared).
pub fn need_update(current: &CurrentVersion, release: &Release) -> bool {
    Version::new(&format!("{}.{}.{}", current.major, current.minor, current.patch)) < release.version
}

/// The `--list` output (`printReleases`).
pub fn list_text(releases: &[Release]) -> String {
    releases.iter().map(|r| format!("{} Version: {}\n", r.name, r.tag_name)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn page() -> &'static str {
        r#"[
          {"id": 3, "name": "Bora 1.1.0 beta", "tag_name": "1.1.0-beta", "created_at": "2026-12-20T10:00:00Z",
           "published_at": "2026-12-20T10:05:00Z", "draft": false, "prerelease": true, "body": "beta notes", "assets": []},
          {"id": 2, "name": "Bora 1.0.1", "tag_name": "v1.0.1", "created_at": "2026-12-10T10:00:00Z",
           "published_at": null, "draft": false, "prerelease": false, "body": "* fixed things", "assets": [
             {"id": 21, "name": "Bora-Linux-x86_64-portable.tar.gz", "label": null, "content_type": "application/gzip", "size": 10,
              "created_at": "2026-12-10T10:00:00Z", "updated_at": "2026-12-10T10:00:00Z",
              "browser_download_url": "https://example.org/Bora-Linux-x86_64-portable.tar.gz"}]},
          {"id": 4, "name": "draft", "tag_name": "9.0.0", "created_at": "2026-12-21T10:00:00Z",
           "draft": true, "prerelease": false, "assets": []},
          {"id": 1, "name": "Bora 1.0.0", "tag_name": "1.0.0", "created_at": "2026-12-01T10:00:00Z",
           "draft": false, "prerelease": false, "body": "", "assets": []}
        ]"#
    }

    #[test]
    fn parses_githubs_release_list() {
        let list = parse_page(page().as_bytes()).unwrap();
        assert_eq!(list.len(), 4);
        let r = &list[1];
        assert_eq!((r.id, r.name.as_str(), r.tag_name.as_str(), r.draft, r.prerelease), (2, "Bora 1.0.1", "v1.0.1", false, false));
        // published_at: null → "" (QJsonValue::toString)
        assert_eq!(r.published_at, "");
        assert_eq!(r.assets[0].label, "");
        assert_eq!(r.assets[0].size, 10);
        assert!(parse_page(b"").unwrap().is_empty());
        // required fields (Json::require*)
        assert!(parse_page(br#"[{"id": 1}]"#).is_err());
        assert!(parse_page(br#"[{"id": 1, "tag_name": "1", "created_at": "", "draft": false, "prerelease": false, "assets": [{"id": 1}]}]"#).is_err());
        assert!(parse_page(br#"{"message": "Not Found"}"#).is_err());
    }

    #[test]
    fn latest_skips_drafts_and_pre_releases() {
        let list = parse_page(page().as_bytes()).unwrap();
        assert_eq!(latest(&list, false).unwrap().tag_name, "v1.0.1");
        assert_eq!(latest(&list, true).unwrap().tag_name, "1.1.0-beta");
        let current = CurrentVersion::parse("1.0.0").unwrap();
        let newer: Vec<_> = newer(&list, &current).iter().map(|r| r.tag_name.clone()).collect();
        assert_eq!(newer, ["1.1.0-beta", "v1.0.1"]);
        assert_eq!(list_text(&list[..2]), "Bora 1.1.0 beta Version: 1.1.0-beta\nBora 1.0.1 Version: v1.0.1\n");
    }

    #[test]
    fn version_comparison() {
        let list = parse_page(page().as_bytes()).unwrap();
        let v101 = &list[1];
        assert!(need_update(&CurrentVersion::parse("1.0.0").unwrap(), v101));
        assert!(need_update(&CurrentVersion::parse("1.0").unwrap(), v101));
        assert!(!need_update(&CurrentVersion::parse("1.0.1").unwrap(), v101));
        assert!(!need_update(&CurrentVersion::parse("1.1.0-beta").unwrap(), v101));
        // the channel is not compared: 1.0.1-beta is "1.0.1"
        assert!(!need_update(&CurrentVersion::parse("1.0.1-beta").unwrap(), v101));
        // a leading v is not a textual section (D-047)
        assert!(tag_version("v0.2.0") > Version::new("0.1.9"));
        assert!(tag_version("v0.2.0") < Version::new("0.10.0"));
        assert_eq!(tag_version("version-2").as_str(), "version-2");
        let c = CurrentVersion::parse("2.3-rc1").unwrap();
        assert_eq!((c.major, c.minor, c.patch, c.channel.as_str()), (2, 3, 0, "rc1"));
        assert!(CurrentVersion::parse("7").is_none());
    }
}
