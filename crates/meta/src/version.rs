//! Port of Prism's `Version` (launcher/Version.cpp): sections of numeric /
//! textual / pre-release runs; numeric runs compare by length then digits after
//! stripping leading zeros; `+` starts an ignored appendix.

use std::cmp::Ordering;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Null,
    Textual,
    Numeric,
    PreRelease,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Section {
    kind: Kind,
    value: Vec<u16>,
}

impl Section {
    fn null() -> Self {
        Section { kind: Kind::Null, value: Vec::new() }
    }

    fn cmp(&self, other: &Section) -> Ordering {
        if self.kind == Kind::Numeric && other.kind == Kind::Numeric {
            return self.value.len().cmp(&other.value.len()).then_with(|| self.value.cmp(&other.value));
        }
        if self.kind == Kind::Null {
            return if other.kind == Kind::PreRelease { Ordering::Greater } else { Ordering::Less };
        }
        if other.kind == Kind::Null {
            return if self.kind == Kind::PreRelease { Ordering::Less } else { Ordering::Greater };
        }
        let min = self.value.len().min(other.value.len());
        for i in 0..min {
            if self.value[i] != other.value[i] {
                return self.value[i].cmp(&other.value[i]);
            }
        }
        self.value.len().cmp(&other.value.len())
    }
}

/// `QChar::isDigit` is Unicode `Nd`; we only treat ASCII digits as digits. Known
/// divergence for non-ASCII decimal digits, which do not occur in version strings
/// of Minecraft, loaders or libraries.
fn is_digit(u: u16) -> bool {
    char::from_u32(u as u32).is_some_and(|c| c.is_ascii_digit())
}

#[derive(Debug, Clone)]
pub struct Version {
    string: String,
    sections: Vec<Section>,
}

impl Version {
    pub fn new(s: &str) -> Self {
        let units: Vec<u16> = s.encode_utf16().collect();
        let mut sections = Vec::new();
        let len = units.len();
        let mut i = 0;
        while i < len {
            let mut cur = Section { kind: Kind::Textual, value: Vec::new() };
            let c = units[i];
            if c == '+' as u16 {
                break;
            }
            if c == '-' as u16 || c == ' ' as u16 {
                cur.value.push(c);
                i += 1;
                if i < len && !is_digit(units[i]) {
                    cur.kind = Kind::PreRelease;
                }
            } else if is_digit(c) {
                cur.kind = Kind::Numeric;
            }
            while i < len {
                let r = units[i];
                if (is_digit(r) != (cur.kind == Kind::Numeric))
                    || (r == ' ' as u16 && cur.kind == Kind::Numeric)
                    || (r == '-' as u16 && cur.kind != Kind::PreRelease)
                    || r == '+' as u16
                {
                    break;
                }
                cur.value.push(r);
                i += 1;
            }
            if !cur.value.is_empty() {
                if cur.kind == Kind::Numeric {
                    let zeros = cur.value.iter().take_while(|&&u| u == '0' as u16).count();
                    cur.value.drain(..zeros);
                }
                sections.push(cur);
            }
        }
        Version { string: s.to_owned(), sections }
    }

    pub fn as_str(&self) -> &str {
        &self.string
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        let n = self.sections.len().max(other.sections.len());
        for i in 0..n {
            let a = self.sections.get(i).cloned().unwrap_or_else(Section::null);
            let b = other.sections.get(i).cloned().unwrap_or_else(Section::null);
            match a.cmp(&b) {
                Ordering::Equal => continue,
                o => return o,
            }
        }
        Ordering::Equal
    }
}
impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl PartialEq for Version {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Version {}

#[cfg(test)]
mod tests {
    use super::*;

    /// tests/Version_test.cpp setupVersions()
    #[test]
    fn prism_version_cases() {
        let cases: &[(&str, &str, bool, bool)] = &[
            ("1.2.0", "1.2.0", false, true),
            ("1.42", "1.42", false, true),
            ("1.2.0", "1.2.1", true, false),
            ("1.2.0", "1.3.0", true, false),
            ("1.2.0", "2.2.0", true, false),
            ("1.2", "1.2.0", true, false),
            ("1.2", "1.2.1", true, false),
            ("1.2", "1.3.0", true, false),
            ("1.2", "2.2.0", true, false),
            ("1.41", "1.42", true, false),
            ("1.20.0-rc2", "1.20.1", true, false),
            ("1.2.1", "1.2.0", false, false),
            ("1.3.0", "1.2.0", false, false),
            ("2.2.0", "1.2.0", false, false),
            ("1.2.0", "1.2", false, false),
            ("1.2.1", "1.2", false, false),
            ("1.3.0", "1.2", false, false),
            ("2.2.0", "1.2", false, false),
            ("1.42", "1.41", false, false),
            ("1.20.2-rc2", "1.20.1", false, false),
        ];
        for (a, b, lt, eq) in cases {
            let (va, vb) = (Version::new(a), Version::new(b));
            assert_eq!(va < vb, *lt, "{a} < {b}");
            assert_eq!(va > vb, !lt && !eq, "{a} > {b}");
            assert_eq!(va == vb, *eq, "{a} == {b}");
        }
    }

    /// tests/testdata/Version/test_vectors.txt (FlexVer vectors), parsed like the
    /// Prism test: lines `a < b`, `a = b`, `a > b` after `simplified()`.
    #[test]
    fn flexver_test_vectors() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/prism-src/Version/test_vectors.txt");
        let text = std::fs::read_to_string(path).unwrap();
        let lines: Vec<&str> = text.split_inclusive('\n').collect();
        let mut n = 0;
        // Prism's loop stops before the last line (`!atEnd()` after reading it).
        for raw in &lines[..lines.len().saturating_sub(1)] {
            let line = raw.split_whitespace().collect::<Vec<_>>().join(" ");
            if line.starts_with('#') || line.is_empty() {
                continue;
            }
            for (sep, expect) in [('<', Ordering::Less), ('=', Ordering::Equal), ('>', Ordering::Greater)] {
                let parts: Vec<&str> = line.split(sep).collect();
                if parts.len() == 2 {
                    let (a, b) = (parts[0].trim(), parts[1].trim());
                    assert_eq!(Version::new(a).cmp(&Version::new(b)), expect, "{line}");
                    n += 1;
                    break;
                }
            }
        }
        // Every non-comment line of the vector file must have been checked.
        let candidates = lines[..lines.len().saturating_sub(1)]
            .iter()
            .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .count();
        assert_eq!(n, candidates);
    }
}
