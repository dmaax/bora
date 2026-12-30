//! The updater's own settings file (`PrismExternalUpdater`'s
//! `prismlauncher_update.cfg`; ours is `bora_update.cfg`, D-047): QSettings
//! INI with `allow_beta`, `auto_check`, `update_interval` (seconds, 0 = on
//! launch), `last_check` (ISO date) and a `[skip]` group of version tags.
//! Bora adds `update_url`, the release source (D-047).

use std::path::{Path, PathBuf};

use bora_qsettings::{Document, Flavor, Value, qstring_to_bool};

use crate::Error;

/// The file name in the data dir.
pub const FILE_NAME: &str = "bora_update.cfg";
/// Prism's default: once per day.
pub const DEFAULT_INTERVAL: i64 = 86400;

/// `bora_update.cfg`.
pub struct UpdateSettings {
    path: PathBuf,
    doc: Document,
}

impl UpdateSettings {
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join(FILE_NAME);
        let doc = std::fs::read(&path).map(|b| Document::parse(&b, Flavor::native()).document).unwrap_or_else(|_| Document::new(Flavor::native()));
        UpdateSettings { path, doc }
    }

    /// `QSettings::sync`.
    pub fn save(&self) -> Result<(), Error> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = self.path.with_extension("cfg.tmp");
        std::fs::write(&tmp, self.doc.to_bytes())?;
        std::fs::rename(&tmp, &self.path)?;
        Ok(())
    }

    fn string(&self, key: &str) -> Option<String> {
        self.doc.get(key).filter(|v| v.is_valid()).map(Value::to_qstring)
    }

    fn bool(&self, key: &str, default: bool) -> bool {
        self.string(key).map(|s| qstring_to_bool(&s)).unwrap_or(default)
    }

    /// `allow_beta` (false).
    pub fn allow_beta(&self) -> bool {
        self.bool("allow_beta", false)
    }
    pub fn set_allow_beta(&mut self, on: bool) {
        self.doc.set("allow_beta", Value::string(on.to_string()));
    }

    /// `auto_check` (true).
    pub fn auto_check(&self) -> bool {
        self.bool("auto_check", true)
    }
    pub fn set_auto_check(&mut self, on: bool) {
        self.doc.set("auto_check", Value::string(on.to_string()));
    }

    /// `update_interval` in seconds; 86400 when missing or not a number
    /// (`toInt(&intervalOk)`).
    pub fn update_interval(&self) -> i64 {
        self.string("update_interval").and_then(|s| s.trim().parse::<i64>().ok()).unwrap_or(DEFAULT_INTERVAL)
    }
    pub fn set_update_interval(&mut self, seconds: i64) {
        self.doc.set("update_interval", Value::string(seconds.to_string()));
    }

    /// `last_check`, as written (`Qt::ISODate`, local time).
    pub fn last_check(&self) -> Option<jiff::civil::DateTime> {
        self.string("last_check").and_then(|s| parse_iso(&s))
    }
    pub fn set_last_check(&mut self, at: jiff::civil::DateTime) {
        self.doc.set("last_check", Value::string(iso(at)));
    }

    /// `skip/<tag>`: the user chose "Skip This Version".
    pub fn skipped(&self, tag: &str) -> bool {
        self.bool(&format!("skip/{tag}"), false)
    }
    pub fn set_skipped(&mut self, tag: &str, skip: bool) {
        let key = format!("skip/{tag}");
        if skip {
            self.doc.set(&key, Value::string("true"));
        } else {
            self.doc.remove(&key);
        }
    }

    /// `update_url`: the release source chosen in the settings (D-047).
    pub fn update_url(&self) -> Option<String> {
        self.string("update_url").filter(|s| !s.trim().is_empty())
    }
    pub fn set_update_url(&mut self, url: &str) {
        if url.trim().is_empty() {
            self.doc.remove("update_url");
        } else {
            self.doc.set("update_url", Value::string(url.trim()));
        }
    }
}

/// `QDateTime::toString(Qt::ISODate)` of a local time: `2026-12-29T10:11:12`.
pub fn iso(at: jiff::civil::DateTime) -> String {
    at.strftime("%Y-%m-%dT%H:%M:%S").to_string()
}

/// `QDateTime::fromString(s, Qt::ISODate)`; an offset or `Z` is converted to local time.
pub fn parse_iso(s: &str) -> Option<jiff::civil::DateTime> {
    let s = s.trim();
    if let Ok(ts) = s.parse::<jiff::Timestamp>() {
        return Some(ts.to_zoned_datetime(jiff::tz::TimeZone::system()).datetime());
    }
    s.parse::<jiff::civil::DateTime>().ok()
}

/// The local time now.
pub fn now() -> jiff::civil::DateTime {
    jiff::ZonedDateTime::now().datetime()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prisms_keys_and_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let s = UpdateSettings::load(dir.path());
        assert!(!s.allow_beta());
        assert!(s.auto_check());
        assert_eq!(s.update_interval(), 86400);
        assert!(s.last_check().is_none());
        std::fs::write(dir.path().join(FILE_NAME), "[General]\nauto_check=false\nupdate_interval=abc\nlast_check=2026-12-28T09:30:00\n\n[skip]\n1.0.1=true\n").unwrap();
        let mut s = UpdateSettings::load(dir.path());
        assert!(!s.auto_check());
        assert_eq!(s.update_interval(), 86400);
        assert_eq!(s.last_check().unwrap(), "2026-12-28T09:30:00".parse().unwrap());
        assert!(s.skipped("1.0.1"));
        assert!(!s.skipped("1.0.2"));
        s.set_skipped("1.0.1", false);
        s.set_skipped("v2.0", true);
        s.set_update_interval(3600);
        s.set_auto_check(true);
        s.set_update_url("someone/bora");
        s.save().unwrap();
        // QSettings writes CRLF on Windows
        let text = std::fs::read_to_string(dir.path().join(FILE_NAME)).unwrap().replace("\r\n", "\n");
        assert!(text.contains("auto_check=true"), "{text}");
        assert!(text.contains("update_interval=3600"), "{text}");
        assert!(text.contains("[skip]\nv2.0=true"), "{text}");
        assert!(!text.contains("1.0.1"), "{text}");
        let s = UpdateSettings::load(dir.path());
        assert_eq!((s.update_interval(), s.update_url().as_deref()), (3600, Some("someone/bora")));
        assert_eq!(iso("2026-01-02T03:04:05".parse().unwrap()), "2026-01-02T03:04:05");
    }
}
