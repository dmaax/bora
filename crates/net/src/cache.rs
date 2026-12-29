//! `HttpMetaCache` (net/HttpMetaCache.cpp, net/MetaCacheSink.cpp).
//!
//! Index file `<data>/metacache`:
//! `{"entries":[{base, path, md5sum?, etag?, last_changed_timestamp,
//! remote_changed_timestamp?, eternal? | current_age, max_age, last_refresh}],
//! "version":"1"}` written as `QJsonDocument::Indented`; bases and paths are QMaps,
//! so entries come out sorted by base, then path. Empty strings are omitted
//! (`Json::writeString`). Entries for unknown bases are dropped on load, stale
//! entries are not saved.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::checksum::{digest_hex, Algorithm};

/// Default lifetime when the server sends no caching headers (MAX_TIME_TO_EXPIRE).
pub const MAX_TIME_TO_EXPIRE: i64 = 7 * 24 * 60 * 60;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MetaEntry {
    pub base_id: String,
    pub base_path: PathBuf,
    pub relative_path: String,
    pub md5sum: String,
    pub etag: String,
    /// File mtime in ms since epoch (UTC) when last validated.
    pub local_changed_timestamp: i64,
    /// Raw `Last-Modified` header.
    pub remote_changed_timestamp: String,
    pub current_age: i64,
    pub max_age: i64,
    pub last_refresh: i64,
    pub eternal: bool,
    pub stale: bool,
}

/// Response headers relevant to cache lifetime (`MetaCacheSink::finalizeCache`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CacheHeaders {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub cache_control: Option<String>,
    pub expires: Option<String>,
    pub age: Option<String>,
}

impl MetaEntry {
    pub fn full_path(&self) -> PathBuf {
        self.base_path.join(&self.relative_path)
    }

    /// `isExpired(offset)`
    pub fn is_expired(&self, offset: i64) -> bool {
        !self.eternal && self.current_age >= self.max_age - offset
    }

    /// `MetaCacheSink::finalizeCache` lifetime rules from response headers.
    pub fn apply_response_headers(&mut self, h: &CacheHeaders, eternal: bool, now: i64) {
        let (cache_control, expires, age) = (h.cache_control.as_deref(), h.expires.as_deref(), h.age.as_deref());
        self.etag = h.etag.clone().unwrap_or_default();
        if let Some(lm) = &h.last_modified {
            self.remote_changed_timestamp = lm.to_owned();
        }
        if eternal {
            self.eternal = true;
        } else if let Some(cc) = cache_control {
            // QRegularExpression("max-age=([0-9]+)"), toLongLong of the capture (0 if none)
            self.max_age = cc
                .find("max-age=")
                .map(|i| cc[i + 8..].chars().take_while(char::is_ascii_digit).collect::<String>())
                .and_then(|d| d.parse().ok())
                .unwrap_or(0);
        } else if let Some(ex) = expires {
            let t = httpdate::parse_http_date(ex.trim()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64);
            // Invalid QDateTime -> toSecsSinceEpoch() is 0-ish; Prism ends up with a negative max age.
            self.max_age = t.unwrap_or(0) - now;
        } else {
            self.max_age = MAX_TIME_TO_EXPIRE;
        }
        if !eternal {
            self.current_age = age.and_then(|a| a.trim().parse().ok()).unwrap_or(0);
        }
        self.stale = false;
        self.last_refresh = now;
    }
}

#[derive(Debug, Clone, Default)]
struct Base {
    path: PathBuf,
    entries: BTreeMap<QKey, MetaEntry>,
}

/// QString-ordered key (UTF-16 code units).
#[derive(Debug, Clone, PartialEq, Eq)]
struct QKey(String);
impl Ord for QKey {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        self.0.encode_utf16().cmp(o.0.encode_utf16())
    }
}
impl PartialOrd for QKey {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}

/// `FS::RemoveInvalidPathChars(s, '-')`
fn remove_invalid_path_chars(s: &str) -> String {
    const BAD: &str = "<>:\"|?*\r\n!";
    s.chars().map(|c| if (c as u32) < 0x20 || c.is_control() || BAD.contains(c) { '-' } else { c }).collect()
}

fn mtime_ms(p: &Path) -> Option<i64> {
    let m = std::fs::metadata(p).ok()?;
    if !m.is_file() {
        return None;
    }
    let t = m.modified().ok()?;
    Some(t.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as i64)
}

#[derive(Debug, Clone, Default)]
pub struct MetaCache {
    index_file: PathBuf,
    bases: BTreeMap<QKey, Base>,
    dirty: bool,
}

impl MetaCache {
    pub fn new(index_file: impl Into<PathBuf>) -> Self {
        MetaCache { index_file: index_file.into(), bases: BTreeMap::new(), dirty: false }
    }

    /// The bases Prism registers (Application.cpp), relative to `data_root`.
    pub fn with_prism_bases(data_root: &Path) -> Self {
        let mut c = MetaCache::new(data_root.join("metacache"));
        for (base, rel) in [
            ("asset_indexes", "assets/indexes"),
            ("libraries", "libraries"),
            ("fmllibs", "mods/minecraftforge/libs"),
            ("general", "cache"),
            ("ATLauncherPacks", "cache/ATLauncherPacks"),
            ("FTBPacks", "cache/FTBPacks"),
            ("TechnicPacks", "cache/TechnicPacks"),
            ("FlamePacks", "cache/FlamePacks"),
            ("FlameMods", "cache/FlameMods"),
            ("ModrinthPacks", "cache/ModrinthPacks"),
            ("ModrinthModpacks", "cache/ModrinthModpacks"),
            ("translations", "translations"),
            ("meta", "meta"),
            ("java", "cache/java"),
            ("feed", "cache/feed"),
        ] {
            c.add_base(base, data_root.join(rel));
        }
        c
    }

    pub fn add_base(&mut self, base: &str, root: impl Into<PathBuf>) {
        self.bases.entry(QKey(base.to_owned())).or_insert_with(|| Base { path: root.into(), entries: BTreeMap::new() });
    }

    pub fn base_path(&self, base: &str) -> Option<&Path> {
        self.bases.get(&QKey(base.to_owned())).map(|b| b.path.as_path())
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    fn stale_entry(&self, base: &str, path: &str) -> MetaEntry {
        MetaEntry {
            base_id: base.to_owned(),
            base_path: self.base_path(base).map(Path::to_owned).unwrap_or_default(),
            relative_path: path.to_owned(),
            stale: true,
            ..Default::default()
        }
    }

    /// `HttpMetaCache::resolveEntry`. `now` is seconds since epoch.
    pub fn resolve_entry(&mut self, base: &str, resource_path: &str, expected_etag: &str, now: i64) -> MetaEntry {
        let path = remove_invalid_path_chars(resource_path);
        let key = QKey(path.clone());
        let Some(b) = self.bases.get_mut(&QKey(base.to_owned())) else { return self.stale_entry(base, &path) };
        let Some(entry) = b.entries.get(&key).cloned() else { return self.stale_entry(base, &path) };
        let real = b.path.join(&path);
        let Some(mtime) = mtime_ms(&real) else {
            b.entries.remove(&key);
            self.dirty = true;
            return self.stale_entry(base, &path);
        };
        if !expected_etag.is_empty() && expected_etag != entry.etag {
            b.entries.remove(&key);
            self.dirty = true;
            return self.stale_entry(base, &path);
        }
        let mut entry = entry;
        if mtime != entry.local_changed_timestamp {
            let Ok(bytes) = std::fs::read(&real) else { return self.stale_entry(base, &path) };
            if digest_hex(Algorithm::Md5, &bytes) != entry.md5sum {
                b.entries.remove(&key);
                self.dirty = true;
                return self.stale_entry(base, &path);
            }
            entry.local_changed_timestamp = mtime;
            b.entries.insert(key.clone(), entry.clone());
            self.dirty = true;
        }
        if entry.is_expired(now - entry.last_refresh) {
            b.entries.remove(&key);
            self.dirty = true;
            return self.stale_entry(base, &path);
        }
        entry.base_path = b.path.clone();
        entry
    }

    /// `HttpMetaCache::updateEntry` (refuses stale entries and unknown bases).
    pub fn update_entry(&mut self, entry: MetaEntry) -> bool {
        if entry.stale {
            return false;
        }
        let Some(b) = self.bases.get_mut(&QKey(entry.base_id.clone())) else { return false };
        b.entries.insert(QKey(entry.relative_path.clone()), entry);
        self.dirty = true;
        true
    }

    /// `HttpMetaCache::Load`. Missing/invalid file or version != "1" → nothing loaded.
    pub fn load(&mut self) {
        let Ok(data) = std::fs::read(&self.index_file) else { return };
        self.load_bytes(&data);
    }

    pub fn load_bytes(&mut self, data: &[u8]) {
        let Ok(Value::Object(root)) = serde_json::from_slice::<Value>(data) else { return };
        if root.get("version").and_then(Value::as_str) != Some("1") {
            return;
        }
        let Some(Value::Array(entries)) = root.get("entries") else { return };
        let s = |o: &Map<String, Value>, k: &str| o.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
        let n = |o: &Map<String, Value>, k: &str| o.get(k).and_then(Value::as_f64).unwrap_or(0.0) as i64;
        for e in entries {
            let Some(o) = e.as_object() else { continue };
            let base = s(o, "base");
            let Some(b) = self.bases.get_mut(&QKey(base.clone())) else { continue };
            let eternal = o.get("eternal").and_then(Value::as_bool).unwrap_or(false);
            let entry = MetaEntry {
                base_id: base,
                base_path: b.path.clone(),
                relative_path: s(o, "path"),
                md5sum: s(o, "md5sum"),
                etag: s(o, "etag"),
                local_changed_timestamp: n(o, "last_changed_timestamp"),
                remote_changed_timestamp: s(o, "remote_changed_timestamp"),
                current_age: if eternal { 0 } else { n(o, "current_age") },
                max_age: if eternal { 0 } else { n(o, "max_age") },
                last_refresh: if eternal { 0 } else { n(o, "last_refresh") },
                eternal,
                stale: false,
            };
            b.entries.insert(QKey(entry.relative_path.clone()), entry);
        }
    }

    /// `HttpMetaCache::SaveNow` content.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut arr = Vec::new();
        for b in self.bases.values() {
            for e in b.entries.values() {
                if e.stale {
                    continue;
                }
                let mut o = Map::new();
                let mut put = |k: &str, v: &str| {
                    if !v.is_empty() {
                        o.insert(k.into(), v.into());
                    }
                };
                put("base", &e.base_id);
                put("path", &e.relative_path);
                put("md5sum", &e.md5sum);
                put("etag", &e.etag);
                o.insert("last_changed_timestamp".into(), e.local_changed_timestamp.into());
                if !e.remote_changed_timestamp.is_empty() {
                    o.insert("remote_changed_timestamp".into(), e.remote_changed_timestamp.clone().into());
                }
                if e.eternal {
                    o.insert("eternal".into(), true.into());
                } else {
                    o.insert("current_age".into(), e.current_age.into());
                    o.insert("max_age".into(), e.max_age.into());
                    o.insert("last_refresh".into(), e.last_refresh.into());
                }
                arr.push(Value::Object(o));
            }
        }
        let mut top = Map::new();
        top.insert("version".into(), "1".into());
        top.insert("entries".into(), Value::Array(arr));
        bora_qtjson::to_indented(&Value::Object(top)).into_bytes()
    }

    /// Write the index atomically.
    pub fn save(&mut self) -> std::io::Result<()> {
        let tmp = self.index_file.with_extension("bora-tmp");
        std::fs::write(&tmp, self.to_bytes())?;
        std::fs::rename(&tmp, &self.index_file)?;
        self.dirty = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cache(dir: &Path) -> MetaCache {
        let mut c = MetaCache::new(dir.join("metacache"));
        c.add_base("meta", dir.join("meta"));
        c
    }

    fn put(c: &mut MetaCache, dir: &Path, rel: &str, content: &[u8], now: i64) -> MetaEntry {
        let p = dir.join("meta").join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, content).unwrap();
        let mut e = c.resolve_entry("meta", rel, "", now);
        assert!(e.stale);
        e.md5sum = digest_hex(Algorithm::Md5, content);
        e.local_changed_timestamp = mtime_ms(&p).unwrap();
        let h = CacheHeaders {
            etag: Some("W/\"x\"".into()),
            last_modified: Some("Tue, 01 Dec 2026 17:08:09 GMT".into()),
            cache_control: Some("public, max-age=600".into()),
            age: Some("89".into()),
            ..Default::default()
        };
        e.apply_response_headers(&h, false, now);
        assert!(c.update_entry(e.clone()));
        e
    }

    #[test]
    fn staleness_rules() {
        let d = tempfile::tempdir().unwrap();
        let mut c = cache(d.path());
        let now = 1_796_150_206;
        put(&mut c, d.path(), "index.json", b"{}", now);
        assert!(!c.resolve_entry("meta", "index.json", "", now).stale);
        // etag mismatch
        assert!(c.resolve_entry("meta", "index.json", "other", now).stale);
        put(&mut c, d.path(), "index.json", b"{}", now);
        // expiry: age 89 + elapsed >= 600
        assert!(!c.resolve_entry("meta", "index.json", "", now + 510).stale);
        assert!(c.resolve_entry("meta", "index.json", "", now + 511).stale);
        put(&mut c, d.path(), "index.json", b"{}", now);
        // content changed behind our back -> md5 mismatch -> stale
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(d.path().join("meta/index.json"), b"{\"changed\":1}").unwrap();
        assert!(c.resolve_entry("meta", "index.json", "", now).stale);
        // deleted file -> stale
        put(&mut c, d.path(), "index.json", b"{}", now);
        std::fs::remove_file(d.path().join("meta/index.json")).unwrap();
        assert!(c.resolve_entry("meta", "index.json", "", now).stale);
        // unknown base
        assert!(c.resolve_entry("nope", "x", "", now).stale);
    }

    #[test]
    fn lifetime_headers() {
        let mut e = MetaEntry::default();
        e.apply_response_headers(&CacheHeaders::default(), false, 100);
        assert_eq!((e.max_age, e.current_age), (MAX_TIME_TO_EXPIRE, 0));
        let h = CacheHeaders { expires: Some("Thu, 01 Jan 1970 00:10:00 GMT".into()), age: Some("5".into()), ..Default::default() };
        e.apply_response_headers(&h, false, 100);
        assert_eq!((e.max_age, e.current_age), (500, 5));
        let h = CacheHeaders { etag: Some("e".into()), cache_control: Some("no-cache".into()), ..Default::default() };
        e.apply_response_headers(&h, false, 100);
        assert_eq!(e.max_age, 0);
        let mut e = MetaEntry::default();
        e.apply_response_headers(&CacheHeaders { cache_control: Some("max-age=10".into()), ..Default::default() }, true, 100);
        assert!(e.eternal && !e.is_expired(1_000_000));
    }
}
