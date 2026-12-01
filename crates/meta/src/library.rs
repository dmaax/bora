//! Libraries: parsing (`MojangVersionFormat::libraryFromJson` +
//! `OneSixVersionFormat::libraryFromJson`) and resolution (`minecraft/Library.cpp`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::gradle::GradleSpecifier;
use crate::json::{self, JsonError, Obj};
use crate::runtime::{Action, Rule, RuntimeContext};
use crate::{Problem, ProblemSeverity};

pub const DEFAULT_LIBRARY_BASE: &str = "https://libraries.minecraft.net/";

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DownloadInfo {
    pub path: String,
    pub sha1: String,
    pub url: String,
    pub size: i64,
}

impl DownloadInfo {
    /// `readDownloadInfo`: path optional; sha1, url, size required.
    pub fn from_json(o: &Obj) -> Result<Self, JsonError> {
        Ok(DownloadInfo {
            path: json::optional_string(o, "path")?,
            sha1: json::require_string(o.get("sha1"), "sha1")?,
            url: json::require_string(o.get("url"), "url")?,
            size: json::require_integer(o.get("size"), "size")?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LibraryDownloads {
    pub artifact: Option<DownloadInfo>,
    pub classifiers: BTreeMap<String, DownloadInfo>,
}

impl LibraryDownloads {
    /// `MojangLibraryDownloadInfo::getDownloadInfo`
    pub fn get(&self, classifier: &str) -> Option<&DownloadInfo> {
        if classifier.is_empty() { self.artifact.as_ref() } else { self.classifiers.get(classifier) }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Library {
    pub name: GradleSpecifier,
    pub repository_url: String,
    pub has_excludes: bool,
    pub extract_excludes: Vec<String>,
    /// QMap<QString, QString>: os/classifier key -> native classifier.
    pub native_classifiers: BTreeMap<String, String>,
    pub rules: Vec<Rule>,
    pub mojang_downloads: Option<LibraryDownloads>,
    pub hint: String,
    pub absolute_url: String,
    pub filename: String,
    pub displayname: String,
    pub storage_prefix: String,
}

/// Files a library contributes, mirroring `getApplicableFiles` output lists.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApplicableFiles {
    pub jar: Vec<PathBuf>,
    pub native: Vec<PathBuf>,
    pub native32: Vec<PathBuf>,
    pub native64: Vec<PathBuf>,
}

/// A planned download (`Library::getDownloads`), without performing it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlannedDownload {
    /// Cached into `libraries/<storage>`; `sha1` empty when unknown.
    Remote { storage: String, url: String, sha1: String, always_stale: bool },
    /// `hint: local` — must exist in the instance's `libraries/` folder.
    Local { file_name: String, exists: bool },
}

/// `FS::RemoveInvalidPathChars(s, '-')`
pub fn remove_invalid_path_chars(s: &str) -> String {
    const BAD: &str = "<>:\"|?*\r\n!";
    s.chars().map(|c| if (c as u32) < 0x20 || c.is_control() || BAD.contains(c) { '-' } else { c }).collect()
}

impl Library {
    pub fn from_name(name: &str) -> Self {
        Library { name: GradleSpecifier::parse(name), ..Default::default() }
    }

    /// Mojang + OneSix library JSON.
    pub fn from_json(o: &Obj, problems: &mut Vec<Problem>, filename: &str) -> Result<Self, JsonError> {
        let Some(name_v) = o.get("name") else {
            return Err(JsonError(format!("{filename} contains a library that doesn't have a 'name' field")));
        };
        let raw = json::to_qstring(Some(name_v));
        let mut lib = Library::from_name(&raw);
        if !lib.name.valid() {
            problems.push(Problem { severity: ProblemSeverity::Error, message: format!("Library {raw} name is broken and cannot be processed.") });
        }
        lib.repository_url = json::optional_string(o, "url")?;
        if let Some(extract) = o.get("extract") {
            lib.has_excludes = true;
            let eo = json::require_object(Some(extract), "extract")?;
            for e in json::require_array(eo.get("exclude"), "exclude")? {
                lib.extract_excludes.push(json::require_string(Some(e), "exclude entry")?);
            }
        }
        if let Some(n) = o.get("natives") {
            for (k, v) in json::require_object(Some(n), "natives")? {
                // non-strings are kept as "" (QJsonValue::toString), Prism only warns
                lib.native_classifiers.insert(k.clone(), v.as_str().unwrap_or("").to_owned());
            }
        }
        if let Some(r) = o.get("rules") {
            for rule in json::require_array(Some(r), "rules")? {
                lib.rules.push(Rule::from_json(json::require_object(Some(rule), "rule")?));
            }
        }
        if let Some(d) = o.get("downloads") {
            let dl = json::require_object(Some(d), "downloads")?;
            let mut out = LibraryDownloads::default();
            if let Some(a) = dl.get("artifact") {
                out.artifact = Some(DownloadInfo::from_json(json::require_object(Some(a), "artifact")?)?);
            }
            if let Some(c) = dl.get("classifiers") {
                for (k, v) in json::require_object(Some(c), "classifiers")? {
                    out.classifiers.insert(k.clone(), DownloadInfo::from_json(json::require_object(Some(v), "classifier")?)?);
                }
            }
            lib.mojang_downloads = Some(out);
        }
        // OneSix extensions
        lib.hint = json::optional_string(o, "MMC-hint")?;
        lib.absolute_url = json::optional_string(o, "MMC-absulute_url")?;
        if o.contains_key("MMC-absoluteUrl") {
            lib.absolute_url = json::optional_string(o, "MMC-absoluteUrl")?;
        }
        lib.filename = json::optional_string(o, "MMC-filename")?;
        lib.displayname = json::optional_string(o, "MMC-displayname")?;
        Ok(lib)
    }

    pub fn version(&self) -> &str {
        &self.name.version
    }

    pub fn is_native(&self) -> bool {
        !self.native_classifiers.is_empty()
    }

    pub fn is_local(&self) -> bool {
        self.hint == "local"
    }

    pub fn is_always_stale(&self) -> bool {
        self.hint == "always-stale"
    }

    pub fn compatible_native(&self, ctx: &RuntimeContext) -> Option<&str> {
        self.native_classifiers
            .get(&ctx.classifier())
            .or_else(|| if ctx.is_legacy_arch() { self.native_classifiers.get(&ctx.system) } else { None })
            .map(String::as_str)
    }

    /// `Library::isActive`
    pub fn is_active(&self, ctx: &RuntimeContext) -> bool {
        let mut result = true;
        if !self.rules.is_empty() {
            let mut r = Action::Disallow;
            for rule in &self.rules {
                let t = rule.apply(ctx);
                if t != Action::Defer {
                    r = t;
                }
            }
            result = r == Action::Allow;
        }
        if self.is_native() {
            result = result && self.compatible_native(ctx).is_some();
        }
        result
    }

    fn native_spec(&self, ctx: &RuntimeContext) -> GradleSpecifier {
        let mut spec = self.name.clone();
        spec.classifier = self.compatible_native(ctx).unwrap_or("INVALID").to_owned();
        spec
    }

    /// `Library::filename`
    pub fn file_name(&self, ctx: &RuntimeContext) -> String {
        if !self.filename.is_empty() {
            return self.filename.clone();
        }
        if !self.is_native() { self.name.file_name() } else { self.native_spec(ctx).file_name() }
    }

    /// `Library::storageSuffix`
    pub fn storage_suffix(&self, ctx: &RuntimeContext) -> String {
        if !self.is_native() { self.name.to_path(&self.filename) } else { self.native_spec(ctx).to_path(&self.filename) }
    }

    pub fn storage_prefix(&self) -> &str {
        if self.storage_prefix.is_empty() { "libraries/" } else { &self.storage_prefix }
    }

    /// `Library::getApplicableFiles`. `data_root` is Prism's working directory.
    pub fn applicable_files(&self, ctx: &RuntimeContext, data_root: &Path, override_path: Option<&Path>, out: &mut ApplicableFiles) {
        let actual = |rel: &str| -> PathBuf {
            let rel = remove_invalid_path_chars(rel);
            let p = data_root.join(self.storage_prefix()).join(&rel);
            match override_path {
                Some(o) if self.is_local() => o.join(p.file_name().unwrap_or_default()),
                _ => p,
            }
        };
        let raw = self.storage_suffix(ctx);
        if self.is_native() {
            if raw.contains("${arch}") {
                out.native32.push(actual(&raw.replace("${arch}", "32")));
                out.native64.push(actual(&raw.replace("${arch}", "64")));
            } else {
                out.native.push(actual(&raw));
            }
        } else {
            out.jar.push(actual(&raw));
        }
    }

    /// `Library::getDownloads` without the cache staleness check (callers decide
    /// what is already present).
    pub fn planned_downloads(&self, ctx: &RuntimeContext, override_path: Option<&Path>) -> Vec<PlannedDownload> {
        let mut out = Vec::new();
        let stale = self.is_always_stale();
        let local = self.is_local();
        let mut add = |storage: String, url: String, sha1: String| {
            if local {
                let file_name = Path::new(&storage).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
                let exists = override_path.is_some_and(|o| o.join(&file_name).exists());
                out.push(PlannedDownload::Local { file_name, exists });
            } else {
                out.push(PlannedDownload::Remote { storage, url, sha1, always_stale: stale });
            }
        };
        let raw = self.storage_suffix(ctx);
        if let Some(dl) = &self.mojang_downloads {
            if self.is_native() {
                if let Some(classifier) = self.compatible_native(ctx) {
                    if classifier.contains("${arch}") {
                        for bits in ["32", "64"] {
                            if let Some(i) = dl.get(&classifier.replace("${arch}", bits)) {
                                add(raw.replace("${arch}", bits), i.url.clone(), i.sha1.clone());
                            }
                        }
                    } else if let Some(i) = dl.get(classifier) {
                        add(raw.clone(), i.url.clone(), i.sha1.clone());
                    }
                }
            } else if let Some(a) = &dl.artifact {
                add(raw.clone(), a.url.clone(), a.sha1.clone());
            }
        } else {
            let raw_dl = if !self.absolute_url.is_empty() {
                self.absolute_url.clone()
            } else if self.repository_url.is_empty() {
                format!("{DEFAULT_LIBRARY_BASE}{raw}")
            } else if self.repository_url.ends_with('/') {
                format!("{}{raw}", self.repository_url)
            } else {
                format!("{}/{raw}", self.repository_url)
            };
            if raw.contains("${arch}") {
                for bits in ["32", "64"] {
                    add(raw.replace("${arch}", bits), raw_dl.replace("${arch}", bits), String::new());
                }
            } else {
                add(raw.clone(), raw_dl, String::new());
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn ctx(sys: &str) -> RuntimeContext {
        RuntimeContext { java_architecture: "64".into(), java_real_architecture: "amd64".into(), system: sys.into() }
    }

    fn files(l: &Library, c: &RuntimeContext, ov: Option<&Path>) -> ApplicableFiles {
        let mut f = ApplicableFiles::default();
        l.applicable_files(c, Path::new("/d"), ov, &mut f);
        f
    }

    fn fixture(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/prism-src/Libraries").join(name)
    }

    fn read(name: &str) -> Library {
        let v: Value = serde_json::from_slice(&std::fs::read(fixture(name)).unwrap()).unwrap();
        Library::from_json(v.as_object().unwrap(), &mut Vec::new(), name).unwrap()
    }

    // Ported from tests/Library_test.cpp
    #[test]
    fn legacy() {
        let t = Library::from_name("test.package:testname:testversion");
        assert_eq!(t.name.artifact_prefix(), "test.package:testname");
        assert!(!t.is_native());
        let f = files(&t, &ctx("linux"), None);
        assert_eq!(f.jar, vec![PathBuf::from("/d/libraries/test/package/testname/testversion/testname-testversion.jar")]);
        assert!(f.native.is_empty() && f.native32.is_empty() && f.native64.is_empty());
    }

    #[test]
    fn legacy_url() {
        let mut t = Library::from_name("test.package:testname:testversion");
        t.repository_url = "file://foo/bar".into();
        let d = t.planned_downloads(&ctx("linux"), None);
        assert_eq!(d.len(), 1);
        assert!(matches!(&d[0], PlannedDownload::Remote { url, .. } if url == "file://foo/bar/test/package/testname/testversion/testname-testversion.jar"));
    }

    #[test]
    fn legacy_url_local_broken_and_override() {
        let mut t = Library::from_name("test.package:testname:testversion");
        t.hint = "local".into();
        assert_eq!(t.planned_downloads(&ctx("linux"), None), vec![PlannedDownload::Local { file_name: "testname-testversion.jar".into(), exists: false }]);
        let mut t = Library::from_name("com.paulscode:codecwav:20101023");
        t.hint = "local".into();
        let dir = fixture("");
        assert_eq!(t.planned_downloads(&ctx("linux"), Some(&dir)), vec![PlannedDownload::Local { file_name: "codecwav-20101023.jar".into(), exists: true }]);
        assert_eq!(files(&t, &ctx("linux"), Some(&dir)).jar, vec![dir.join("codecwav-20101023.jar")]);
    }

    #[test]
    fn legacy_native() {
        let mut t = Library::from_name("test.package:testname:testversion");
        t.native_classifiers.insert("linux".into(), "linux".into());
        t.repository_url = "file://foo/bar".into();
        let f = files(&t, &ctx("linux"), None);
        assert!(f.jar.is_empty());
        assert_eq!(f.native, vec![PathBuf::from("/d/libraries/test/package/testname/testversion/testname-testversion-linux.jar")]);
        let d = t.planned_downloads(&ctx("linux"), None);
        assert!(matches!(&d[..], [PlannedDownload::Remote { url, .. }] if url == "file://foo/bar/test/package/testname/testversion/testname-testversion-linux.jar"));
    }

    #[test]
    fn legacy_native_arch() {
        let mut t = Library::from_name("test.package:testname:testversion");
        for os in ["linux", "osx", "windows"] {
            t.native_classifiers.insert(os.into(), format!("{os}-${{arch}}"));
        }
        t.repository_url = "file://foo/bar".into();
        for os in ["linux", "windows", "osx"] {
            let f = files(&t, &ctx(os), None);
            assert!(f.jar.is_empty() && f.native.is_empty());
            assert_eq!(f.native32, vec![PathBuf::from(format!("/d/libraries/test/package/testname/testversion/testname-testversion-{os}-32.jar"))]);
            assert_eq!(f.native64, vec![PathBuf::from(format!("/d/libraries/test/package/testname/testversion/testname-testversion-{os}-64.jar"))]);
            let urls: Vec<String> = t
                .planned_downloads(&ctx(os), None)
                .into_iter()
                .map(|d| match d {
                    PlannedDownload::Remote { url, .. } => url,
                    _ => unreachable!(),
                })
                .collect();
            assert_eq!(urls, vec![
                format!("file://foo/bar/test/package/testname/testversion/testname-testversion-{os}-32.jar"),
                format!("file://foo/bar/test/package/testname/testversion/testname-testversion-{os}-64.jar"),
            ]);
        }
    }

    fn remote_urls(l: &Library, c: &RuntimeContext) -> Vec<String> {
        l.planned_downloads(c, None)
            .into_iter()
            .map(|d| match d {
                PlannedDownload::Remote { url, .. } => url,
                PlannedDownload::Local { file_name, .. } => panic!("unexpected local {file_name}"),
            })
            .collect()
    }

    /// Library_test.cpp: test_onenine (lib-simple.json)
    #[test]
    fn onenine_simple() {
        let mut t = read("lib-simple.json");
        let f = files(&t, &ctx("osx"), None);
        assert_eq!(f.jar, vec![PathBuf::from("/d/libraries/com/paulscode/codecwav/20101023/codecwav-20101023.jar")]);
        assert!(f.native.is_empty() && f.native32.is_empty() && f.native64.is_empty());
        assert_eq!(remote_urls(&t, &ctx("linux")), vec!["https://libraries.minecraft.net/com/paulscode/codecwav/20101023/codecwav-20101023.jar"]);
        t.hint = "local".into();
        let dir = fixture("");
        assert_eq!(files(&t, &ctx("osx"), Some(&dir)).jar, vec![dir.join("codecwav-20101023.jar")]);
        assert_eq!(t.planned_downloads(&ctx("linux"), Some(&dir)), vec![PlannedDownload::Local { file_name: "codecwav-20101023.jar".into(), exists: true }]);
    }

    /// Library_test.cpp: test_onenine_native (lib-native.json, osx)
    #[test]
    fn onenine_native() {
        let t = read("lib-native.json");
        let f = files(&t, &ctx("osx"), None);
        assert!(f.jar.is_empty() && f.native32.is_empty() && f.native64.is_empty());
        assert_eq!(f.native, vec![PathBuf::from("/d/libraries/org/lwjgl/lwjgl/lwjgl-platform/2.9.4-nightly-20150209/lwjgl-platform-2.9.4-nightly-20150209-natives-osx.jar")]);
        assert_eq!(remote_urls(&t, &ctx("osx")), vec!["https://libraries.minecraft.net/org/lwjgl/lwjgl/lwjgl-platform/2.9.4-nightly-20150209/lwjgl-platform-2.9.4-nightly-20150209-natives-osx.jar"]);
    }

    /// Library_test.cpp: test_onenine_native_arch (lib-native-arch.json, windows)
    #[test]
    fn onenine_native_arch() {
        let t = read("lib-native-arch.json");
        let f = files(&t, &ctx("windows"), None);
        assert!(f.jar.is_empty() && f.native.is_empty());
        assert_eq!(f.native32, vec![PathBuf::from("/d/libraries/tv/twitch/twitch-platform/5.16/twitch-platform-5.16-natives-windows-32.jar")]);
        assert_eq!(f.native64, vec![PathBuf::from("/d/libraries/tv/twitch/twitch-platform/5.16/twitch-platform-5.16-natives-windows-64.jar")]);
        assert_eq!(remote_urls(&t, &ctx("windows")), vec![
            "https://libraries.minecraft.net/tv/twitch/twitch-platform/5.16/twitch-platform-5.16-natives-windows-32.jar",
            "https://libraries.minecraft.net/tv/twitch/twitch-platform/5.16/twitch-platform-5.16-natives-windows-64.jar",
        ]);
    }
}
