//! Port of Prism's `translations/POTranslator.cpp`: a `.po` file in the
//! `translations` folder is used for its language instead of the `.qm`.
//! `msgctxt` is `context` or `context|disambiguation`; plural forms are not
//! read (Prism ignores `n`).

use std::collections::HashMap;

use crate::Error;

#[derive(Debug, Clone, Default)]
struct Entry {
    text: String,
    fuzzy: bool,
}

#[derive(Debug, Clone, Default)]
pub struct PoFile {
    /// `context|id`
    mapping: HashMap<Vec<u8>, Entry>,
    /// `context|id@disambiguation`
    disambiguated: HashMap<Vec<u8>, Entry>,
}

/// `ParserArray::chompString`: a quoted C string with its escapes. Indices
/// follow Prism's loop, including its quirks: the character right after an
/// octal or hex escape is skipped, and an escape running into the closing
/// quote is an error.
fn chomp_string(line: &[u8], out: &mut Vec<u8>) -> bool {
    let size = line.len();
    if size < 2 || line[0] != b'"' || line[size - 1] != b'"' {
        return false;
    }
    let mut msg = Vec::new();
    let mut escape = false;
    let mut i = 1;
    while i < size - 1 {
        let c = line[i];
        if escape {
            match c {
                b'r' => msg.push(b'\r'),
                b'n' => msg.push(b'\n'),
                b't' => msg.push(b'\t'),
                b'v' => msg.push(0x0b),
                b'a' => msg.push(0x07),
                b'b' => msg.push(0x08),
                b'f' => msg.push(0x0c),
                b'"' => msg.push(b'"'),
                b'\\' => msg.push(b'\\'),
                b'0'..=b'7' | b'x' => {
                    let (radix, start) = if c == b'x' { (16, i + 1) } else { (8, i) };
                    i = start;
                    let digit = |b: u8| if radix == 16 { b.is_ascii_hexdigit() } else { (b'0'..=b'7').contains(&b) };
                    while digit(line[i]) {
                        i += 1;
                        if i == size - 1 {
                            return false;
                        }
                    }
                    let digits = std::str::from_utf8(&line[start..i]).unwrap_or("");
                    // QByteArray::toUInt; 0 when there are no digits.
                    msg.push(u32::from_str_radix(digits, radix).unwrap_or(0) as u8);
                }
                _ => return false,
            }
            escape = false;
        } else if c == b'\\' {
            escape = true;
        } else {
            msg.push(c);
        }
        i += 1;
    }
    if escape {
        return false;
    }
    out.extend(msg);
    true
}

#[derive(PartialEq)]
enum Mode {
    First,
    Context,
    Id,
    Str,
}

impl PoFile {
    /// `POTranslatorPrivate::reload`. Prism keeps nothing from a file with a
    /// bad line; this returns the line instead.
    pub fn parse(data: &[u8]) -> Result<PoFile, Error> {
        let mut po = PoFile::default();
        let (mut context, mut disambiguation, mut id, mut text) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let (mut fuzzy, mut next_fuzzy) = (false, false);
        let mut mode = Mode::First;
        let end_entry = |po: &mut PoFile, context: &mut Vec<u8>, disambiguation: &mut Vec<u8>, id: &mut Vec<u8>, text: &mut Vec<u8>, fuzzy: &mut bool, next_fuzzy: &mut bool| {
            // The header has an empty id.
            if !id.is_empty() {
                let entry = Entry { text: String::from_utf8_lossy(text).into_owned(), fuzzy: *fuzzy };
                let key = [context.as_slice(), b"|", id.as_slice()].concat();
                if !disambiguation.is_empty() {
                    po.disambiguated.insert([key.as_slice(), b"@", disambiguation.as_slice()].concat(), entry.clone());
                }
                po.mapping.insert(key, entry);
            }
            context.clear();
            disambiguation.clear();
            id.clear();
            text.clear();
            *fuzzy = *next_fuzzy;
            *next_fuzzy = false;
        };
        for (number, line) in data.split(|b| *b == b'\n').enumerate() {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            let bad = || Error::BadPo(number + 1);
            if line.is_empty() {
                continue;
            }
            if line[0] == b'#' {
                if line.windows(7).any(|w| w == b", fuzzy") {
                    next_fuzzy = true;
                }
            } else if line[0] == b'"' {
                let out = match mode {
                    Mode::First => return Err(bad()),
                    Mode::Str => &mut text,
                    Mode::Context => &mut context,
                    Mode::Id => &mut id,
                };
                if !chomp_string(line, out) {
                    return Err(bad());
                }
            } else if let Some(rest) = line.strip_prefix(b"msgctxt ") {
                match mode {
                    Mode::First => {}
                    Mode::Str => end_entry(&mut po, &mut context, &mut disambiguation, &mut id, &mut text, &mut fuzzy, &mut next_fuzzy),
                    Mode::Context | Mode::Id => return Err(bad()),
                }
                if chomp_string(rest, &mut context) {
                    if let Some(bar) = context.iter().position(|b| *b == b'|') {
                        let after = context[bar + 1..].to_vec();
                        let next = after.iter().position(|b| *b == b'|').unwrap_or(after.len());
                        disambiguation = after[..next].to_vec();
                        context.truncate(bar);
                    }
                    mode = Mode::Context;
                }
            } else if let Some(rest) = line.strip_prefix(b"msgid ") {
                match mode {
                    Mode::Context | Mode::First => {}
                    Mode::Str => end_entry(&mut po, &mut context, &mut disambiguation, &mut id, &mut text, &mut fuzzy, &mut next_fuzzy),
                    Mode::Id => return Err(bad()),
                }
                if chomp_string(rest, &mut id) {
                    mode = Mode::Id;
                }
            } else if let Some(rest) = line.strip_prefix(b"msgstr ") {
                if mode != Mode::Id {
                    return Err(bad());
                }
                if chomp_string(rest, &mut text) {
                    mode = Mode::Str;
                }
            } else {
                // "I did not understand line": logged and skipped.
            }
        }
        end_entry(&mut po, &mut context, &mut disambiguation, &mut id, &mut text, &mut fuzzy, &mut next_fuzzy);
        Ok(po)
    }

    /// `POTranslator::translate`. An empty `msgstr` is not a translation.
    pub fn translate(&self, context: &str, source: &str, disambiguation: &str) -> Option<String> {
        let key = [context.as_bytes(), b"|", source.as_bytes()].concat();
        let found = (!disambiguation.is_empty())
            .then(|| self.disambiguated.get(&[key.as_slice(), b"@", disambiguation.as_bytes()].concat()))
            .flatten()
            .or_else(|| self.mapping.get(&key))?;
        (!found.text.is_empty()).then(|| found.text.clone())
    }

    /// Whether the entry is marked `#, fuzzy` (Prism logs it and still uses it).
    pub fn is_fuzzy(&self, context: &str, source: &str) -> bool {
        self.mapping.get(&[context.as_bytes(), b"|", source.as_bytes()].concat()).is_some_and(|e| e.fuzzy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PO: &str = r#"# Header
msgid ""
msgstr ""
"Language: de\n"

msgctxt "MainWindow"
msgid "&Launch"
msgstr "&Starten"

#, fuzzy
msgctxt "MainWindow"
msgid "&Kill"
msgstr "&Beenden"

msgctxt "MainWindow|verb"
msgid "Open"
msgstr "Öffnen"

msgctxt "MainWindow"
msgid "Long"
msgstr "Erste Zeile\n"
"zweite \"Zeile\" \t\101-\x42-"

msgctxt "MainWindow"
msgid "Empty"
msgstr ""
"#;

    #[test]
    fn reads_prism_po_files() {
        let po = PoFile::parse(PO.as_bytes()).unwrap();
        assert_eq!(po.translate("MainWindow", "&Launch", "").as_deref(), Some("&Starten"));
        assert_eq!(po.translate("MainWindow", "&Kill", "").as_deref(), Some("&Beenden"));
        assert!(po.is_fuzzy("MainWindow", "&Kill"));
        assert!(!po.is_fuzzy("MainWindow", "&Launch"));
        // "context|disambiguation": found with it, and also as the plain context.
        assert_eq!(po.translate("MainWindow", "Open", "verb").as_deref(), Some("Öffnen"));
        assert_eq!(po.translate("MainWindow", "Open", "").as_deref(), Some("Öffnen"));
        assert_eq!(po.translate("MainWindow", "Long", "").as_deref(), Some("Erste Zeile\nzweite \"Zeile\" \tAB"));
        assert_eq!(po.translate("MainWindow", "Empty", ""), None);
        assert_eq!(po.translate("Other", "&Launch", ""), None);
    }

    #[test]
    fn a_bad_line_is_an_error() {
        assert_eq!(PoFile::parse(b"\"stray string\"\n").unwrap_err(), Error::BadPo(1));
        assert_eq!(PoFile::parse(b"msgid \"a\"\nmsgid \"b\"\n").unwrap_err(), Error::BadPo(2));
        assert_eq!(PoFile::parse(b"msgstr \"a\"\n").unwrap_err(), Error::BadPo(1));
    }
}
