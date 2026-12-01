//! Byte-compatible port of Qt 6 `qjsonwriter.cpp`: object keys sorted by UTF-16
//! code units (QJsonObject keeps keys sorted), 4-space indentation, `": "` in
//! indented mode, Qt's string escaping. Prism writes `mmc-pack.json`,
//! `instgroups.json`, `accounts.json`, … this way, so matching it keeps our files
//! diff-identical to Prism's.

use serde_json::Value;

fn escape(s: &str, out: &mut String) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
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
                out.push_str("\\u00");
                out.push(HEX[(c as usize) >> 4] as char);
                out.push(HEX[(c as usize) & 0xF] as char);
            }
            c => out.push(c),
        }
    }
}

fn number(n: &serde_json::Number, out: &mut String) {
    if let Some(i) = n.as_i64() {
        out.push_str(&i.to_string());
    } else if let Some(u) = n.as_u64() {
        out.push_str(&u.to_string());
    } else if let Some(f) = n.as_f64() {
        // QByteArray::number(d, 'g', QLocale::FloatingPointShortest)
        if f.fract() == 0.0 && f.abs() < 1e17 {
            out.push_str(&format!("{}", f as i64));
        } else {
            out.push_str(&format!("{f}"));
        }
    }
}

fn sorted_keys(m: &serde_json::Map<String, Value>) -> Vec<&String> {
    let mut keys: Vec<&String> = m.keys().collect();
    keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    keys
}

fn value(v: &Value, out: &mut String, indent: usize, compact: bool) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => number(n, out),
        Value::String(s) => {
            out.push('"');
            escape(s, out);
            out.push('"');
        }
        Value::Array(a) => {
            out.push_str(if compact { "[" } else { "[\n" });
            array_content(a, out, indent + 1, compact);
            if !compact {
                out.push_str(&" ".repeat(4 * indent));
            }
            out.push(']');
        }
        Value::Object(m) => {
            out.push_str(if compact { "{" } else { "{\n" });
            object_content(m, out, indent + 1, compact);
            if !compact {
                out.push_str(&" ".repeat(4 * indent));
            }
            out.push('}');
        }
    }
}

fn array_content(a: &[Value], out: &mut String, indent: usize, compact: bool) {
    let pad = " ".repeat(4 * indent);
    for (i, v) in a.iter().enumerate() {
        if !compact {
            out.push_str(&pad);
        }
        value(v, out, indent, compact);
        if i + 1 == a.len() {
            if !compact {
                out.push('\n');
            }
        } else {
            out.push_str(if compact { "," } else { ",\n" });
        }
    }
}

fn object_content(m: &serde_json::Map<String, Value>, out: &mut String, indent: usize, compact: bool) {
    let pad = " ".repeat(4 * indent);
    let keys = sorted_keys(m);
    for (i, k) in keys.iter().enumerate() {
        if !compact {
            out.push_str(&pad);
        }
        out.push('"');
        escape(k, out);
        out.push_str(if compact { "\":" } else { "\": " });
        value(&m[*k], out, indent, compact);
        if i + 1 == keys.len() {
            if !compact {
                out.push('\n');
            }
        } else {
            out.push_str(if compact { "," } else { ",\n" });
        }
    }
}

/// `QJsonDocument(v).toJson(QJsonDocument::Indented)` (top level must be an object or array).
pub fn to_indented(v: &Value) -> String {
    let mut out = String::new();
    value(v, &mut out, 0, false);
    out.push('\n');
    out
}

/// `QJsonDocument(v).toJson(QJsonDocument::Compact)`.
pub fn to_compact(v: &Value) -> String {
    let mut out = String::new();
    value(v, &mut out, 0, true);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn indented_layout() {
        let v = json!({"b": [1, {"x": "y"}], "a": {}, "c": [], "d": "q\"\u{1}ç"});
        assert_eq!(
            to_indented(&v),
            "{\n    \"a\": {\n    },\n    \"b\": [\n        1,\n        {\n            \"x\": \"y\"\n        }\n    ],\n    \"c\": [\n    ],\n    \"d\": \"q\\\"\\u0001ç\"\n}\n"
        );
        assert_eq!(to_compact(&v), r#"{"a":{},"b":[1,{"x":"y"}],"c":[],"d":"q\"\u0001ç"}"#);
    }
}
