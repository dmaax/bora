//! Port of Prism 12.0.0's `DataPackUtils::processComponent`
//! (`minecraft/mod/tasks/LocalDataPackParseTask.cpp`): renders Minecraft's
//! JSON text-component descriptions into the HTML-ish string Prism shows.
//!
//! Semantics that matter for parity (all mirrored from the C++):
//! * `underline`/`strikethrough` are inherited by `extra` children *and*
//!   override-able (toBool with the parent's value as the default);
//! * the wrap order is `<u>` inner, `<s>` outer, then the `<span style>`;
//! * `bold: false` / `italic: false` still *emit* `font-weight: normal` /
//!   `font-style: normal` styles (explicit reset, not omission);
//! * `extra` must be an array; other shapes are ignored (`toArray()` on a
//!   non-array yields empty);
//! * strings/bools/numbers render as their text;
//! * only `clickEvent.action == "open_url"` with a non-empty value wraps in
//!   `<a href="…">`.
//!
//! `pack.mcmeta` handling lives in [`pack_mcmeta`] (`processMCMeta`).

pub mod licenses;
pub mod modfolder;
pub mod modmeta;
pub mod resourcepack;
pub mod servers;

use serde_json::Value;

/// `DataPackUtils::processComponent(QJsonValue)` — the top-level dispatch.
pub fn process_component(value: &Value) -> String {
    process(value, false, false)
}

fn process(value: &Value, strikethrough: bool, underline: bool) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Bool(b) => if *b { "true".into() } else { "false".into() },
        Value::Number(n) => number_like_json(n),
        Value::Array(items) => items.iter().map(|v| process(v, strikethrough, underline)).collect(),
        Value::Object(obj) => object(obj, strikethrough, underline),
        Value::Null => String::new(),
    }
}

/// `QString::number(value.toDouble())` — double formatting, not the JSON
/// serialization: `1.0` renders `1`, `1.50` renders `1.5`.
fn number_like_json(n: &serde_json::Number) -> String {
    if let Some(i) = n.as_i64() {
        return format_f64(i as f64);
    }
    n.as_f64().map(format_f64).unwrap_or_default()
}

/// Shortest round-trip representation, like `QString::number`.
fn format_f64(v: f64) -> String {
    format!("{v}")
}

fn object(obj: &serde_json::Map<String, Value>, mut strikethrough: bool, mut underline: bool) -> String {
    // toBool(default): missing/invalid keeps the inherited value.
    underline = to_bool(obj.get("underlined"), underline);
    strikethrough = to_bool(obj.get("strikethrough"), strikethrough);

    let mut result = obj.get("text").and_then(Value::as_str).unwrap_or_default().to_owned();
    if underline {
        result = format!("<u>{result}</u>");
    }
    if strikethrough {
        result = format!("<s>{result}</s>");
    }
    // the extra needs to be an array
    if let Some(Value::Array(extra)) = obj.get("extra") {
        result.push_str(&extra.iter().map(|v| process(v, strikethrough, underline)).collect::<String>());
    }
    if let Some(style) = build_style(obj) {
        result = format!("<span {style}>{result}</span>");
    }
    if let Some(Value::Object(click)) = obj.get("clickEvent") {
        let action = click.get("action").and_then(Value::as_str).unwrap_or_default();
        let value = click.get("value").and_then(Value::as_str).unwrap_or_default();
        if action == "open_url" && !value.is_empty() {
            result = format!("<a href=\"{value}\">{result}</a>");
        }
    }
    result
}

/// `QJsonValue::toBool(default)`: only a JSON bool maps; anything else
/// (missing, string, number) keeps the default.
fn to_bool(v: Option<&Value>, default: bool) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        _ => default,
    }
}

/// `buildStyle` — the style attribute in Prism's fixed order
/// (color, font-weight, font-style).
fn build_style(obj: &serde_json::Map<String, Value>) -> Option<String> {
    let mut styles: Vec<String> = Vec::new();
    if let Some(color) = obj.get("color").and_then(Value::as_str).filter(|c| !c.is_empty()) {
        styles.push(format!("color: {color};"));
    }
    if let Some(bold) = obj.get("bold") {
        // contains("bold") + toBool(false): present-but-not-bool → "normal"
        let weight = if to_bool(Some(bold), false) { "bold" } else { "normal" };
        styles.push(format!("font-weight: {weight};"));
    }
    if let Some(italic) = obj.get("italic") {
        let style = if to_bool(Some(italic), false) { "italic" } else { "normal" };
        styles.push(format!("font-style: {style};"));
    }
    if styles.is_empty() { None } else { Some(format!("style=\"{}\"", styles.join(" "))) }
}

// ---------------------------------------------------------------------------
// pack.mcmeta (`processMCMeta`)
// ---------------------------------------------------------------------------

/// A parsed `pack.mcmeta` `pack` object.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PackMcmeta {
    /// `pack_format` (`packFormat()`).
    pub pack_format: i64,
    /// `min_format` as `[major, minor]` (default `[0, 0]`).
    pub min_format: (i64, i64),
    /// `max_format` as `[major, minor]`.
    pub max_format: (i64, i64),
    /// The rendered description (`processComponent(description)`).
    pub description: String,
}

/// `DataPackUtils::processMCMeta`: parse the `pack` object of a
/// `pack.mcmeta`. Returns `None` when the JSON or the `pack` object is
/// invalid (Prism logs a warning and reports the pack invalid).
pub fn process_mcmeta(raw: &[u8]) -> Option<PackMcmeta> {
    // QJsonDocument::fromJson skips a UTF-8 BOM; serde does not.
    let raw = raw.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(raw);
    let doc: Value = serde_json::from_slice(raw).ok()?;
    let pack_obj = doc.get("pack")?.as_object()?;
    let mut out = PackMcmeta::default();
    if let Some(f) = pack_obj.get("pack_format") {
        out.pack_format = f.as_i64().unwrap_or(0);
    }
    if let Some(v) = pack_obj.get("min_format") {
        out.min_format = parse_version(v);
    }
    if let Some(v) = pack_obj.get("max_format") {
        out.max_format = parse_version(v);
    }
    out.description = process_component(pack_obj.get("description").unwrap_or(&Value::Null));
    Some(out)
}

/// `parseVersion`: a single number → `(n, 0)`; an array → first two entries.
fn parse_version(value: &Value) -> (i64, i64) {
    if let Some(n) = value.as_i64() {
        return (n, 0);
    }
    let mut version = (0, 0);
    if let Value::Array(arr) = value {
        if let Some(v) = arr.first() {
            version.0 = v.as_i64().unwrap_or(0);
        }
        if let Some(v) = arr.get(1) {
            version.1 = v.as_i64().unwrap_or(0);
        }
    }
    version
}