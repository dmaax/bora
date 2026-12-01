//! Expected outputs below are derived by hand from Qt 6.8 `qsettings.cpp`.
//! They are complemented by oracle tests against real Qt (see docs/TESTING.md).

use super::*;

fn unix(pairs: &[(&str, Value)]) -> String {
    let mut d = Document::new(Flavor::Unix);
    for (k, v) in pairs {
        d.set(k, v.clone());
    }
    String::from_utf8(d.to_bytes()).unwrap()
}

fn parse_unix(s: &str) -> Document {
    let p = Document::parse(s.as_bytes(), Flavor::Unix);
    assert!(p.format_ok && p.sections_ok, "format error parsing {s:?}");
    p.document
}

fn roundtrip(v: Value) {
    let text = unix(&[("k", v.clone())]);
    let back = parse_unix(&text);
    assert_eq!(back.get("k"), Some(&v), "round trip failed through {text:?}");
}

#[test]
fn general_section_and_sorting() {
    let out = unix(&[
        ("name", Value::string("A")),
        ("ConfigVersion", Value::string("1.3")),
        ("UI/Mods_Page/Columns", Value::string("x")),
        ("InstanceType", Value::string("OneSix")),
    ]);
    assert_eq!(out, "[General]\nConfigVersion=1.3\nInstanceType=OneSix\nname=A\n\n[UI]\nMods_Page\\Columns=x\n");
}

#[test]
fn quoting_rules() {
    assert_eq!(unix(&[("k", Value::string("a;b"))]), "[General]\nk=\"a;b\"\n");
    assert_eq!(unix(&[("k", Value::string("a=b"))]), "[General]\nk=\"a=b\"\n");
    assert_eq!(unix(&[("k", Value::string("a,b"))]), "[General]\nk=\"a,b\"\n");
    assert_eq!(unix(&[("k", Value::string(" lead"))]), "[General]\nk=\" lead\"\n");
    assert_eq!(unix(&[("k", Value::string("trail "))]), "[General]\nk=\"trail \"\n");
    assert_eq!(unix(&[("k", Value::string("in side"))]), "[General]\nk=in side\n");
}

#[test]
fn escapes() {
    assert_eq!(unix(&[("k", Value::string("a\nb\tc\\d\"e"))]), "[General]\nk=a\\nb\\tc\\\\d\\\"e\n");
    // control char followed by a hex digit: the digit is \x-escaped too.
    assert_eq!(unix(&[("k", Value::string("\u{1}1g"))]), "[General]\nk=\\x1\\x31g\n");
    assert_eq!(unix(&[("k", Value::string("\u{0}a"))]), "[General]\nk=@String(\\0\\x61)\n");
}

#[test]
fn at_prefix_is_doubled() {
    assert_eq!(unix(&[("k", Value::string("@foo"))]), "[General]\nk=@@foo\n");
    roundtrip(Value::string("@foo"));
    roundtrip(Value::string("@ByteArray(not really)"));
}

#[test]
fn lists() {
    let l = Value::List(vec![Value::string("a"), Value::string("b c"), Value::string("d,e")]);
    assert_eq!(unix(&[("k", l.clone())]), "[General]\nk=a, b c, \"d,e\"\n");
    roundtrip(l);
    assert_eq!(unix(&[("k", Value::List(vec![]))]), "[General]\nk=@Invalid()\n");
    assert_eq!(parse_unix("k=@Invalid()").get("k"), Some(&Value::Invalid));
    // Prism test_SaveLoadLists: "(1,2,3,10)" style lists come back as strings.
    let p = parse_unix("list_numbers=1, 2, 3, 10\n");
    assert_eq!(p.get("list_numbers").unwrap().to_string_list(), vec!["1", "2", "3", "10"]);
}

#[test]
fn unicode_keys_and_values() {
    assert_eq!(unix(&[("ção", Value::string("ção"))]), "[General]\n%E7%E3o=ção\n");
    assert_eq!(unix(&[("日本", Value::string("x"))]), "[General]\n%U65E5%U672C=x\n");
    assert_eq!(unix(&[("a b", Value::string("x"))]), "[General]\na%20b=x\n");
    let d = parse_unix("[General]\n%E7%E3o=ção\n%U65E5%U672C=x\n");
    assert_eq!(d.get("ção"), Some(&Value::string("ção")));
    assert_eq!(d.get("日本"), Some(&Value::string("x")));
    roundtrip(Value::string("emoji 😀 and 日本"));
}

#[test]
fn byte_arrays() {
    let v = Value::ByteArray(vec![0x41, 0xFF, 0x00, 0x31]);
    assert_eq!(unix(&[("k", v.clone())]), "[General]\nk=@ByteArray(A\\xff\\0\\x31)\n");
    roundtrip(v);
}

#[test]
fn geometry_values() {
    roundtrip(Value::Rect(1, -2, 3, 4));
    roundtrip(Value::Size(854, 480));
    roundtrip(Value::Point(-1, 0));
    assert_eq!(unix(&[("k", Value::Size(854, 480))]), "[General]\nk=@Size(854 480)\n");
}

#[test]
fn comments_and_quotes_when_reading() {
    let d = parse_unix("; comment\n[General]\na=1 ; trailing comment\nb=\"x;y\"\nc=  spaced   \nd=\"  keep  \"\n");
    assert_eq!(d.get("a"), Some(&Value::string("1")));
    assert_eq!(d.get("b"), Some(&Value::string("x;y")));
    assert_eq!(d.get("c"), Some(&Value::string("spaced")));
    assert_eq!(d.get("d"), Some(&Value::string("  keep  ")));
}

#[test]
fn line_continuation() {
    // Qt keeps whitespace on both sides of a continuation: chopLimit is reset after
    // the escape and no space skipping happens on the next line.
    let d = parse_unix("a=hello \\\n world\n");
    assert_eq!(d.get("a"), Some(&Value::string("hello  world")));
}

#[test]
fn octal_and_hex_escapes_read() {
    let d = parse_unix("a=\\101\\x42\\x263a\n");
    assert_eq!(d.get("a"), Some(&Value::string("AB☺")));
}

#[test]
fn unknown_escape_drops_char() {
    let d = parse_unix("a=x\\#y\n");
    assert_eq!(d.get("a"), Some(&Value::string("xy")));
}

#[test]
fn general_named_group() {
    let out = unix(&[("General/x", Value::string("1")), ("y", Value::string("2"))]);
    assert_eq!(out, "[General]\ny=2\n\n[%General]\nx=1\n");
    let d = parse_unix(&out);
    assert_eq!(d.get("General/x"), Some(&Value::string("1")));
    assert_eq!(d.get("y"), Some(&Value::string("2")));
}

#[test]
fn nested_groups() {
    let out = unix(&[("a/b/c", Value::string("1"))]);
    assert_eq!(out, "[a]\nb\\c=1\n");
    assert_eq!(parse_unix(&out).get("a/b/c"), Some(&Value::string("1")));
}

#[test]
fn bom_and_missing_bracket() {
    let p = Document::parse(b"\xef\xbb\xbfa=1\n", Flavor::Unix);
    assert!(p.format_ok);
    assert_eq!(p.document.get("a"), Some(&Value::string("1")));
    let p = Document::parse(b"[broken\na=1\n", Flavor::Unix);
    assert!(!p.format_ok);
    let p = Document::parse(b"garbage line\na=1\n", Flavor::Unix);
    assert!(p.format_ok && !p.sections_ok);
    assert_eq!(p.document.get("a"), Some(&Value::string("1")));
}

#[test]
fn prism_inifile_test_strings_roundtrip() {
    // tests/INIFile_test.cpp test_Escape_data + test_SaveLoad
    for s in [
        "/abc/def/ghi/jkl",
        "C:\\Program files\\terrible\\name\\of something\\",
        "Lorem ipsum dolor sit amet.",
        "Lorem\n\t\n\\n\\tAAZ\nipsum dolor\n\nsit amet.",
        "\"\n\n\"",
        "some data#something",
        "a\nb\t\n\\\\\\C:\\Program files\\terrible\\name\\of something\\#thisIsNotAComment",
        "\"$INST_JAVA\" -jar packwiz-installer-bootstrap.jar link =",
    ] {
        roundtrip(Value::string(s));
    }
}

#[test]
fn windows_flavor_keeps_order_and_case_insensitivity() {
    let src = b"[General]\r\nzeta=1\r\nAlpha=2\r\n\r\n[UI]\r\nb=3\r\n";
    let mut d = Document::parse(src, Flavor::Windows).document;
    assert_eq!(d.get("alpha"), Some(&Value::string("2")));
    // Prism save: clear + set all (new key 'new' gets position -1 -> written first)
    d.replace_all([
        ("zeta", Value::string("1")),
        ("ALPHA", Value::string("22")),
        ("new", Value::string("n")),
        ("UI/b", Value::string("3")),
    ]);
    let out = String::from_utf8(d.to_bytes()).unwrap();
    assert_eq!(out, "[General]\r\nnew=n\r\nzeta=1\r\nAlpha=22\r\n\r\n[UI]\r\nb=3\r\n");
}

#[test]
fn unix_flavor_forgets_order() {
    let mut d = Document::parse(b"zeta=1\nalpha=2\n", Flavor::Unix).document;
    d.replace_all([("zeta", Value::string("1")), ("alpha", Value::string("2"))]);
    assert_eq!(String::from_utf8(d.to_bytes()).unwrap(), "[General]\nalpha=2\nzeta=1\n");
}

#[test]
fn bool_and_int_conversions() {
    assert!(!qstring_to_bool(""));
    assert!(!qstring_to_bool("0"));
    assert!(!qstring_to_bool("FaLsE"));
    assert!(qstring_to_bool("true"));
    assert!(qstring_to_bool("no")); // QVariant only treats "", "0", "false" as false
    assert_eq!(qstring_to_int(" 42 "), 42);
    assert_eq!(qstring_to_int("4x"), 0);
    assert_eq!(qstring_to_int("99999999999"), 0);
}

/// Deterministic fuzz: every generated string must survive write -> read.
#[test]
fn fuzz_roundtrip_strings() {
    let alphabet: Vec<char> = " \t\n\r\\\"';,=#@%/[]()aZ09xX\u{0}\u{1}\u{7f}\u{a0}çã日😀".chars().collect();
    let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for _ in 0..20_000 {
        let len = (next() % 12) as usize;
        let s: String = (0..len).map(|_| alphabet[(next() % alphabet.len() as u64) as usize]).collect();
        roundtrip(Value::string(s.clone()));
        let key_len = 1 + (next() % 6) as usize;
        let key: String = (0..key_len)
            .map(|_| alphabet[(next() % alphabet.len() as u64) as usize])
            .filter(|c| *c != '/' && *c != '\u{0}')
            .collect();
        let key = key.trim().to_owned();
        if key.is_empty() {
            continue;
        }
        let text = unix(&[(&key, Value::string("v"))]);
        let back = parse_unix(&text);
        assert_eq!(back.get(&key), Some(&Value::string("v")), "key {key:?} via {text:?}");
    }
}
