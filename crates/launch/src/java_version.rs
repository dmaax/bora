//! `JavaVersion` (java/JavaVersion.cpp): parsing and the predicates the launch uses.

use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JavaVersion {
    pub string: String,
    pub parseable: bool,
    pub major: i32,
    pub minor: i32,
    pub security: i32,
    pub prerelease: String,
}

fn re(with_one: bool) -> &'static regex::Regex {
    static WITH: OnceLock<regex::Regex> = OnceLock::new();
    static WITHOUT: OnceLock<regex::Regex> = OnceLock::new();
    if with_one {
        WITH.get_or_init(|| {
            regex::Regex::new(r"1[.](?<major>[0-9]+)([.](?<minor>[0-9]+))?(_(?<security>[0-9]+)?)?(-(?<prerelease>[a-zA-Z0-9]+))?").expect("re")
        })
    } else {
        WITHOUT.get_or_init(|| {
            regex::Regex::new(r"(?<major>[0-9]+)([.](?<minor>[0-9]+))?([.](?<security>[0-9]+))?(-(?<prerelease>[a-zA-Z0-9]+))?").expect("re")
        })
    }
}

impl JavaVersion {
    pub fn parse(s: &str) -> Self {
        let caps = re(s.starts_with("1.")).captures(s);
        // QString::toInt: invalid/overflow -> 0
        let int = |name: &str| caps.as_ref().and_then(|c| c.name(name)).and_then(|m| m.as_str().parse::<i32>().ok()).unwrap_or(0);
        JavaVersion {
            string: s.to_owned(),
            parseable: caps.is_some(),
            major: int("major"),
            minor: int("minor"),
            security: int("security"),
            prerelease: caps.as_ref().and_then(|c| c.name("prerelease")).map(|m| m.as_str().to_owned()).unwrap_or_default(),
        }
    }

    pub fn requires_perm_gen(&self) -> bool {
        !self.parseable || self.major < 8
    }

    pub fn defaults_to_utf8(&self) -> bool {
        self.parseable && self.major >= 18
    }

    pub fn is_modular(&self) -> bool {
        self.parseable && self.major >= 9
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_versions() {
        let v = JavaVersion::parse("1.8.0_412");
        assert_eq!((v.major, v.minor, v.security, v.parseable), (8, 0, 412, true));
        assert!(!v.requires_perm_gen() && !v.is_modular());
        let v = JavaVersion::parse("21.0.5");
        assert_eq!((v.major, v.minor, v.security), (21, 0, 5));
        assert!(v.is_modular() && v.defaults_to_utf8());
        let v = JavaVersion::parse("");
        assert!(!v.parseable && v.requires_perm_gen());
        let v = JavaVersion::parse("1.7.0-ea");
        assert_eq!((v.major, v.prerelease.as_str()), (7, "ea"));
        assert!(v.requires_perm_gen());
        let v = JavaVersion::parse("17-internal");
        assert_eq!((v.major, v.prerelease.as_str()), (17, "internal"));
    }
}
