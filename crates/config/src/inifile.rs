//! Port of Prism's `settings/INIFile.cpp`: a flat `QMap<QString, QVariant>` loaded
//! through QSettings, with MultiMC legacy-format support and the 1.1/1.2 → 1.3
//! migrations.

use std::collections::BTreeMap;
use std::path::Path;

use base64::Engine as _;
use bora_qsettings::datastream::{self, QVariant};
use bora_qsettings::{Document, Flavor, Value};

use crate::fsx;
use crate::qjson;

pub const CURRENT_CONFIG_VERSION: &str = "1.3";

#[derive(Debug, thiserror::Error)]
pub enum IniError {
    #[error("I/O error on {path}: {source}")]
    Io { path: String, source: std::io::Error },
    #[error("format error in INI file {0} (is the file malformed or corrupted?)")]
    Format(String),
}

/// Key wrapper ordered like `QString` (UTF-16 code units), matching `QMap<QString, _>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QString(pub String);

impl Ord for QString {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.encode_utf16().cmp(other.0.encode_utf16())
    }
}
impl PartialOrd for QString {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// How the file was interpreted on load (useful for migration previews).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadedFormat {
    /// No `ConfigVersion`: MultiMC/old Prism line format.
    Legacy,
    V1_1,
    V1_2,
    /// `1.3` or any other version string (loaded as-is).
    Current,
}

#[derive(Debug, Clone)]
pub struct IniFile {
    values: BTreeMap<QString, Value>,
    flavor: Flavor,
    loaded_format: Option<LoadedFormat>,
}

impl Default for IniFile {
    fn default() -> Self {
        Self::new(Flavor::native())
    }
}

impl IniFile {
    pub fn new(flavor: Flavor) -> Self {
        IniFile { values: BTreeMap::new(), flavor, loaded_format: None }
    }

    pub fn loaded_format(&self) -> Option<LoadedFormat> {
        self.loaded_format
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.values.get(&QString(key.to_owned()))
    }

    pub fn contains(&self, key: &str) -> bool {
        self.values.contains_key(&QString(key.to_owned()))
    }

    pub fn set(&mut self, key: &str, value: Value) {
        self.values.insert(QString(key.to_owned()), value);
    }

    pub fn remove(&mut self, key: &str) -> Option<Value> {
        self.values.remove(&QString(key.to_owned()))
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.values.iter().map(|(k, v)| (k.0.as_str(), v))
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// `INIFile::loadFile(const QString&)`. A missing file behaves like Qt: empty
    /// settings, legacy branch (no `ConfigVersion`) → `ConfigVersion=1.3` inserted.
    pub fn load_file(path: &Path, flavor: Flavor) -> Result<Self, IniError> {
        let data = match std::fs::read(path) {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(IniError::Io { path: path.display().to_string(), source: e }),
        };
        Self::load_bytes(&data, flavor).map_err(|_| IniError::Format(path.display().to_string()))
    }

    /// `INIFile::loadFile` on in-memory data.
    pub fn load_bytes(data: &[u8], flavor: Flavor) -> Result<Self, IniError> {
        let parsed = Document::parse(data, flavor);
        if !parsed.format_ok {
            return Err(IniError::Format("<memory>".into()));
        }
        let doc = parsed.document;
        let mut ini = IniFile::new(flavor);

        match doc.get("ConfigVersion") {
            None | Some(Value::Invalid) => {
                for (k, v) in parse_old_file_format(data) {
                    let v = migrate_qbytearray_to_base64(&k, v);
                    ini.set(&k, v);
                }
                ini.set("ConfigVersion", Value::string(CURRENT_CONFIG_VERSION));
                ini.loaded_format = Some(LoadedFormat::Legacy);
            }
            Some(v) if v.to_qstring() == "1.1" => {
                for (k, v) in doc.iter() {
                    let v = migrate_qbytearray_to_base64(k, v.clone());
                    let s = v.to_qstring();
                    if needs_unquote(&s) {
                        ini.set(k, Value::String(unquote(s)));
                    } else {
                        ini.set(k, v);
                    }
                }
                ini.set("ConfigVersion", Value::string(CURRENT_CONFIG_VERSION));
                ini.loaded_format = Some(LoadedFormat::V1_1);
            }
            Some(v) if v.to_qstring() == "1.2" => {
                for (k, v) in doc.iter() {
                    ini.set(k, migrate_qbytearray_to_base64(k, v.clone()));
                }
                ini.set("ConfigVersion", Value::string(CURRENT_CONFIG_VERSION));
                ini.loaded_format = Some(LoadedFormat::V1_2);
            }
            Some(_) => {
                for (k, v) in doc.iter() {
                    ini.set(k, v.clone());
                }
                ini.loaded_format = Some(LoadedFormat::Current);
            }
        }
        Ok(ini)
    }

    /// Bytes `INIFile::saveFile` would write, given the file's current on-disk
    /// content (`existing`), which QSettings re-reads to keep key positions.
    pub fn to_bytes(&mut self, existing: Option<&[u8]>) -> Vec<u8> {
        if !self.contains("ConfigVersion") {
            self.set("ConfigVersion", Value::string(CURRENT_CONFIG_VERSION));
        }
        let mut doc = match existing {
            Some(bytes) => Document::parse(bytes, self.flavor).document,
            None => Document::new(self.flavor),
        };
        doc.replace_all(self.values.iter().map(|(k, v)| (k.0.as_str(), v.clone())));
        doc.to_bytes()
    }

    /// `INIFile::saveFile`, written atomically.
    pub fn save_file(&mut self, path: &Path) -> Result<(), IniError> {
        let existing = match std::fs::read(path) {
            Ok(d) => Some(d),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(IniError::Io { path: path.display().to_string(), source: e }),
        };
        let bytes = self.to_bytes(existing.as_deref());
        fsx::atomic_write(path, &bytes).map_err(|e| IniError::Io { path: path.display().to_string(), source: e })
    }
}

fn needs_unquote(s: &str) -> bool {
    (s.contains(';') || s.contains('=') || s.contains(',')) && s.ends_with('"') && s.starts_with('"')
}

/// Prism's `unquote` (QString::removeFirst/removeLast on a string that starts and
/// ends with a quote).
fn unquote(s: String) -> String {
    if !needs_unquote(&s) {
        return s;
    }
    let mut chars: Vec<char> = s.chars().collect();
    if !chars.is_empty() {
        chars.remove(0);
    }
    chars.pop();
    chars.into_iter().collect()
}

/// Prism's `unescape` for the legacy format.
fn unescape(orig: &str) -> String {
    let mut out = String::with_capacity(orig.len());
    let mut prev_backslash = false;
    for c in orig.chars() {
        if prev_backslash {
            match c {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                '#' => out.push('#'),
                other => out.push(other),
            }
            prev_backslash = false;
        } else if c == '\\' {
            prev_backslash = true;
        } else {
            out.push(c);
        }
    }
    out
}

/// `QString::indexOf(QChar, from)` on a char vector.
fn index_of(chars: &[char], needle: char, from: usize) -> Option<usize> {
    chars.get(from..)?.iter().position(|&c| c == needle).map(|p| p + from)
}

/// Bug-compatible port of Prism's `parseOldFileFormat`.
///
/// Notable quirks reproduced on purpose: the comment search starts at index 1 (a
/// `#` in column 0 is not a comment by itself), and when an unescaped `#` is found
/// the line is cut at the *first* `#` of the raw line, even if that one was escaped.
pub(crate) fn parse_old_file_format(data: &[u8]) -> Vec<(String, Value)> {
    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    let text = String::from_utf8_lossy(data);
    let mut out: Vec<(String, Value)> = Vec::new();
    for line_raw in text.split('\n') {
        let raw: Vec<char> = line_raw.chars().collect();
        let mut line: Vec<char> = raw.clone();
        let mut comment_index: usize = 0;
        while let Some(ci) = index_of(&line, '#', comment_index + 1) {
            comment_index = ci;
            if ci > 0 && line[ci - 1] == '\\' {
                continue;
            }
            let first_hash = index_of(&raw, '#', 0).unwrap_or(raw.len());
            let cut: String = raw[..first_hash.min(raw.len())].iter().collect();
            line = cut.trim().chars().collect();
        }
        let Some(eq) = index_of(&line, '=', 0) else { continue };
        let key: String = line[..eq].iter().collect::<String>().trim().to_owned();
        let value: String = line[eq + 1..].iter().collect::<String>().trim().to_owned();
        let value = unquote(unescape(&value));
        // QSettings::SettingsMap is a QMap: later duplicates win.
        if let Some(slot) = out.iter_mut().find(|(k, _)| *k == key) {
            slot.1 = Value::String(value);
        } else {
            out.push((key, Value::String(value)));
        }
    }
    out
}

const OTHER_BYTE_ARRAYS: &[&str] = &[
    "MainWindowState",
    "MainWindowGeometry",
    "ConsoleWindowState",
    "ConsoleWindowGeometry",
    "PagedGeometry",
    "NewInstanceGeometry",
    "ModDownloadGeometry",
    "RPDownloadGeometry",
    "TPDownloadGeometry",
    "ShaderDownloadGeometry",
];

/// `QVariant::toByteArray()`
fn to_byte_array(v: &Value) -> Vec<u8> {
    match v {
        Value::ByteArray(b) => b.clone(),
        Value::String(s) => s.as_bytes().to_vec(),
        _ => Vec::new(),
    }
}

/// `QVariant::toStringList()` including conversions from `@Variant` payloads.
fn to_string_list(v: &Value) -> Vec<String> {
    match v {
        Value::Variant(bytes) => match datastream::decode_variant(bytes) {
            Some(QVariant::StringList(l)) => l.into_iter().map(Option::unwrap_or_default).collect(),
            Some(QVariant::String(s)) => vec![s.unwrap_or_default()],
            _ => Vec::new(),
        },
        other => other.to_string_list(),
    }
}

/// `QVariant::toMap()`: only `@Variant(QVariantMap)` converts; strings give `{}`.
fn to_map(v: &Value) -> Option<QVariant> {
    match v {
        Value::Variant(bytes) => match datastream::decode_variant(bytes) {
            Some(m @ QVariant::Map(_)) => Some(m),
            _ => None,
        },
        _ => None,
    }
}

fn migrate_qbytearray_to_base64(key: &str, value: Value) -> Value {
    if key.starts_with("UI/") && key.ends_with("_Page/Columns") {
        return Value::String(base64::engine::general_purpose::STANDARD.encode(to_byte_array(&value)));
    }
    if OTHER_BYTE_ARRAYS.contains(&key) {
        return Value::String(String::from_utf8_lossy(&to_byte_array(&value)).into_owned());
    }
    if key == "linkedInstances" {
        return Value::String(qjson::string_list(&to_string_list(&value)));
    }
    if key == "Env" {
        let map = to_map(&value);
        if map.is_none() && matches!(&value, Value::String(s) if !s.is_empty() && s != "{}") {
            tracing::warn!("legacy Env value is not a QVariantMap; Prism converts it to {{}} as well");
        }
        return Value::String(qjson::variant_map(map.as_ref()));
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(s: &str) -> IniFile {
        IniFile::load_bytes(s.as_bytes(), Flavor::Unix).expect("load")
    }

    fn get(ini: &IniFile, k: &str) -> String {
        ini.get(k).map(Value::to_qstring).unwrap_or_else(|| "NOT SET".into())
    }

    /// Prism tests/INIFile_test.cpp: test_SaveAlreadyExistingFile
    #[test]
    fn prism_save_already_existing_file() {
        let content = "InstanceType=OneSix\niconKey=vanillia_icon\nname=Minecraft Vanillia\nOverrideCommands=true\nPreLaunchCommand=\"$INST_JAVA\" -jar packwiz-installer-bootstrap.jar link\nWrapperommand=\"\\\"$INST_JAVA\\\" -jar packwiz-installer-bootstrap.jar link =\"\n";
        let mut f1 = load(content);
        assert_eq!(f1.loaded_format(), Some(LoadedFormat::Legacy));
        assert_eq!(get(&f1, "PreLaunchCommand"), "\"$INST_JAVA\" -jar packwiz-installer-bootstrap.jar link");
        assert_eq!(get(&f1, "Wrapperommand"), "\"$INST_JAVA\" -jar packwiz-installer-bootstrap.jar link =");
        let saved = f1.to_bytes(Some(content.as_bytes()));
        let f2 = IniFile::load_bytes(&saved, Flavor::Unix).unwrap();
        assert_eq!(get(&f2, "PreLaunchCommand"), "\"$INST_JAVA\" -jar packwiz-installer-bootstrap.jar link");
        assert_eq!(get(&f2, "Wrapperommand"), "\"$INST_JAVA\" -jar packwiz-installer-bootstrap.jar link =");
        assert_eq!(get(&f2, "ConfigVersion"), "1.3");
        assert_eq!(f2.loaded_format(), Some(LoadedFormat::Current));
    }

    /// Prism tests/INIFile_test.cpp: test_SaveAlreadyExistingFileWithSpecialChars.
    /// QSettings writes the file *without* ConfigVersion, so Prism reads it back
    /// through the legacy parser and must still get identical strings.
    #[test]
    fn prism_save_existing_file_with_special_chars() {
        let originals = [
            ("simple", "value1"),
            ("withQuotes", r#""value2" with quotes"#),
            ("withSpecialCharacters", "env mesa=true"),
            ("withSpecialCharacters2", "1;2;3;4"),
            ("withAll", "val=\"$INST_JAVA\" -jar; ls "),
        ];
        let mut doc = bora_qsettings::Document::new(Flavor::Unix);
        for (k, v) in originals {
            doc.set(k, Value::string(v));
        }
        let written = doc.to_bytes();
        let mut f1 = IniFile::load_bytes(&written, Flavor::Unix).unwrap();
        assert_eq!(f1.loaded_format(), Some(LoadedFormat::Legacy));
        for (k, v) in originals {
            assert_eq!(get(&f1, k), v, "first load of {k}");
        }
        let saved = f1.to_bytes(Some(&written));
        let f2 = IniFile::load_bytes(&saved, Flavor::Unix).unwrap();
        for (k, v) in originals {
            assert_eq!(get(&f2, k), v, "second load of {k}");
        }
        assert_eq!(get(&f2, "ConfigVersion"), "1.3");
    }

    /// Prism tests/INIFile_test.cpp: test_SaveAlreadyExistingFileWithSpecialCharsV1
    #[test]
    fn prism_save_existing_file_with_special_chars_v1() {
        let content = "InstanceType=OneSix\nConfigVersion=1.1\niconKey=vanillia_icon\nname=Minecraft Vanillia\nOverrideCommands=true\nPreLaunchCommand=\"\\\"env mesa=true\\\"\"\n";
        let f1 = load(content);
        assert_eq!(get(&f1, "PreLaunchCommand"), "env mesa=true");
        assert_eq!(get(&f1, "ConfigVersion"), "1.3");
    }

    #[test]
    fn legacy_env_string_becomes_empty_object() {
        // QVariant(QString).toMap() is empty, so Prism turns a legacy Env string into {}.
        let f = load("InstanceType=OneSix\nEnv={\"A\":\"B\",\"C\":\"D\"}\n");
        assert_eq!(get(&f, "Env"), "{}");
    }

    #[test]
    fn legacy_comments_quirks() {
        let f = load("a=1 # comment\nb=x\\#y\n#c=3\nd=2#x\\#z\n");
        assert_eq!(get(&f, "a"), "1");
        assert_eq!(get(&f, "b"), "x#y");
        // '#' in column 0 is not seen as a comment (search starts at 1).
        assert_eq!(get(&f, "#c"), "3");
        assert_eq!(get(&f, "d"), "2");
    }

    #[test]
    fn legacy_escapes_and_quotes() {
        let f = load("notes=line1\\nline2\\ttab\\\\x\nq=\"a;b\"\nr=\"plain\"\n");
        assert_eq!(get(&f, "notes"), "line1\nline2\ttab\\x");
        assert_eq!(get(&f, "q"), "a;b");
        assert_eq!(get(&f, "r"), "\"plain\"");
    }

    #[test]
    fn legacy_migrations() {
        let f = load("UI/Mods_Page/Columns=abc\nMainWindowGeometry=geo\nlinkedInstances=inst1\n");
        assert_eq!(get(&f, "UI/Mods_Page/Columns"), "YWJj");
        assert_eq!(get(&f, "MainWindowGeometry"), "geo");
        assert_eq!(get(&f, "linkedInstances"), "[\"inst1\"]");
    }

    #[test]
    fn v1_2_migrates_bytearrays_and_lists() {
        let f = load("[General]\nConfigVersion=1.2\nMainWindowState=@ByteArray(AB\\xff)\nlinkedInstances=a, b\n\n[UI]\nMods_Page\\Columns=@ByteArray(xyz)\n");
        assert_eq!(f.loaded_format(), Some(LoadedFormat::V1_2));
        assert_eq!(get(&f, "ConfigVersion"), "1.3");
        assert_eq!(get(&f, "UI/Mods_Page/Columns"), "eHl6");
        assert_eq!(get(&f, "MainWindowState"), "AB\u{FFFD}");
        assert_eq!(get(&f, "linkedInstances"), "[\"a\",\"b\"]");
    }

    #[test]
    fn v1_1_unquotes() {
        let f = load("[General]\nConfigVersion=1.1\nJvmArgs=\"\\\"-Da=b\\\"\"\n");
        assert_eq!(f.loaded_format(), Some(LoadedFormat::V1_1));
        // QSettings already removed the outer quotes; the inner quoted value contains
        // '=' and is quoted again, so Prism strips one more pair.
        assert_eq!(get(&f, "JvmArgs"), "-Da=b");
    }

    #[test]
    fn current_format_is_preserved() {
        // What QSettings writes for Env={"A":"B"}: inner quotes escaped, no quoting.
        let f = load("[General]\nConfigVersion=1.3\nEnv={\\\"A\\\":\\\"B\\\"}\nname=\"x;y\"\n");
        assert_eq!(get(&f, "Env"), "{\"A\":\"B\"}");
        assert_eq!(get(&f, "name"), "x;y");
        // An unescaped JSON value is read the Qt way: '"' toggles quoting.
        let f = load("[General]\nConfigVersion=1.3\nEnv={\"A\":\"B\"}\n");
        assert_eq!(get(&f, "Env"), "{A:B}");
    }

    #[test]
    fn malformed_section_fails_like_prism() {
        assert!(IniFile::load_bytes(b"[General\nConfigVersion=1.3\n", Flavor::Unix).is_err());
    }

    #[test]
    fn save_adds_config_version() {
        let mut f = IniFile::new(Flavor::Unix);
        f.set("name", Value::string("x"));
        assert_eq!(String::from_utf8(f.to_bytes(None)).unwrap(), "[General]\nConfigVersion=1.3\nname=x\n");
    }
}
