//! Reimplementation of Qt 6's `QSettings` INI format.
//!
//! Prism Launcher (and MultiMC/PolyMC before it) persist `prismlauncher.cfg` and
//! every `instance.cfg` through `QSettings(QSettings::IniFormat)`. A generic INI
//! parser does not round-trip those files: Qt has its own key escaping (`%XX`,
//! `%UXXXX`, `/` ↔ `\`), value escaping and quoting, comma-separated string lists,
//! `@`-prefixed special values and a `[General]` section convention.
//!
//! This crate ports the relevant parts of Qt 6.8 `src/corelib/io/qsettings.cpp`
//! (`readIniLine`, `readIniFile`, `readIniSection`, `writeIniFile`,
//! `iniEscapedKey`, `iniUnescapedKey`, `iniEscapedString`,
//! `iniUnescapedStringList`, `variantToString`, `stringToVariant`).
//!
//! Platform differences reproduced via [`Flavor`]:
//! * **Unix** (Linux, macOS, …): keys are case-sensitive and Qt forgets the original
//!   key order, so output is sorted by section and key; line ending `\n`.
//! * **Windows**: keys are case-insensitive, original section/key order is kept
//!   (new keys are written first in their section, new sections first), `\r\n`.

pub mod datastream;
mod escape;

use std::cmp::Ordering;
use std::collections::BTreeMap;

pub use escape::qstring_to_int;

/// A value as QSettings would hand it back from an INI file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// `@Invalid()` (also how Qt writes an empty list).
    Invalid,
    String(String),
    /// `@ByteArray(...)`
    ByteArray(Vec<u8>),
    /// Comma-separated list (`QStringList`, or `QVariantList` when an item was a
    /// special `@...` value).
    List(Vec<Value>),
    Rect(i32, i32, i32, i32),
    Size(i32, i32),
    Point(i32, i32),
    /// `@Variant(...)`: raw QDataStream (Qt_4_0) bytes, preserved verbatim.
    Variant(Vec<u8>),
    /// `@DateTime(...)`: raw QDataStream (Qt_5_6) bytes, preserved verbatim.
    DateTime(Vec<u8>),
}

impl Value {
    pub fn string(s: impl Into<String>) -> Self {
        Value::String(s.into())
    }

    /// `QVariant::toString()` for the kinds that convert; lists and binary
    /// payloads yield an empty string like Qt does.
    pub fn to_qstring(&self) -> String {
        match self {
            Value::String(s) => s.clone(),
            Value::ByteArray(b) => String::from_utf8_lossy(b).into_owned(),
            _ => String::new(),
        }
    }

    /// `QVariant::toStringList()`.
    pub fn to_string_list(&self) -> Vec<String> {
        match self {
            Value::List(items) => items.iter().map(Value::to_qstring).collect(),
            Value::String(s) => vec![s.clone()],
            _ => Vec::new(),
        }
    }

    /// `QVariant::isValid()`.
    pub fn is_valid(&self) -> bool {
        !matches!(self, Value::Invalid)
    }
}

/// Which platform's QSettings behaviour to reproduce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flavor {
    Unix,
    Windows,
}

impl Flavor {
    pub const fn native() -> Self {
        if cfg!(windows) { Flavor::Windows } else { Flavor::Unix }
    }

    fn eol(self) -> &'static [u8] {
        match self {
            Flavor::Unix => b"\n",
            Flavor::Windows => b"\r\n",
        }
    }
}

/// Map key compared like `QString` (UTF-16 code unit order).
#[derive(Debug, Clone, PartialEq, Eq)]
struct QKey(String);

fn qstring_cmp(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

impl Ord for QKey {
    fn cmp(&self, other: &Self) -> Ordering {
        qstring_cmp(&self.0, &other.0)
    }
}
impl PartialOrd for QKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    original_key: String,
    /// `-1` = unknown/new (Qt's `originalKeyPosition`).
    position: i64,
    value: Value,
}

/// A parsed settings file: the `ParsedSettingsMap` of QSettings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document {
    flavor: Flavor,
    entries: BTreeMap<QKey, Entry>,
}

/// Outcome of [`Document::parse`]. The document is populated as far as possible
/// even on errors, like Qt.
#[derive(Debug)]
pub struct Parsed {
    pub document: Document,
    /// `false` when `readIniFile` failed (a `[section` without `]`). Qt reports this
    /// as `QSettings::FormatError` immediately after construction.
    pub format_ok: bool,
    /// `false` when a section contained a non-comment line without `=`. Qt only
    /// reports this lazily (when the section is first accessed), so callers that
    /// check `status()` right after opening (Prism's `INIFile::loadFile`) never
    /// see it.
    pub sections_ok: bool,
}

const SPACE: u8 = 1;
const SPECIAL: u8 = 2;

fn char_traits(c: u8) -> u8 {
    match c {
        b'\t' => SPACE,
        b'\n' | b'\r' => SPACE | SPECIAL,
        b' ' => SPACE,
        b'"' | b';' | b'=' | b'\\' => SPECIAL,
        _ => 0,
    }
}

/// `QConfFileSettingsPrivate::readIniLine`. Returns `(line_start, line_len, equals_pos)`.
fn read_ini_line(data: &[u8], data_pos: &mut usize) -> Option<(usize, usize, Option<usize>)> {
    let data_len = data.len();
    let mut in_quotes = false;
    let mut equals_pos: Option<usize> = None;

    let mut line_start = *data_pos;
    while line_start < data_len && char_traits(data[line_start]) & SPACE != 0 {
        line_start += 1;
    }

    let mut i = line_start;
    'outer: while i < data_len {
        let mut ch = data[i];
        while char_traits(ch) & SPECIAL == 0 {
            i += 1;
            if i == data_len {
                break 'outer;
            }
            ch = data[i];
        }
        i += 1;
        match ch {
            b'=' => {
                if !in_quotes && equals_pos.is_none() {
                    equals_pos = Some(i - 1);
                }
            }
            b'\n' | b'\r' => {
                if i == line_start + 1 {
                    line_start += 1;
                } else if !in_quotes {
                    i -= 1;
                    break 'outer;
                }
            }
            b'\\' => {
                if i < data_len {
                    let c = data[i];
                    i += 1;
                    if i < data_len {
                        let c2 = data[i];
                        if (c == b'\n' && c2 == b'\r') || (c == b'\r' && c2 == b'\n') {
                            i += 1;
                        }
                    }
                }
            }
            b'"' => in_quotes = !in_quotes,
            _ => {
                debug_assert_eq!(ch, b';');
                if i == line_start + 1 {
                    while i < data_len && data[i] != b'\n' && data[i] != b'\r' {
                        i += 1;
                    }
                    while i < data_len && char_traits(data[i]) & SPACE != 0 {
                        i += 1;
                    }
                    line_start = i;
                } else if !in_quotes {
                    i -= 1;
                    break 'outer;
                }
            }
        }
    }

    *data_pos = i;
    let line_len = i - line_start;
    (line_len > 0).then_some((line_start, line_len, equals_pos))
}

fn trim_ascii(mut s: &[u8]) -> &[u8] {
    let is_ws = |c: &u8| matches!(c, b' ' | b'\t' | b'\n' | 0x0B | 0x0C | b'\r');
    while s.first().is_some_and(is_ws) {
        s = &s[1..];
    }
    while s.last().is_some_and(is_ws) {
        s = &s[..s.len() - 1];
    }
    s
}

impl Document {
    pub fn new(flavor: Flavor) -> Self {
        Document { flavor, entries: BTreeMap::new() }
    }

    pub fn flavor(&self) -> Flavor {
        self.flavor
    }

    fn norm(&self, key: &str) -> QKey {
        match self.flavor {
            Flavor::Unix => QKey(key.to_owned()),
            Flavor::Windows => QKey(key.to_lowercase()),
        }
    }

    /// Parse INI bytes like `QConfFileSettingsPrivate::readIniFile` +
    /// `readIniSection`.
    pub fn parse(data: &[u8], flavor: Flavor) -> Parsed {
        let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
        let mut doc = Document::new(flavor);
        let mut ok = true;
        let mut sections_ok = true;

        // Unparsed sections: normalized section key -> (original section, position, bytes)
        let mut sections: BTreeMap<QKey, (String, i64, Vec<u8>)> = BTreeMap::new();
        let mut current_section = String::new();
        let mut current_section_start = 0usize;
        let mut data_pos = 0usize;
        let mut position: i64 = 0;
        let mut section_position: i64 = 0;
        let flush = |sections: &mut BTreeMap<QKey, (String, i64, Vec<u8>)>,
                         current_section: &str,
                         start: usize,
                         end: usize,
                         section_position: &mut i64,
                         position: &mut i64| {
            let key = match flavor {
                Flavor::Unix => QKey(current_section.to_owned()),
                Flavor::Windows => QKey(current_section.to_lowercase()),
            };
            let entry = sections.entry(key).or_insert_with(|| (current_section.to_owned(), *section_position, Vec::new()));
            if !entry.2.is_empty() {
                entry.2.push(b'\n');
            }
            if start < end {
                entry.2.extend_from_slice(&data[start..end]);
            }
            *position += 1;
            *section_position = *position;
        };

        while let Some((line_start, line_len, _eq)) = read_ini_line(data, &mut data_pos) {
            let line = &data[line_start..line_start + line_len];
            if line.first() == Some(&b'[') {
                flush(&mut sections, &current_section, current_section_start, line_start, &mut section_position, &mut position);
                let idx = match line.iter().position(|&c| c == b']') {
                    Some(idx) => idx,
                    None => {
                        ok = false;
                        line_len
                    }
                };
                let ini_section = trim_ascii(&line[1..idx]);
                if ini_section.eq_ignore_ascii_case(b"general") {
                    current_section.clear();
                } else {
                    if ini_section.eq_ignore_ascii_case(b"%general") {
                        current_section = ini_section[1..].iter().map(|&b| b as char).collect();
                    } else {
                        let mut units = Vec::new();
                        escape::unescape_key(ini_section, &mut units);
                        current_section = String::from_utf16_lossy(&units);
                    }
                    current_section.push('/');
                }
                current_section_start = data_pos;
            }
            position += 1;
        }
        // After the loop Qt's lineStart == data.size().
        flush(&mut sections, &current_section, current_section_start, data.len(), &mut section_position, &mut position);

        // ensureAllSectionsParsed iterates sections in map order.
        for (_k, (section, section_pos, bytes)) in sections {
            if !doc.read_section(&section, section_pos, &bytes) {
                sections_ok = false;
            }
        }

        Parsed { document: doc, format_ok: ok, sections_ok }
    }

    fn read_section(&mut self, section: &str, section_pos: i64, data: &[u8]) -> bool {
        let mut ok = true;
        let mut data_pos = 0usize;
        let mut position = section_pos;
        while let Some((line_start, line_len, equals_pos)) = read_ini_line(data, &mut data_pos) {
            let line = &data[line_start..line_start + line_len];
            let Some(eq) = equals_pos else {
                if line.first() != Some(&b';') {
                    ok = false;
                }
                continue;
            };
            let eq = eq - line_start;
            let key_bytes = trim_ascii(&line[..eq]);
            let value_bytes = &line[eq + 1..];

            let mut key_units: Vec<u16> = section.encode_utf16().collect();
            escape::unescape_key(key_bytes, &mut key_units);
            let key = String::from_utf16_lossy(&key_units);

            let value = match escape::unescape_string_list(value_bytes) {
                escape::Unescaped::List(items) => escape::string_list_to_value(items),
                escape::Unescaped::String(s) => escape::string_to_value(&s),
            };
            self.insert_parsed(key, position, value);
            position += 1;
        }
        ok
    }

    fn insert_parsed(&mut self, key: String, position: i64, value: Value) {
        let position = match self.flavor {
            Flavor::Unix => -1, // QT_QSETTINGS_ALWAYS_CASE_SENSITIVE_AND_FORGET_ORIGINAL_KEY_ORDER
            Flavor::Windows => position,
        };
        let nk = self.norm(&key);
        match self.entries.get_mut(&nk) {
            // QMap::insert keeps the existing key object (original case + position).
            Some(e) => e.value = value,
            None => {
                self.entries.insert(nk, Entry { original_key: key, position, value });
            }
        }
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.entries.get(&self.norm(key)).map(|e| &e.value)
    }

    pub fn contains(&self, key: &str) -> bool {
        self.entries.contains_key(&self.norm(key))
    }

    /// Keys as QSettings would report them (original case), in map order.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.entries.values().map(|e| e.original_key.as_str())
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.entries.values().map(|e| (e.original_key.as_str(), &e.value))
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// `QSettings::setValue` on a document that was loaded from disk: an existing
    /// key keeps its original spelling and position, a new key gets position -1.
    pub fn set(&mut self, key: &str, value: Value) {
        let nk = self.norm(key);
        match self.entries.get_mut(&nk) {
            Some(e) => e.value = value,
            None => {
                self.entries.insert(nk, Entry { original_key: key.to_owned(), position: -1, value });
            }
        }
    }

    /// Remove `key` and every key below `key/` (`QSettings::remove`).
    pub fn remove(&mut self, key: &str) {
        let nk = self.norm(key);
        let prefix = format!("{}/", nk.0);
        self.entries.retain(|k, _| k != &nk && !k.0.starts_with(&prefix));
    }

    /// Reproduce Prism's `INIFile::saveFile`: open the existing file, `clear()`,
    /// then `setValue` every entry of `values` (a `QMap<QString, QVariant>`).
    pub fn replace_all<'a>(&mut self, values: impl IntoIterator<Item = (&'a str, Value)>) {
        let old = std::mem::take(&mut self.entries);
        for (key, value) in values {
            let nk = self.norm(key);
            let entry = match old.get(&nk) {
                Some(o) => Entry { original_key: o.original_key.clone(), position: o.position, value },
                None => Entry { original_key: key.to_owned(), position: -1, value },
            };
            self.entries.insert(nk, entry);
        }
    }

    /// Serialise like `QConfFileSettingsPrivate::writeIniFile`.
    pub fn to_bytes(&self) -> Vec<u8> {
        struct Section<'a> {
            position: i64,
            keys: Vec<(i64, String, &'a Value)>,
        }
        let mut ini_map: BTreeMap<QKey, Section<'_>> = BTreeMap::new();
        for e in self.entries.values() {
            let (section, key) = match e.original_key.find('/') {
                Some(p) => (e.original_key[..p].to_owned(), e.original_key[p + 1..].to_owned()),
                None => (String::new(), e.original_key.clone()),
            };
            let s = ini_map.entry(QKey(section)).or_insert(Section { position: -1, keys: Vec::new() });
            // "-1 means infinity"
            if (e.position as u64) < (s.position as u64) {
                s.position = e.position;
            }
            s.keys.push((e.position, key, &e.value));
        }

        let mut sections: Vec<(&QKey, &mut Section<'_>)> = ini_map.iter_mut().collect();
        sections.sort_by(|a, b| a.1.position.cmp(&b.1.position).then_with(|| a.0.cmp(b.0)));

        let eol = self.flavor.eol();
        let mut out = Vec::new();
        for (j, (name, section)) in sections.into_iter().enumerate() {
            let mut real = Vec::new();
            escape::escape_key(&name.0, &mut real);
            let header: Vec<u8> = if real.is_empty() {
                b"[General]".to_vec()
            } else if real.eq_ignore_ascii_case(b"general") {
                b"[%General]".to_vec()
            } else {
                let mut h = vec![b'['];
                h.extend_from_slice(&real);
                h.push(b']');
                h
            };
            if j != 0 {
                out.extend_from_slice(eol);
            }
            out.extend_from_slice(&header);
            out.extend_from_slice(eol);

            section.keys.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| qstring_cmp(&a.1, &b.1)));
            for (_pos, key, value) in &section.keys {
                escape::escape_key(key, &mut out);
                out.push(b'=');
                write_value(value, &mut out);
                out.extend_from_slice(eol);
            }
        }
        out
    }
}

fn write_value(value: &Value, out: &mut Vec<u8>) {
    match value {
        Value::List(items) => {
            let strs: Vec<Vec<u16>> = items.iter().map(escape::variant_to_string).collect();
            escape::escape_string_list(&strs, out);
        }
        other => escape::escape_string(&escape::variant_to_string(other), out),
    }
}

/// `QVariant(QString).toBool()`: false for empty, `"0"` and `"false"` (any case).
pub fn qstring_to_bool(s: &str) -> bool {
    !(s.is_empty() || s == "0" || s.eq_ignore_ascii_case("false"))
}

#[cfg(test)]
mod tests;
