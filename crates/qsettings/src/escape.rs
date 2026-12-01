//! Ports of the escaping primitives in Qt 6.8 `qsettings.cpp`.
//!
//! Strings are handled as UTF-16 code units (`Vec<u16>`) wherever Qt operates on
//! `QString`, so that behaviour on escapes like `\xNNNN`, surrogates and the
//! "chop trailing spaces" limit is identical.

use crate::Value;

const HEX_UPPER: &[u8; 16] = b"0123456789ABCDEF";

fn is_ascii_letter_or_number(ch: u32) -> bool {
    (b'a' as u32..=b'z' as u32).contains(&ch)
        || (b'A' as u32..=b'Z' as u32).contains(&ch)
        || (b'0' as u32..=b'9' as u32).contains(&ch)
}

fn is_hex_digit(ch: u32) -> bool {
    (b'0' as u32..=b'9' as u32).contains(&ch)
        || (b'a' as u32..=b'f' as u32).contains(&ch)
        || (b'A' as u32..=b'F' as u32).contains(&ch)
}

fn from_hex(ch: u8) -> Option<u16> {
    (ch as char).to_digit(16).map(|d| d as u16)
}

fn from_oct(ch: u8) -> Option<u16> {
    (b'0'..=b'7').contains(&ch).then(|| (ch - b'0') as u16)
}

/// `QSettingsPrivate::iniEscapedKey`
pub(crate) fn escape_key(key: &str, out: &mut Vec<u8>) {
    for unit in key.encode_utf16() {
        let ch = unit as u32;
        if ch == '/' as u32 {
            out.push(b'\\');
        } else if is_ascii_letter_or_number(ch) || ch == '_' as u32 || ch == '-' as u32 || ch == '.' as u32 {
            out.push(ch as u8);
        } else if ch <= 0xFF {
            out.push(b'%');
            out.push(HEX_UPPER[(ch / 16) as usize]);
            out.push(HEX_UPPER[(ch % 16) as usize]);
        } else {
            out.extend_from_slice(b"%U");
            for shift in [12, 8, 4, 0] {
                out.push(HEX_UPPER[((ch >> shift) & 0xF) as usize]);
            }
        }
    }
}

/// `QSettingsPrivate::iniUnescapedKey`. Returns the decoded key as UTF-16 units.
pub(crate) fn unescape_key(key: &[u8], result: &mut Vec<u16>) {
    let decoded: Vec<u16> = String::from_utf8_lossy(key).encode_utf16().collect();
    let size = decoded.len();
    let mut i = 0;
    while i < size {
        let ch = decoded[i];
        if ch == '\\' as u16 {
            result.push('/' as u16);
            i += 1;
            continue;
        }
        if ch != '%' as u16 || i == size - 1 {
            result.push(ch);
            i += 1;
            continue;
        }
        let mut num_digits = 2;
        let mut first_digit_pos = i + 1;
        if decoded[i + 1] == 'U' as u16 {
            first_digit_pos += 1;
            num_digits = 4;
        }
        if first_digit_pos + num_digits > size {
            result.push('%' as u16);
            i += 1;
            continue;
        }
        // QStringView::toUShort(&ok, 16): accepts an optional sign/whitespace? No:
        // QString::toUShort trims nothing and rejects non-hex; it does accept a
        // leading '+'. We mirror the practical behaviour: all units must be hex.
        let digits = &decoded[first_digit_pos..first_digit_pos + num_digits];
        let parsed = parse_ushort_hex(digits);
        match parsed {
            Some(v) => {
                result.push(v);
                i = first_digit_pos + num_digits;
            }
            None => {
                result.push('%' as u16);
                i += 1;
            }
        }
    }
}

fn parse_ushort_hex(units: &[u16]) -> Option<u16> {
    // QString::toUShort(base 16) accepts surrounding whitespace and a leading '+',
    // and an optional "0x" prefix. Reproduce that.
    let s = String::from_utf16(units).ok()?;
    let t = s.trim_matches(|c: char| c.is_whitespace());
    let t = t.strip_prefix('+').unwrap_or(t);
    let t = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t);
    if t.is_empty() {
        return None;
    }
    u16::from_str_radix(t, 16).ok()
}

/// `QSettingsPrivate::iniEscapedString` operating on a UTF-16 string.
pub(crate) fn escape_string(units: &[u16], out: &mut Vec<u8>) {
    let starts_with = |p: &str| {
        let p: Vec<u16> = p.encode_utf16().collect();
        units.starts_with(&p)
    };
    let use_codec = !(starts_with("@ByteArray(") || starts_with("@Variant(") || starts_with("@DateTime("));
    let start_pos = out.len();
    let mut needs_quotes = false;
    let mut escape_next_if_digit = false;
    let mut pending_high: Option<u16> = None;

    for &unit in units {
        let ch = unit as u32;
        if ch == ';' as u32 || ch == ',' as u32 || ch == '=' as u32 {
            needs_quotes = true;
        }
        if escape_next_if_digit && is_hex_digit(ch) {
            out.extend_from_slice(b"\\x");
            out.extend_from_slice(format!("{ch:x}").as_bytes());
            continue;
        }
        escape_next_if_digit = false;
        match ch {
            0 => {
                out.extend_from_slice(b"\\0");
                escape_next_if_digit = true;
            }
            0x07 => out.extend_from_slice(b"\\a"),
            0x08 => out.extend_from_slice(b"\\b"),
            0x0C => out.extend_from_slice(b"\\f"),
            0x0A => out.extend_from_slice(b"\\n"),
            0x0D => out.extend_from_slice(b"\\r"),
            0x09 => out.extend_from_slice(b"\\t"),
            0x0B => out.extend_from_slice(b"\\v"),
            0x22 | 0x5C => {
                out.push(b'\\');
                out.push(ch as u8);
            }
            _ => {
                if ch <= 0x1F || (ch >= 0x7F && !use_codec) {
                    out.extend_from_slice(b"\\x");
                    out.extend_from_slice(format!("{ch:x}").as_bytes());
                    escape_next_if_digit = true;
                } else if use_codec {
                    // Stateful UTF-8 encoder: a high surrogate waits for its pair.
                    encode_utf16_unit_as_utf8(unit, &mut pending_high, out);
                } else {
                    out.push(ch as u8);
                }
            }
        }
    }
    if let Some(_high) = pending_high.take() {
        // QStringEncoder emits a replacement character for a dangling surrogate
        // when it is flushed at destruction; the bytes are not appended to the
        // result in Qt (encoder output is only appended per call). Nothing to do.
    }

    let quote = needs_quotes
        || (start_pos < out.len() && (out[start_pos] == b' ' || out[out.len() - 1] == b' '));
    if quote {
        out.insert(start_pos, b'"');
        out.push(b'"');
    }
}

fn encode_utf16_unit_as_utf8(unit: u16, pending_high: &mut Option<u16>, out: &mut Vec<u8>) {
    let mut buf = [0u8; 4];
    if (0xD800..0xDC00).contains(&unit) {
        if pending_high.replace(unit).is_some() {
            out.extend_from_slice("\u{FFFD}".as_bytes());
        }
        return;
    }
    if (0xDC00..0xE000).contains(&unit) {
        if let Some(high) = pending_high.take() {
            let c = 0x10000 + (((high as u32) - 0xD800) << 10) + ((unit as u32) - 0xDC00);
            let c = char::from_u32(c).unwrap_or('\u{FFFD}');
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
        } else {
            out.extend_from_slice("\u{FFFD}".as_bytes());
        }
        return;
    }
    if pending_high.take().is_some() {
        out.extend_from_slice("\u{FFFD}".as_bytes());
    }
    let c = char::from_u32(unit as u32).unwrap_or('\u{FFFD}');
    out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
}

/// `QSettingsPrivate::iniEscapedStringList`
pub(crate) fn escape_string_list(items: &[Vec<u16>], out: &mut Vec<u8>) {
    if items.is_empty() {
        out.extend_from_slice(b"@Invalid()");
        return;
    }
    for (i, item) in items.iter().enumerate() {
        if i != 0 {
            out.extend_from_slice(b", ");
        }
        escape_string(item, out);
    }
}

fn chop_trailing_spaces(s: &mut Vec<u16>, limit: usize) {
    while s.len() > limit {
        let last = *s.last().unwrap_or(&0);
        if last == ' ' as u16 || last == '\t' as u16 {
            s.pop();
        } else {
            break;
        }
    }
}

/// Result of `iniUnescapedStringList`.
pub(crate) enum Unescaped {
    String(Vec<u16>),
    List(Vec<Vec<u16>>),
}

/// `QSettingsPrivate::iniUnescapedStringList` — a direct port of Qt's goto-based
/// state machine.
pub(crate) fn unescape_string_list(s: &[u8]) -> Unescaped {
    const ESCAPE_CODES: [(u8, u16); 11] = [
        (b'a', 0x07),
        (b'b', 0x08),
        (b'f', 0x0C),
        (b'n', 0x0A),
        (b'r', 0x0D),
        (b't', 0x09),
        (b'v', 0x0B),
        (b'"', b'"' as u16),
        (b'?', b'?' as u16),
        (b'\'', b'\'' as u16),
        (b'\\', b'\\' as u16),
    ];

    enum State {
        SkipSpaces,
        Normal,
        HexEscape,
        OctEscape,
        End,
    }

    let mut result: Vec<u16> = Vec::with_capacity(s.len());
    let mut list: Vec<Vec<u16>> = Vec::new();
    let mut is_string_list = false;
    let mut in_quoted = false;
    let mut current_quoted = false;
    let mut escape_val: u16 = 0;
    let mut i = 0usize;
    let mut state = State::SkipSpaces;

    loop {
        match state {
            State::SkipSpaces => {
                while i < s.len() && (s[i] == b' ' || s[i] == b'\t') {
                    i += 1;
                }
                state = State::Normal;
            }
            State::Normal => {
                let mut chop_limit = result.len();
                let mut next: Option<State> = None;
                while i < s.len() {
                    match s[i] {
                        b'\\' => {
                            i += 1;
                            if i >= s.len() {
                                next = Some(State::End);
                                break;
                            }
                            let ch = s[i];
                            i += 1;
                            if let Some(&(_, v)) = ESCAPE_CODES.iter().find(|(c, _)| *c == ch) {
                                result.push(v);
                                // `goto StNormal` resets chopLimit.
                                next = Some(State::Normal);
                                break;
                            }
                            if ch == b'x' {
                                escape_val = 0;
                                if i >= s.len() {
                                    next = Some(State::End);
                                    break;
                                }
                                if is_hex_digit(s[i] as u32) {
                                    next = Some(State::HexEscape);
                                    break;
                                }
                            } else if let Some(o) = from_oct(ch) {
                                escape_val = o;
                                next = Some(State::OctEscape);
                                break;
                            } else if ch == b'\n' || ch == b'\r' {
                                if i < s.len() {
                                    let ch2 = s[i];
                                    if (ch2 == b'\n' || ch2 == b'\r') && ch2 != ch {
                                        i += 1;
                                    }
                                }
                            } else {
                                // the character is skipped
                            }
                            chop_limit = result.len();
                        }
                        b'"' => {
                            i += 1;
                            current_quoted = true;
                            in_quoted = !in_quoted;
                            if !in_quoted {
                                next = Some(State::SkipSpaces);
                                break;
                            }
                        }
                        b',' if !in_quoted => {
                            if !current_quoted {
                                chop_trailing_spaces(&mut result, chop_limit);
                            }
                            if !is_string_list {
                                is_string_list = true;
                                list.clear();
                            }
                            list.push(std::mem::take(&mut result));
                            current_quoted = false;
                            i += 1;
                            next = Some(State::SkipSpaces);
                            break;
                        }
                        _ => {
                            let mut j = i + 1;
                            while j < s.len() {
                                let ch = s[j];
                                if ch == b'\\' || ch == b'"' || ch == b',' {
                                    break;
                                }
                                j += 1;
                            }
                            result.extend(String::from_utf8_lossy(&s[i..j]).encode_utf16());
                            i = j;
                        }
                    }
                }
                match next {
                    Some(n) => state = n,
                    None => {
                        if !current_quoted {
                            chop_trailing_spaces(&mut result, chop_limit);
                        }
                        state = State::End;
                    }
                }
            }
            State::HexEscape => {
                if i >= s.len() {
                    result.push(escape_val);
                    state = State::End;
                    continue;
                }
                if let Some(h) = from_hex(s[i]) {
                    escape_val = escape_val.wrapping_shl(4).wrapping_add(h);
                    i += 1;
                } else {
                    result.push(escape_val);
                    state = State::Normal;
                }
            }
            State::OctEscape => {
                if i >= s.len() {
                    result.push(escape_val);
                    state = State::End;
                    continue;
                }
                if let Some(o) = from_oct(s[i]) {
                    escape_val = escape_val.wrapping_shl(3).wrapping_add(o);
                    i += 1;
                } else {
                    result.push(escape_val);
                    state = State::Normal;
                }
            }
            State::End => break,
        }
    }

    if is_string_list {
        list.push(result);
        Unescaped::List(list)
    } else {
        Unescaped::String(result)
    }
}

fn utf16_starts_with(s: &[u16], p: &str) -> bool {
    let p: Vec<u16> = p.encode_utf16().collect();
    s.starts_with(&p)
}

/// `QSettingsPrivate::variantToString` for the value kinds we model.
pub(crate) fn variant_to_string(v: &Value) -> Vec<u16> {
    let utf16 = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
    match v {
        Value::Invalid => utf16("@Invalid()"),
        Value::ByteArray(bytes) => {
            let mut r = utf16("@ByteArray(");
            r.extend(bytes.iter().map(|&b| b as u16));
            r.push(')' as u16);
            r
        }
        Value::String(s) => {
            let mut r: Vec<u16> = s.encode_utf16().collect();
            if r.contains(&0) {
                let mut w = utf16("@String(");
                w.extend(r);
                w.push(')' as u16);
                w
            } else {
                if r.first() == Some(&('@' as u16)) {
                    r.insert(0, '@' as u16);
                }
                r
            }
        }
        Value::Rect(x, y, w, h) => utf16(&format!("@Rect({x} {y} {w} {h})")),
        Value::Size(w, h) => utf16(&format!("@Size({w} {h})")),
        Value::Point(x, y) => utf16(&format!("@Point({x} {y})")),
        Value::Variant(bytes) => {
            let mut r = utf16("@Variant(");
            r.extend(bytes.iter().map(|&b| b as u16));
            r.push(')' as u16);
            r
        }
        Value::DateTime(bytes) => {
            let mut r = utf16("@DateTime(");
            r.extend(bytes.iter().map(|&b| b as u16));
            r.push(')' as u16);
            r
        }
        // A single-element QVariantList would be serialised through QDataStream by
        // Qt. Lists are handled by the caller; reaching here means a list nested
        // inside a list, which Qt also streams. We never produce those.
        Value::List(items) => {
            let mut r = Vec::new();
            for (i, it) in items.iter().enumerate() {
                if i > 0 {
                    r.extend(utf16(", "));
                }
                r.extend(variant_to_string(it));
            }
            r
        }
    }
}

fn latin1(units: &[u16]) -> Vec<u8> {
    units.iter().map(|&u| u as u8).collect()
}

fn split_args(s: &[u16], idx: usize) -> Vec<String> {
    // `QSettingsPrivate::splitArgs`: s[idx] == '(' and s ends with ')'.
    let mut result = Vec::new();
    let mut item: Vec<u16> = Vec::new();
    for &c in &s[idx + 1..] {
        if c == ')' as u16 {
            result.push(String::from_utf16_lossy(&item));
        } else if c == ' ' as u16 {
            result.push(String::from_utf16_lossy(&item));
            item.clear();
        } else {
            item.push(c);
        }
    }
    result
}

/// `QString::toInt()` semantics (base 10, surrounding whitespace allowed, invalid -> 0).
pub fn qstring_to_int(s: &str) -> i32 {
    qstring_to_i64(s).and_then(|v| i32::try_from(v).ok()).unwrap_or(0)
}

pub(crate) fn qstring_to_i64(s: &str) -> Option<i64> {
    let t = s.trim_matches(|c: char| c.is_whitespace());
    if t.is_empty() {
        return None;
    }
    t.parse::<i64>().ok()
}

/// `QSettingsPrivate::stringToVariant`
pub(crate) fn string_to_value(s: &[u16]) -> Value {
    let at = '@' as u16;
    if s.first() == Some(&at) {
        if s.last() == Some(&(')' as u16)) {
            if utf16_starts_with(s, "@ByteArray(") {
                return Value::ByteArray(latin1(&s[11..s.len() - 1]));
            } else if utf16_starts_with(s, "@String(") {
                return Value::String(String::from_utf16_lossy(&s[8..s.len() - 1]));
            } else if utf16_starts_with(s, "@Variant(") {
                // Qt slices from offset 9 *without* chopping the ')' before handing
                // the bytes to QDataStream; the trailing ')' is ignored by the stream.
                return Value::Variant(latin1(&s[9..s.len() - 1]));
            } else if utf16_starts_with(s, "@DateTime(") {
                return Value::DateTime(latin1(&s[10..s.len() - 1]));
            } else if utf16_starts_with(s, "@Rect(") {
                let a = split_args(s, 5);
                if a.len() == 4 {
                    return Value::Rect(qstring_to_int(&a[0]), qstring_to_int(&a[1]), qstring_to_int(&a[2]), qstring_to_int(&a[3]));
                }
            } else if utf16_starts_with(s, "@Size(") {
                let a = split_args(s, 5);
                if a.len() == 2 {
                    return Value::Size(qstring_to_int(&a[0]), qstring_to_int(&a[1]));
                }
            } else if utf16_starts_with(s, "@Point(") {
                let a = split_args(s, 6);
                if a.len() == 2 {
                    return Value::Point(qstring_to_int(&a[0]), qstring_to_int(&a[1]));
                }
            } else if utf16_starts_with(s, "@Invalid()") && s.len() == 10 {
                return Value::Invalid;
            }
        }
        if s.len() >= 2 && s[1] == at {
            return Value::String(String::from_utf16_lossy(&s[1..]));
        }
    }
    Value::String(String::from_utf16_lossy(s))
}

/// `QSettingsPrivate::stringListToVariantList`
pub(crate) fn string_list_to_value(items: Vec<Vec<u16>>) -> Value {
    let at = '@' as u16;
    let needs_variants = items.iter().any(|s| s.first() == Some(&at) && (s.len() < 2 || s[1] != at));
    if needs_variants {
        return Value::List(items.iter().map(|s| string_to_value(s)).collect());
    }
    Value::List(
        items
            .into_iter()
            .map(|mut s| {
                if s.first() == Some(&at) {
                    s.remove(0);
                }
                Value::String(String::from_utf16_lossy(&s))
            })
            .collect(),
    )
}
