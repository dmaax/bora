//! Fixture test porting Prism 12.0.0's own `tests/XmlLogs_test.cpp` against
//! its `tests/testdata/TestLogs` data (vendored in
//! `tests/fixtures/prism-src/TestLogs`): real game logs (vanilla 1.21.5 and a
//! TerraFirmaGreg Modern pack) with the level sequence Prism's parser is
//! expected to produce for both the plain-text and the log4j XML forms.

use std::path::Path;

use bora_launch::logparse::{guess_level, LogParser, MessageLevel, ParsedItem};

fn fixtures() -> &'static Path {
    static FIXTURES: std::sync::LazyLock<std::path::PathBuf> =
        std::sync::LazyLock::new(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/prism-src/TestLogs"));
    FIXTURES.as_path()
}

fn read_levels(name: &str) -> Vec<MessageLevel> {
    let text = std::fs::read_to_string(fixtures().join(name)).unwrap();
    text.lines().filter(|l| !l.is_empty()).map(MessageLevel::from_name).collect()
}

/// `XmlLogParseTest::parseLines`: feed each line through one parser, keep
/// every produced item's level (entries formatted like the console does).
fn parse_levels(log: &str) -> Vec<(MessageLevel, String)> {
    let mut parser = LogParser::new();
    let mut out = Vec::new();
    let mut last = MessageLevel::Unknown;
    for line in log.lines() {
        parser.append_line(line);
        match parser.parse_available() {
            Ok(items) => {
                for item in items {
                    match item {
                        ParsedItem::Entry(e) => {
                            out.push((e.level, e.format()));
                            last = e.level;
                        }
                        ParsedItem::Plain(mut msg) => {
                            let mut level = MessageLevel::take_from_line(&mut msg);
                            if level == MessageLevel::Unknown {
                                level = guess_level(&msg, last);
                            }
                            out.push((level, msg.clone()));
                            last = level;
                        }
                    }
                }
            }
            Err(e) => panic!("[Log4j Parse Error] {e}"),
        }
    }
    out
}

/// The messages the parser produces (entry message text, plain lines as-is):
/// `XmlLogParseTest::parseMessages`, independent of the time zone.
fn parse_messages(log: &str) -> Vec<String> {
    let mut parser = LogParser::new();
    let mut out = Vec::new();
    for line in log.lines() {
        parser.append_line(line);
        for item in parser.parse_available().unwrap() {
            match item {
                ParsedItem::Entry(e) => out.push(e.message),
                ParsedItem::Plain(m) => out.push(m),
            }
        }
    }
    out
}

#[test]
fn short_vanilla_plain_matches_prism_levels() {
    let log = std::fs::read_to_string(fixtures().join("vanilla-1.21.5.text.log")).unwrap();
    let expected = read_levels("vanilla-1.21.5-levels.txt");
    let got = parse_levels(&log);
    assert_eq!(got.len(), 25, "entry count");
    let levels: Vec<_> = got.iter().map(|(l, _)| *l).collect();
    assert_eq!(levels, expected);
    // Plain text passes through unchanged.
    let messages: Vec<_> = parse_messages(&log);
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(messages, lines);
}

#[test]
fn short_vanilla_xml_matches_prism_levels() {
    let log = std::fs::read_to_string(fixtures().join("vanilla-1.21.5.xml.log")).unwrap();
    let expected = read_levels("vanilla-1.21.5-levels.txt");
    let got = parse_levels(&log);
    assert_eq!(got.len(), 25, "entry count");
    let levels: Vec<_> = got.iter().map(|(l, _)| *l).collect();
    assert_eq!(levels, expected);
}

#[test]
fn long_forge_plain_matches_prism_levels() {
    let log = std::fs::read_to_string(fixtures().join("TerraFirmaGreg-Modern-forge.text.log")).unwrap();
    let expected = read_levels("TerraFirmaGreg-Modern-levels.txt");
    let got = parse_levels(&log);
    assert_eq!(got.len(), 945, "entry count");
    let levels: Vec<_> = got.iter().map(|(l, _)| *l).collect();
    assert_eq!(levels, expected);
}

#[test]
fn long_forge_xml_matches_prism_levels() {
    let log = std::fs::read_to_string(fixtures().join("TerraFirmaGreg-Modern-forge.xml.log")).unwrap();
    let expected = read_levels("TerraFirmaGreg-Modern-xml-levels.txt");
    let got = parse_levels(&log);
    assert_eq!(got.len(), 869, "entry count");
    let levels: Vec<_> = got.iter().map(|(l, _)| *l).collect();
    assert_eq!(levels, expected);
}
