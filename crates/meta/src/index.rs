//! Meta indexes (`meta/JsonFormat.cpp`, `meta/VersionList.cpp`):
//! `index.json` (packages) and `<uid>/index.json` (version lists).

use serde_json::Value;

use crate::json::{self, JsonError, Obj};
use crate::version_file::Require;

/// `Meta::parseFormatVersion`: absent = 1 unless required; 0 and 1 accepted.
pub fn parse_format_version(o: &Obj, required: bool) -> Result<i64, JsonError> {
    match o.get("formatVersion") {
        None if required => Err(JsonError("format version is missing".into())),
        None => Ok(1),
        Some(Value::Number(n)) => match n.as_f64().map(|f| f as i64) {
            Some(0) | Some(1) => Ok(1),
            _ => Err(JsonError("format version is not supported".into())),
        },
        Some(_) => Err(JsonError("format version is not a number".into())),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageEntry {
    pub uid: String,
    pub name: String,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MetaIndex {
    pub packages: Vec<PackageEntry>,
}

impl MetaIndex {
    pub fn parse(data: &[u8]) -> Result<Self, JsonError> {
        let v: Value = serde_json::from_slice(data).map_err(|e| JsonError(e.to_string()))?;
        let o = v.as_object().ok_or_else(|| JsonError("index is not an object".into()))?;
        parse_format_version(o, true)?;
        let mut packages = Vec::new();
        for p in json::require_array(o.get("packages"), "packages")? {
            let p = json::require_object(Some(p), "package")?;
            packages.push(PackageEntry {
                uid: json::require_string(p.get("uid"), "uid")?,
                name: json::to_qstring(p.get("name")),
                sha256: json::to_qstring(p.get("sha256")),
            });
        }
        Ok(MetaIndex { packages })
    }

    pub fn get(&self, uid: &str) -> Option<&PackageEntry> {
        self.packages.iter().find(|p| p.uid == uid)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionEntry {
    pub uid: String,
    pub version: String,
    pub type_: String,
    /// `QDateTime::fromString(releaseTime, Qt::ISODate).toMSecsSinceEpoch() / 1000`
    pub time: i64,
    pub recommended: bool,
    pub volatile: bool,
    pub requires: Vec<Require>,
    pub conflicts: Vec<Require>,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VersionList {
    pub uid: String,
    pub name: String,
    /// Sorted newest first (by release time), like `VersionList::setVersions`.
    pub versions: Vec<VersionEntry>,
}

/// Parse an ISO 8601 timestamp the way Qt::ISODate does for Prism's meta
/// (`YYYY-MM-DDTHH:MM:SS[.fff][Z|±HH:MM]`). No offset means local time in Qt; meta
/// always carries an offset, so we treat a missing one as UTC.
pub fn parse_iso_seconds(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    let num = |r: std::ops::Range<usize>| -> Option<i64> { s.get(r)?.parse().ok() };
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || (b[10] != b'T' && b[10] != b' ') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let (y, mo, d, h, mi, se) = (num(0..4)?, num(5..7)?, num(8..10)?, num(11..13)?, num(14..16)?, num(17..19)?);
    let mut rest = &s[19..];
    if let Some(r) = rest.strip_prefix('.') {
        let digits = r.chars().take_while(char::is_ascii_digit).count();
        rest = &r[digits..];
    }
    let offset = match rest {
        "" | "Z" => 0,
        r if r.len() == 6 && (r.starts_with('+') || r.starts_with('-')) && &r[3..4] == ":" => {
            let sign = if r.starts_with('-') { -1 } else { 1 };
            sign * (r[1..3].parse::<i64>().ok()? * 3600 + r[4..6].parse::<i64>().ok()? * 60)
        }
        _ => return None,
    };
    // days from civil (Howard Hinnant)
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = if y2 >= 0 { y2 } else { y2 - 399 } / 400;
    let yoe = y2 - era * 400;
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(days * 86400 + h * 3600 + mi * 60 + se - offset)
}

fn parse_requires(o: &Obj, key: &str) -> Result<Vec<Require>, JsonError> {
    let mut out: Vec<Require> = Vec::new();
    if let Some(v) = o.get(key) {
        for item in json::require_array(Some(v), key)? {
            let r = json::require_object(Some(item), key)?;
            let req = Require { uid: json::require_string(r.get("uid"), "uid")?, equals: json::to_qstring(r.get("equals")), suggests: json::to_qstring(r.get("suggests")) };
            if !out.iter().any(|x| x.uid == req.uid) {
                out.push(req);
            }
        }
        out.sort_by(|a, b| a.uid.encode_utf16().cmp(b.uid.encode_utf16()));
    }
    Ok(out)
}

impl VersionList {
    pub fn parse(data: &[u8]) -> Result<Self, JsonError> {
        let v: Value = serde_json::from_slice(data).map_err(|e| JsonError(e.to_string()))?;
        let o = v.as_object().ok_or_else(|| JsonError("version list is not an object".into()))?;
        parse_format_version(o, true)?;
        let uid = json::require_string(o.get("uid"), "uid")?;
        let mut versions = Vec::new();
        for e in json::require_array(o.get("versions"), "versions")? {
            let e = json::require_object(Some(e), "version")?;
            let release_time = json::require_string(e.get("releaseTime"), "releaseTime")?;
            versions.push(VersionEntry {
                uid: uid.clone(),
                version: json::require_string(e.get("version"), "version")?,
                type_: json::to_qstring(e.get("type")),
                time: parse_iso_seconds(&release_time).unwrap_or(0),
                recommended: e.get("recommended").and_then(Value::as_bool).unwrap_or(false),
                volatile: e.get("volatile").and_then(Value::as_bool).unwrap_or(false),
                requires: parse_requires(e, "requires")?,
                conflicts: parse_requires(e, "conflicts")?,
                sha256: json::to_qstring(e.get("sha256")),
            });
        }
        // std::ranges::sort (not stable); ties keep file order here.
        versions.sort_by_key(|v| std::cmp::Reverse(v.time));
        Ok(VersionList { uid, name: json::to_qstring(o.get("name")), versions })
    }

    pub fn get(&self, version: &str) -> Option<&VersionEntry> {
        self.versions.iter().find(|v| v.version == version)
    }

    /// `m_recommended` after `setVersions`: the newest "release".
    pub fn recommended(&self) -> Option<&VersionEntry> {
        self.versions.iter().find(|v| v.type_ == "release")
    }

    fn requires_parent(v: &VersionEntry, uid: &str, version: &str) -> bool {
        v.requires.iter().any(|r| r.uid == uid && r.equals == version)
    }

    /// `getRecommendedForParent`: first (newest) recommended version requiring `uid == version`.
    pub fn recommended_for_parent(&self, uid: &str, version: &str) -> Option<&VersionEntry> {
        self.versions.iter().find(|v| v.recommended && Self::requires_parent(v, uid, version))
    }

    /// `getLatestForParent` with `getBetterVersion`: release type wins, then newer.
    pub fn latest_for_parent(&self, uid: &str, version: &str) -> Option<&VersionEntry> {
        let mut best: Option<&VersionEntry> = None;
        for v in self.versions.iter().filter(|v| Self::requires_parent(v, uid, version)) {
            best = Some(match best {
                None => v,
                Some(b) if b.type_ == v.type_ => {
                    if b.time > v.time { b } else { v }
                }
                Some(b) => {
                    if b.type_ == "release" { b } else { v }
                }
            });
        }
        best
    }

    /// `getLatest(onlyRelease)`
    pub fn latest(&self, only_release: bool) -> Option<&VersionEntry> {
        let mut best: Option<&VersionEntry> = None;
        for v in self.versions.iter().filter(|v| !only_release || v.type_ == "release") {
            best = Some(match best {
                Some(b) if b.time > v.time => b,
                _ => v,
            });
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_times() {
        assert_eq!(parse_iso_seconds("1970-01-01T00:00:00+00:00"), Some(0));
        assert_eq!(parse_iso_seconds("2024-12-03T10:12:57+00:00"), Some(1733220777));
        assert_eq!(parse_iso_seconds("2024-12-03T12:12:57+02:00"), Some(1733220777));
        assert_eq!(parse_iso_seconds("2024-12-03T10:12:57.123Z"), Some(1733220777));
        assert_eq!(parse_iso_seconds("garbage"), None);
    }

    #[test]
    fn format_version() {
        let o = |s: &str| serde_json::from_str::<Value>(s).unwrap().as_object().unwrap().clone();
        assert_eq!(parse_format_version(&o("{}"), false), Ok(1));
        assert!(parse_format_version(&o("{}"), true).is_err());
        assert_eq!(parse_format_version(&o(r#"{"formatVersion":0}"#), true), Ok(1));
        assert!(parse_format_version(&o(r#"{"formatVersion":2}"#), true).is_err());
        assert!(parse_format_version(&o(r#"{"formatVersion":"1"}"#), true).is_err());
    }
}
