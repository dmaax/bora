//! The `.qm` format (qtbase `src/corelib/kernel/qtranslator.cpp`, written by
//! linguist's `lrelease`, `src/linguist/shared/qm.cpp`):
//!
//! * a 16-byte magic number;
//! * blocks of `tag: u8, length: u32 BE, data` — `Hashes` (0x42), `Messages`
//!   (0x69), `Contexts` (0x2f), `NumerusRules` (0x88), `Dependencies` (0x96),
//!   `Language` (0xa7); a zero tag or length ends the list;
//! * `Hashes`: `(elfHash(source + comment): u32, offset: u32)` pairs sorted by
//!   hash; the offset points into `Messages`;
//! * a message is a list of `tag: u8` items: `Translation` (3, a u32 byte
//!   length and UTF-16 BE; `0xffffffff` = none), `SourceText` (6), `Context`
//!   (7) and `Comment` (8) (a u32 length and UTF-8), `Obsolete1` (5, a u32),
//!   ended by `End` (1). lrelease may drop the context, source and comment
//!   of messages whose hash is unique; such messages match anything with
//!   that hash.

use crate::Error;

/// `QTranslator`'s magic number.
pub const MAGIC: [u8; 16] = [0x3c, 0xb8, 0x64, 0x18, 0xca, 0xef, 0x9c, 0x95, 0xcd, 0x21, 0x1c, 0xbf, 0x60, 0xa1, 0xbd, 0xdd];

const TAG_CONTEXTS: u8 = 0x2f;
const TAG_HASHES: u8 = 0x42;
const TAG_MESSAGES: u8 = 0x69;
const TAG_NUMERUS_RULES: u8 = 0x88;
const TAG_LANGUAGE: u8 = 0xa7;

const MSG_END: u8 = 1;
const MSG_TRANSLATION: u8 = 3;
const MSG_OBSOLETE1: u8 = 5;
const MSG_SOURCE_TEXT: u8 = 6;
const MSG_CONTEXT: u8 = 7;
const MSG_COMMENT: u8 = 8;

/// A loaded `.qm` file.
#[derive(Debug, Clone, Default)]
pub struct QmFile {
    data: Vec<u8>,
    hashes: (usize, usize),
    messages: (usize, usize),
    contexts: Option<(usize, usize)>,
    numerus_rules: (usize, usize),
    language: String,
}

fn read32(data: &[u8], at: usize) -> Option<u32> {
    data.get(at..at + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

fn read16(data: &[u8], at: usize) -> Option<u16> {
    data.get(at..at + 2).map(|b| u16::from_be_bytes([b[0], b[1]]))
}

/// `elfHash` of qtranslator.cpp (`elfHash_continue` + `elfHash_finish`).
fn elf_hash(parts: &[&[u8]]) -> u32 {
    let mut h: u32 = 0;
    for byte in parts.iter().flat_map(|p| p.iter()) {
        h = (h << 4).wrapping_add(u32::from(*byte));
        let g = h & 0xf000_0000;
        if g != 0 {
            h ^= g >> 24;
        }
        h &= !g;
    }
    if h == 0 { 1 } else { h }
}

/// `numerusHelper`: the plural form of `n` under the file's rules.
fn numerus(n: i32, rules: &[u8]) -> usize {
    const OP_MASK: u8 = 0x07;
    const NOT: u8 = 0x08;
    const MOD_10: u8 = 0x10;
    const MOD_100: u8 = 0x20;
    const LEAD_1000: u8 = 0x40;
    const AND: u8 = 0xfd;
    const OR: u8 = 0xfe;
    let at = |i: usize| rules.get(i).copied();
    let mut result = 0;
    let mut i = 0;
    if rules.is_empty() {
        return 0;
    }
    loop {
        let mut or_value = false;
        loop {
            let mut and_value = true;
            loop {
                let (Some(opcode), Some(right)) = (at(i), at(i + 1)) else { return 0 };
                i += 2;
                let mut left = n;
                if opcode & MOD_10 != 0 {
                    left %= 10;
                } else if opcode & MOD_100 != 0 {
                    left %= 100;
                } else if opcode & LEAD_1000 != 0 {
                    while left >= 1000 {
                        left /= 1000;
                    }
                }
                let right = i32::from(right);
                let mut value = match opcode & OP_MASK {
                    1 => left == right,
                    2 => left < right,
                    3 => left <= right,
                    4 => {
                        let Some(top) = at(i) else { return 0 };
                        i += 1;
                        left >= right && left <= i32::from(top)
                    }
                    _ => true,
                };
                if opcode & NOT != 0 {
                    value = !value;
                }
                and_value = and_value && value;
                if at(i) != Some(AND) {
                    break;
                }
                i += 1;
            }
            or_value = or_value || and_value;
            if at(i) != Some(OR) {
                break;
            }
            i += 1;
        }
        if or_value {
            return result;
        }
        result += 1;
        if i >= rules.len() {
            return result;
        }
        i += 1; // Q_NEWRULE
    }
}

impl QmFile {
    /// `QTranslatorPrivate::do_load`.
    pub fn parse(data: Vec<u8>) -> Result<QmFile, Error> {
        if !data.starts_with(&MAGIC) {
            return Err(Error::BadMagic);
        }
        let mut file = QmFile { data, ..QmFile::default() };
        let end = file.data.len();
        let mut at = MAGIC.len();
        while end >= 5 && at < end - 5 {
            let tag = file.data[at];
            let len = read32(&file.data, at + 1).ok_or(Error::Truncated)? as usize;
            at += 5;
            if tag == 0 || len == 0 {
                break;
            }
            if end - at < len {
                return Err(Error::Truncated);
            }
            let block = (at, len);
            match tag {
                TAG_LANGUAGE => file.language = String::from_utf8_lossy(&file.data[at..at + len]).into_owned(),
                TAG_CONTEXTS => file.contexts = Some(block),
                TAG_HASHES => file.hashes = block,
                TAG_MESSAGES => file.messages = block,
                TAG_NUMERUS_RULES => file.numerus_rules = block,
                // Dependencies: other catalogs to load; Prism's have none.
                _ => {}
            }
            at += len;
        }
        if file.hashes.1 == 0 || file.messages.1 == 0 {
            return Err(Error::Empty);
        }
        Ok(file)
    }

    /// The language the file declares (`QTranslator::language`), may be empty.
    pub fn language(&self) -> &str {
        &self.language
    }

    fn block(&self, (at, len): (usize, usize)) -> &[u8] {
        &self.data[at..at + len]
    }

    /// The `Contexts` hash table: `false` when the context is surely absent.
    fn has_context(&self, context: &str) -> bool {
        let Some(block) = self.contexts else { return true };
        let table = self.block(block);
        let Some(size) = read16(table, 0).filter(|s| *s > 0) else { return false };
        let g = elf_hash(&[context.as_bytes()]) % u32::from(size);
        let Some(off) = read16(table, 2 + 2 * g as usize) else { return false };
        if off == 0 {
            return false;
        }
        let mut at = 2 + 2 * usize::from(size) + 2 * usize::from(off);
        loop {
            let Some(&len) = table.get(at) else { return false };
            at += 1;
            if len == 0 {
                return false;
            }
            let len = usize::from(len);
            if table.get(at..at + len) == Some(context.as_bytes()) {
                return true;
            }
            at += len;
        }
    }

    /// `getMessage`: the translation of the message at `offset`, if it is the one asked for.
    fn message(&self, offset: usize, context: &str, source: &str, comment: &str, mut numerus: usize) -> Option<String> {
        let messages = self.block(self.messages);
        let mut at = offset;
        let mut found: Option<&[u8]> = None;
        let text = |at: usize| -> Option<(&[u8], usize)> {
            let len = read32(messages, at)? as usize;
            Some((messages.get(at + 4..at + 4 + len)?, at + 4 + len))
        };
        loop {
            let tag = messages.get(at).copied().unwrap_or(MSG_END);
            at += 1;
            match tag {
                MSG_END => break,
                MSG_TRANSLATION => {
                    let len = read32(messages, at)?;
                    // Odd (0xffffffff): no translation.
                    if len & 1 != 0 {
                        return None;
                    }
                    let bytes = messages.get(at + 4..at + 4 + len as usize)?;
                    if numerus == 0 {
                        found = Some(bytes);
                    }
                    numerus = numerus.wrapping_sub(1);
                    at += 4 + len as usize;
                }
                MSG_OBSOLETE1 => at += 4,
                MSG_SOURCE_TEXT | MSG_CONTEXT => {
                    let (bytes, next) = text(at)?;
                    let wanted = if tag == MSG_SOURCE_TEXT { source } else { context };
                    if bytes != wanted.as_bytes() {
                        return None;
                    }
                    at = next;
                }
                MSG_COMMENT => {
                    let (bytes, next) = text(at)?;
                    if !bytes.is_empty() && bytes != comment.as_bytes() {
                        return None;
                    }
                    at = next;
                }
                _ => return None,
            }
        }
        let units: Vec<u16> = found?.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect();
        Some(String::from_utf16_lossy(&units))
    }

    /// `QTranslator::translate(context, sourceText, disambiguation)`.
    pub fn translate(&self, context: &str, source: &str, disambiguation: &str) -> Option<String> {
        self.lookup(context, source, disambiguation, None)
    }

    /// The plural form for `n` (`QTranslator::translate(..., n)`).
    pub fn ntranslate(&self, context: &str, source: &str, disambiguation: &str, n: i32) -> Option<String> {
        self.lookup(context, source, disambiguation, Some(n))
    }

    /// `QTranslatorPrivate::do_translate`.
    fn lookup(&self, context: &str, source: &str, comment: &str, n: Option<i32>) -> Option<String> {
        if !self.has_context(context) {
            return None;
        }
        let form = match n {
            Some(n) if n >= 0 => numerus(n, self.block(self.numerus_rules)),
            _ => 0,
        };
        let hashes = self.block(self.hashes);
        let count = hashes.len() / 8;
        let hash_at = |i: usize| read32(hashes, i * 8).unwrap_or(0);
        let mut comment = comment;
        loop {
            let h = elf_hash(&[source.as_bytes(), comment.as_bytes()]);
            // The first entry with this hash (they are sorted).
            let (mut i, mut hi) = (0, count);
            while i < hi {
                let mid = i + (hi - i) / 2;
                if hash_at(mid) < h {
                    i = mid + 1;
                } else {
                    hi = mid;
                }
            }
            while i < count && hash_at(i) == h {
                let offset = read32(hashes, i * 8 + 4)? as usize;
                if let Some(text) = self.message(offset, context, source, comment, form) {
                    return Some(text);
                }
                i += 1;
            }
            if comment.is_empty() {
                return None;
            }
            comment = "";
        }
    }
}

/// One message for [`write`].
#[derive(Debug, Clone)]
pub struct Message<'a> {
    pub context: &'a str,
    pub source: &'a str,
    pub comment: &'a str,
    /// One per plural form; empty = not translated.
    pub translations: Vec<&'a str>,
}

/// A `.qm` file as `lrelease` writes it when nothing is stripped
/// (`Releaser::squeeze` with `SaveEverything`, no context table): used to
/// make test catalogs. `numerus_rules` are `QTranslator`'s byte code.
pub fn write(messages: &[Message<'_>], numerus_rules: &[u8], language: &str) -> Vec<u8> {
    let mut entries: Vec<(u32, Vec<u8>)> = messages
        .iter()
        .map(|m| {
            let mut out = Vec::new();
            if m.translations.is_empty() {
                out.push(MSG_TRANSLATION);
                out.extend(u32::MAX.to_be_bytes());
            }
            for t in &m.translations {
                let units: Vec<u8> = t.encode_utf16().flat_map(u16::to_be_bytes).collect();
                out.push(MSG_TRANSLATION);
                out.extend((units.len() as u32).to_be_bytes());
                out.extend(units);
            }
            for (tag, text) in [(MSG_CONTEXT, m.context), (MSG_SOURCE_TEXT, m.source), (MSG_COMMENT, m.comment)] {
                out.push(tag);
                out.extend((text.len() as u32).to_be_bytes());
                out.extend(text.as_bytes());
            }
            out.push(MSG_END);
            (elf_hash(&[m.source.as_bytes(), m.comment.as_bytes()]), out)
        })
        .collect();
    entries.sort_by_key(|e| e.0);
    let (mut hashes, mut body) = (Vec::new(), Vec::new());
    for (hash, message) in entries {
        hashes.extend(hash.to_be_bytes());
        hashes.extend((body.len() as u32).to_be_bytes());
        body.extend(message);
    }
    let mut file = MAGIC.to_vec();
    let mut block = |tag: u8, data: &[u8]| {
        if !data.is_empty() {
            file.push(tag);
            file.extend((data.len() as u32).to_be_bytes());
            file.extend(data);
        }
    };
    block(TAG_LANGUAGE, language.as_bytes());
    block(TAG_HASHES, &hashes);
    block(TAG_MESSAGES, &body);
    block(TAG_NUMERUS_RULES, numerus_rules);
    file
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg<'a>(context: &'a str, source: &'a str, comment: &'a str, translations: &[&'a str]) -> Message<'a> {
        Message { context, source, comment, translations: translations.to_vec() }
    }

    #[test]
    fn elf_hash_matches_qt() {
        // elfHash("") is 1 (never 0); "a" = 0x61; four bytes fit without folding.
        assert_eq!(elf_hash(&[b""]), 1);
        assert_eq!(elf_hash(&[b"a"]), 0x61);
        assert_eq!(elf_hash(&[b"ab"]), (0x61 << 4) + 0x62);
        // Parts hash as one string (sourceText then comment).
        assert_eq!(elf_hash(&[b"Launch", b"verb"]), elf_hash(&[b"Launchverb"]));
        // Long strings fold the top nibble back in and stay under 2^28.
        assert!(elf_hash(&[b"Change the instance settings, mods and versions."]) < 0x1000_0000);
    }

    #[test]
    fn looks_up_by_context_source_and_comment() {
        let file = write(
            &[
                msg("MainWindow", "&Launch", "", &["&Starten"]),
                msg("MainWindow", "&Kill", "", &["&Beenden"]),
                msg("InstanceView", "&Launch", "", &["Spiel starten"]),
                msg("MainWindow", "Open", "verb", &["Öffnen"]),
                msg("MainWindow", "Untranslated", "", &[]),
            ],
            &[],
            "de",
        );
        let qm = QmFile::parse(file).unwrap();
        assert_eq!(qm.language(), "de");
        assert_eq!(qm.translate("MainWindow", "&Launch", "").as_deref(), Some("&Starten"));
        assert_eq!(qm.translate("InstanceView", "&Launch", "").as_deref(), Some("Spiel starten"));
        assert_eq!(qm.translate("MainWindow", "&Kill", "").as_deref(), Some("&Beenden"));
        assert_eq!(qm.translate("Other", "&Kill", ""), None);
        assert_eq!(qm.translate("MainWindow", "Launch", ""), None);
        // Disambiguation: exact, and a lookup without it falls back to no comment (and fails here).
        assert_eq!(qm.translate("MainWindow", "Open", "verb").as_deref(), Some("Öffnen"));
        assert_eq!(qm.translate("MainWindow", "Open", ""), None);
        // A message stored with no translation is not translated.
        assert_eq!(qm.translate("MainWindow", "Untranslated", ""), None);
    }

    #[test]
    fn a_disambiguation_falls_back_to_the_plain_message() {
        let qm = QmFile::parse(write(&[msg("C", "Save", "", &["Speichern"])], &[], "")).unwrap();
        assert_eq!(qm.translate("C", "Save", "toolbar").as_deref(), Some("Speichern"));
    }

    #[test]
    fn stripped_messages_match_by_hash() {
        // lrelease's SaveStripped: only the translation is kept.
        let source = "Settings";
        let hash = elf_hash(&[source.as_bytes()]);
        let mut message = vec![MSG_TRANSLATION];
        let units: Vec<u8> = "Einstellungen".encode_utf16().flat_map(u16::to_be_bytes).collect();
        message.extend((units.len() as u32).to_be_bytes());
        message.extend(units);
        message.push(MSG_END);
        let mut file = MAGIC.to_vec();
        file.push(TAG_HASHES);
        file.extend(8u32.to_be_bytes());
        file.extend(hash.to_be_bytes());
        file.extend(0u32.to_be_bytes());
        file.push(TAG_MESSAGES);
        file.extend((message.len() as u32).to_be_bytes());
        file.extend(message);
        let qm = QmFile::parse(file).unwrap();
        assert_eq!(qm.translate("AnyContext", "Settings", "").as_deref(), Some("Einstellungen"));
    }

    #[test]
    fn plural_forms_follow_the_numerus_rules() {
        // English-like "n == 1" (Q_EQ 1), and Polish-like three forms:
        // n == 1 | n % 10 in 2..=4 and n % 100 not in 10..=19 (Q_MOD_10|Q_BETWEEN, Q_AND, Q_MOD_100|Q_NOT|Q_BETWEEN).
        let polish = [0x01, 1, 0xff, 0x14, 2, 4, 0xfd, 0x2c, 10, 19];
        assert_eq!([0, 1, 2, 5].map(|n| numerus(n, &[0x01, 1])), [1, 0, 1, 1]);
        assert_eq!([1, 2, 4, 5, 12, 22, 25].map(|n| numerus(n, &polish)), [0, 1, 1, 2, 2, 1, 2]);
        let qm = QmFile::parse(write(&[msg("C", "%n mod(s)", "", &["%n Mod", "%n Mods"])], &[0x01, 1], "de")).unwrap();
        assert_eq!(qm.ntranslate("C", "%n mod(s)", "", 1).as_deref(), Some("%n Mod"));
        assert_eq!(qm.ntranslate("C", "%n mod(s)", "", 3).as_deref(), Some("%n Mods"));
    }

    #[test]
    fn bad_files_are_refused() {
        assert_eq!(QmFile::parse(b"not a qm file at all".to_vec()).unwrap_err(), Error::BadMagic);
        let mut cut = write(&[msg("C", "a", "", &["b"])], &[], "");
        cut.truncate(cut.len() - 3);
        assert_eq!(QmFile::parse(cut).unwrap_err(), Error::Truncated);
        assert_eq!(QmFile::parse(MAGIC.to_vec()).unwrap_err(), Error::Empty);
    }

    /// A `.qm` that Qt's own `lrelease` wrote (with its `Contexts` table):
    /// `BORA_QT_QM=/path/to/qtbase_de.qm cargo test -p bora-qm -- --ignored`.
    /// The expected strings are Qt's German translations of the standard buttons.
    #[test]
    #[ignore]
    fn reads_a_file_written_by_lrelease() {
        let path = std::env::var("BORA_QT_QM").expect("BORA_QT_QM");
        let qm = QmFile::parse(std::fs::read(path).unwrap()).unwrap();
        assert_eq!(qm.translate("QPlatformTheme", "Cancel", "").as_deref(), Some("Abbrechen"));
        assert_eq!(qm.translate("QPlatformTheme", "&Yes", "").as_deref(), Some("&Ja"));
        assert_eq!(qm.translate("QPlatformTheme", "&No", "").as_deref(), Some("&Nein"));
        assert_eq!(qm.translate("QPlatformTheme", "No such message", ""), None);
    }
}
