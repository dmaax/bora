//! `RuntimeContext` (RuntimeContext.h) and library `Rule`s (minecraft/Rule.cpp).

use serde_json::Value;

use crate::json::Obj;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeContext {
    /// "32" / "64" (Java checker `JavaArchitecture`).
    pub java_architecture: String,
    /// `os.arch` reported by Java (`JavaRealArchitecture`), e.g. "amd64".
    pub java_real_architecture: String,
    /// `SysInfo::currentSystem()`: "linux", "osx", "windows", "freebsd", "openbsd".
    pub system: String,
}

impl RuntimeContext {
    pub fn current_system() -> &'static str {
        if cfg!(target_os = "linux") {
            "linux"
        } else if cfg!(target_os = "macos") {
            "osx"
        } else if cfg!(windows) {
            "windows"
        } else if cfg!(target_os = "freebsd") {
            "freebsd"
        } else if cfg!(target_os = "openbsd") {
            "openbsd"
        } else {
            "unknown"
        }
    }

    pub fn mapped_java_real_architecture(&self) -> &str {
        match self.java_real_architecture.as_str() {
            "amd64" => "x86_64",
            "i386" | "i686" => "x86",
            "aarch64" => "arm64",
            "arm" | "armhf" => "arm32",
            other => other,
        }
    }

    pub fn classifier(&self) -> String {
        format!("{}-{}", self.system, self.mapped_java_real_architecture())
    }

    pub fn is_legacy_arch(&self) -> bool {
        matches!(self.mapped_java_real_architecture(), "x86_64" | "x86")
    }

    pub fn classifier_matches(&self, target: &str) -> bool {
        target == self.classifier() || (self.is_legacy_arch() && target == self.system)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Allow,
    Disallow,
    Defer,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub action: Action,
    /// `os.name` (and the unsupported `os.version`, kept for round-tripping).
    pub os: Option<(String, String)>,
}

impl Rule {
    /// `Rule::fromJson`. Note: an `os` object without `name` (e.g. only `arch`)
    /// yields a rule that applies everywhere — Prism ignores everything but the name.
    pub fn from_json(o: &Obj) -> Rule {
        let action = match o.get("action") {
            Some(Value::String(s)) if s == "allow" => Action::Allow,
            Some(Value::String(s)) if s == "disallow" => Action::Disallow,
            _ => Action::Defer,
        };
        let os = o.get("os").and_then(Value::as_object).and_then(|os| {
            os.get("name").and_then(Value::as_str).map(|n| {
                (n.to_owned(), os.get("version").and_then(Value::as_str).unwrap_or("").to_owned())
            })
        });
        Rule { action, os }
    }

    pub fn apply(&self, ctx: &RuntimeContext) -> Action {
        match &self.os {
            Some((name, _)) if !ctx.classifier_matches(name) => Action::Defer,
            _ => self.action,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(sys: &str, real: &str) -> RuntimeContext {
        RuntimeContext { java_architecture: "64".into(), java_real_architecture: real.into(), system: sys.into() }
    }

    #[test]
    fn classifiers() {
        let c = ctx("linux", "amd64");
        assert_eq!(c.classifier(), "linux-x86_64");
        assert!(c.classifier_matches("linux") && c.classifier_matches("linux-x86_64"));
        assert!(!c.classifier_matches("linux-arm64"));
        let a = ctx("linux", "aarch64");
        assert!(!a.classifier_matches("linux"), "non-legacy arch needs the precise classifier");
        assert!(a.classifier_matches("linux-arm64"));
    }

    #[test]
    fn rules() {
        let r = Rule::from_json(serde_json::json!({"action":"allow","os":{"arch":"x86"}}).as_object().unwrap());
        assert_eq!(r.os, None);
        assert_eq!(r.apply(&ctx("osx", "amd64")), Action::Allow);
        let r = Rule::from_json(serde_json::json!({"action":"disallow","os":{"name":"osx"}}).as_object().unwrap());
        assert_eq!(r.apply(&ctx("linux", "amd64")), Action::Defer);
        assert_eq!(r.apply(&ctx("osx", "amd64")), Action::Disallow);
    }
}
