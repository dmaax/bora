//! Port of Prism 12.0.0's `tests/MetaComponentParse_test.cpp` against its
//! `tests/testdata/MetaComponentParse` fixtures (vendored under
//! `tests/fixtures/prism-src/MetaComponentParse`): every case's
//! `expected_output` comes from Prism, never from our own output.

use std::path::PathBuf;

use bora_resources::process_component;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/prism-src/MetaComponentParse")
}

fn do_test(name: &str) {
    let path = fixtures().join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let doc: serde_json::Value = serde_json::from_str(&text).unwrap();
    let description = doc.get("description").expect("description");
    let expected = doc.get("expected_output").and_then(|v| v.as_str()).expect("expected_output").to_owned();
    let processed = process_component(description);
    assert_eq!(processed, expected, "case {name}");
}

#[test]
fn parse_component_basic() {
    do_test("component_basic.json");
}

#[test]
fn parse_component_with_format() {
    do_test("component_with_format.json");
}

#[test]
fn parse_component_with_extra() {
    do_test("component_with_extra.json");
}

#[test]
fn parse_component_with_link() {
    do_test("component_with_link.json");
}

#[test]
fn parse_component_with_mixed() {
    do_test("component_with_mixed.json");
}
#[test]
fn mcmeta_pack_formats() {
    // processMCMeta: pack_format int, min/max as [major, minor] or scalar,
    // description rendered through processComponent.
    let raw = br#"{"pack": {"pack_format": 48, "min_format": 45, "max_format": [48, 1],
        "description": [{"text": "My ", "bold": true}, {"text": "Pack", "color": "gold"}]}}"#;
    let p = bora_resources::process_mcmeta(raw).unwrap();
    assert_eq!(p.pack_format, 48);
    assert_eq!(p.min_format, (45, 0));
    assert_eq!(p.max_format, (48, 1));
    assert_eq!(
        p.description,
        "<span style=\"font-weight: bold;\">My </span><span style=\"color: gold;\">Pack</span>"
    );

    // defaults when min/max are absent
    let raw = br#"{"pack": {"pack_format": 15, "description": "plain"}}"#;
    let p = bora_resources::process_mcmeta(raw).unwrap();
    assert_eq!(p.min_format, (0, 0));
    assert_eq!(p.max_format, (0, 0));
    assert_eq!(p.description, "plain");

    // invalid JSON / missing pack object -> None (Prism marks the pack invalid)
    assert!(bora_resources::process_mcmeta(b"not json").is_none());
    assert!(bora_resources::process_mcmeta(br#"{"nope": {}}"#).is_none());
}
