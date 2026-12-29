//! Compact JSON output matching `QJsonDocument::toJson(QJsonDocument::Compact)`:
//! object keys sorted by UTF-16 code units, no whitespace, Qt's string escaping.

use bora_qsettings::datastream::QVariant;

fn escape_into(s: &str, out: &mut String) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let u = c as u32;
                out.push_str("\\u00");
                out.push(HEX[(u >> 4) as usize] as char);
                out.push(HEX[(u & 0xF) as usize] as char);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// `Json::fromStringList`
pub fn string_list(items: &[String]) -> String {
    let mut out = String::from("[");
    for (i, s) in items.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        escape_into(s, &mut out);
    }
    out.push(']');
    out
}

fn double(d: f64) -> String {
    if !d.is_finite() {
        // QJsonValue cannot hold NaN/inf; Qt writes null.
        return "null".into();
    }
    if d.fract() == 0.0 && d.abs() < 1e16 {
        return format!("{}", d as i64);
    }
    format!("{d}")
}

fn write_variant(v: &QVariant, out: &mut String) {
    match v {
        QVariant::Null => out.push_str("null"),
        QVariant::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        QVariant::Int(i) => out.push_str(&i.to_string()),
        QVariant::UInt(u) => out.push_str(&u.to_string()),
        QVariant::Double(d) => out.push_str(&double(*d)),
        QVariant::String(s) => escape_into(s.as_deref().unwrap_or(""), out),
        QVariant::ByteArray(b) => escape_into(&String::from_utf8_lossy(b.as_deref().unwrap_or(&[])), out),
        QVariant::StringList(l) => {
            out.push('[');
            for (i, s) in l.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                escape_into(s.as_deref().unwrap_or(""), out);
            }
            out.push(']');
        }
        QVariant::List(l) => {
            out.push('[');
            for (i, it) in l.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_variant(it, out);
            }
            out.push(']');
        }
        QVariant::Map(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            out.push('{');
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                escape_into(k, out);
                out.push(':');
                write_variant(&m[k], out);
            }
            out.push('}');
        }
    }
}

/// `Json::fromMap(QVariantMap)`; `None` is an empty map.
pub fn variant_map(map: Option<&QVariant>) -> String {
    match map {
        Some(m @ QVariant::Map(_)) => {
            let mut out = String::new();
            write_variant(m, &mut out);
            out
        }
        _ => "{}".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn compact_like_qt() {
        assert_eq!(string_list(&["a\"b".into(), "\u{1}".into(), "ç".into()]), r#"["a\"b","\u0001","ç"]"#);
        let mut m = BTreeMap::new();
        m.insert("b".to_string(), QVariant::String(Some("1".into())));
        m.insert("A".to_string(), QVariant::Int(2));
        m.insert("c".to_string(), QVariant::Double(1.5));
        assert_eq!(variant_map(Some(&QVariant::Map(m))), r#"{"A":2,"b":"1","c":1.5}"#);
        assert_eq!(variant_map(None), "{}");
    }
}
