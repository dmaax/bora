//! The order of the instance list: port of
//! `ui/instanceview/InstanceProxyModel.cpp` (`subSortLessThan`, setting
//! `InstSortMode`) and of the `QCollator` / `QString::localeAwareCompare`
//! comparisons it and `InstanceView::updateGeometries` (group order) use.
//!
//! Qt compares with ICU's collation for the system locale. We do not ship
//! ICU: [`collate`] implements the root (CLDR) order for what instance names
//! are made of — whitespace, then punctuation, symbols, digits and letters,
//! Latin-1 accents as a secondary difference and case as a tertiary one —
//! which is what Qt gives for English locales (D-033).

use std::cmp::Ordering;

/// `InstSortMode` (`LauncherPage.cpp`): `Name` (default), `LastLaunch`, `Playtime`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortMode {
    Name,
    LastLaunch,
    Playtime,
}

impl SortMode {
    /// Any other value sorts by name, like `subSortLessThan`'s `else`.
    pub fn from_setting(value: &str) -> SortMode {
        match value {
            "LastLaunch" => SortMode::LastLaunch,
            "Playtime" => SortMode::Playtime,
            _ => SortMode::Name,
        }
    }

    pub fn as_setting(self) -> &'static str {
        match self {
            SortMode::Name => "Name",
            SortMode::LastLaunch => "LastLaunch",
            SortMode::Playtime => "Playtime",
        }
    }
}

/// What the sort looks at.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SortKey {
    pub name: String,
    /// `lastLaunchTime` (ms since the epoch).
    pub last_launch: i64,
    /// `totalTimePlayed` (seconds).
    pub played: i64,
}

/// `InstanceProxyModel::subSortLessThan` as an ordering. Ties keep the
/// source order (`QSortFilterProxyModel` sorts stably).
pub fn compare(mode: SortMode, a: &SortKey, b: &SortKey) -> Ordering {
    match mode {
        SortMode::LastLaunch => b.last_launch.cmp(&a.last_launch),
        SortMode::Playtime => b.played.cmp(&a.played).then_with(|| natural_cmp(&a.name, &b.name)),
        SortMode::Name => natural_cmp(&a.name, &b.name),
    }
}

/// `m_naturalSort`: `QCollator` with `setNumericMode(true)` and
/// `Qt::CaseInsensitive`.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    collate(a, b, true, false)
}

/// `QString::localeAwareCompare` (a default `QCollator`: case-sensitive, not numeric).
pub fn locale_cmp(a: &str, b: &str) -> Ordering {
    collate(a, b, false, true)
}

/// CLDR root order of the ASCII characters that are not letters or digits:
/// whitespace, punctuation, symbols, currency.
const ASCII_ORDER: &str = "\t\n\u{b}\u{c}\r _-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Primary {
    /// Whitespace, punctuation and symbols, by `ASCII_ORDER`.
    Mark(u32),
    /// A digit, or in numeric mode a whole number (no leading zeros).
    Digits(usize, String),
    Letter(char),
    /// Anything else, by code point.
    Other(u32),
}

/// A Latin-1 letter with an accent: its base letter.
fn base_letter(c: char) -> Option<char> {
    Some(match c {
        'à'..='å' => 'a',
        'ç' => 'c',
        'è'..='ë' => 'e',
        'ì'..='ï' => 'i',
        'ñ' => 'n',
        'ò'..='ö' | 'ø' => 'o',
        'ù'..='ü' => 'u',
        'ý' | 'ÿ' => 'y',
        _ => return None,
    })
}

/// One collation element: primary weight, accent (secondary), uppercase (tertiary).
fn elements(s: &str, numeric: bool) -> Vec<(Primary, bool, bool)> {
    let mut out = Vec::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() {
            let mut digits = String::from(c);
            if numeric {
                while let Some(d) = chars.peek().copied().filter(char::is_ascii_digit) {
                    digits.push(d);
                    chars.next();
                }
            }
            let trimmed = digits.trim_start_matches('0');
            let trimmed = if trimmed.is_empty() { "0" } else { trimmed };
            out.push((Primary::Digits(trimmed.len(), trimmed.to_owned()), false, false));
            continue;
        }
        let lower: char = c.to_lowercase().next().unwrap_or(c);
        let upper = lower != c;
        let element = if lower.is_ascii_lowercase() {
            (Primary::Letter(lower), false, upper)
        } else if let Some(base) = base_letter(lower) {
            (Primary::Letter(base), true, upper)
        } else if let Some(i) = ASCII_ORDER.find(c) {
            (Primary::Mark(i as u32), false, false)
        } else {
            (Primary::Other(lower as u32), false, upper)
        };
        out.push(element);
    }
    out
}

fn collate(a: &str, b: &str, numeric: bool, case_sensitive: bool) -> Ordering {
    let (ea, eb) = (elements(a, numeric), elements(b, numeric));
    let primary = |e: &[(Primary, bool, bool)]| e.iter().map(|x| x.0.clone()).collect::<Vec<_>>();
    primary(&ea)
        .cmp(&primary(&eb))
        .then_with(|| ea.iter().map(|x| x.1).cmp(eb.iter().map(|x| x.1)))
        .then_with(|| if case_sensitive { ea.iter().map(|x| x.2).cmp(eb.iter().map(|x| x.2)) } else { Ordering::Equal })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted(names: &[&str], cmp: fn(&str, &str) -> Ordering) -> Vec<String> {
        let mut v: Vec<String> = names.iter().map(|s| s.to_string()).collect();
        v.sort_by(|a, b| cmp(a, b));
        v
    }

    #[test]
    fn natural_order_is_numeric_and_ignores_case() {
        assert_eq!(sorted(&["Pack 10", "pack 9", "Pack 1", "pack 010a"], natural_cmp), ["Pack 1", "pack 9", "Pack 10", "pack 010a"]);
        assert_eq!(natural_cmp("ABC", "abc"), Ordering::Equal);
        assert_eq!(sorted(&["b", "Ä", "a", "1.20.1", "1.9"], natural_cmp), ["1.9", "1.20.1", "a", "Ä", "b"]);
        // whitespace and punctuation before digits before letters
        assert_eq!(sorted(&["a", "_a", " a", "1a"], natural_cmp), [" a", "_a", "1a", "a"]);
    }

    #[test]
    fn locale_order_puts_lowercase_first() {
        assert_eq!(sorted(&["B", "a", "A", "b"], locale_cmp), ["a", "A", "b", "B"]);
        assert_eq!(locale_cmp("item10", "item9"), Ordering::Less); // not numeric
    }

    #[test]
    fn sort_modes() {
        let key = |name: &str, last: i64, played: i64| SortKey { name: name.into(), last_launch: last, played };
        let mut v = vec![key("b", 5, 10), key("a", 1, 10), key("c", 9, 0), key("d", 5, 30)];
        let names = |v: &[SortKey]| v.iter().map(|k| k.name.clone()).collect::<Vec<_>>();
        v.sort_by(|a, b| compare(SortMode::Name, a, b));
        assert_eq!(names(&v), ["a", "b", "c", "d"]);
        v.sort_by(|a, b| compare(SortMode::LastLaunch, a, b));
        assert_eq!(names(&v), ["c", "b", "d", "a"]); // ties keep their order
        v.sort_by(|a, b| compare(SortMode::Playtime, a, b));
        assert_eq!(names(&v), ["d", "a", "b", "c"]);
        assert_eq!(SortMode::from_setting("Whatever"), SortMode::Name);
    }
}
