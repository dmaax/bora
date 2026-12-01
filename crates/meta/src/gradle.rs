//! `GradleSpecifier`: `group:artifact:version[:classifier][@extension]`.

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GradleSpecifier {
    invalid_value: String,
    pub group_id: String,
    pub artifact_id: String,
    pub version: String,
    pub classifier: String,
    pub extension: Option<String>,
    valid: bool,
}

fn part_ok(s: &str) -> bool {
    !s.is_empty() && !s.contains(':') && !s.contains('@')
}

impl GradleSpecifier {
    /// Anchored regex `([^:@]+):([^:@]+):([^:@]+)(?::([^:@]+))?(?:@([^:@]+))?`.
    pub fn parse(value: &str) -> Self {
        let invalid = || GradleSpecifier { invalid_value: value.to_owned(), ..Default::default() };
        let (main, ext) = match value.split_once('@') {
            Some((m, e)) => {
                if !part_ok(e) {
                    return invalid();
                }
                (m, Some(e.to_owned()))
            }
            None => (value, None),
        };
        let parts: Vec<&str> = main.split(':').collect();
        if !(3..=4).contains(&parts.len()) || !parts.iter().all(|p| part_ok(p)) {
            return invalid();
        }
        GradleSpecifier {
            invalid_value: String::new(),
            group_id: parts[0].to_owned(),
            artifact_id: parts[1].to_owned(),
            version: parts[2].to_owned(),
            classifier: parts.get(3).map(|s| s.to_string()).unwrap_or_default(),
            extension: ext,
            valid: true,
        }
    }

    pub fn valid(&self) -> bool {
        self.valid
    }

    pub fn serialize(&self) -> String {
        if !self.valid {
            return self.invalid_value.clone();
        }
        let mut s = format!("{}:{}:{}", self.group_id, self.artifact_id, self.version);
        if !self.classifier.is_empty() {
            s.push(':');
            s.push_str(&self.classifier);
        }
        if let Some(e) = &self.extension {
            s.push('@');
            s.push_str(e);
        }
        s
    }

    pub fn file_name(&self) -> String {
        if !self.valid {
            return String::new();
        }
        let mut f = format!("{}-{}", self.artifact_id, self.version);
        if !self.classifier.is_empty() {
            f.push('-');
            f.push_str(&self.classifier);
        }
        f.push('.');
        f.push_str(self.extension.as_deref().unwrap_or("jar"));
        f
    }

    pub fn to_path(&self, filename_override: &str) -> String {
        if !self.valid {
            return String::new();
        }
        let file = if filename_override.is_empty() { self.file_name() } else { filename_override.to_owned() };
        format!("{}/{}/{}/{}", self.group_id.replace('.', "/"), self.artifact_id, self.version, file)
    }

    pub fn artifact_prefix(&self) -> String {
        format!("{}:{}", self.group_id, self.artifact_id)
    }

    /// `matchName`: same group, artifact and classifier (version ignored).
    pub fn match_name(&self, other: &GradleSpecifier) -> bool {
        other.artifact_id == self.artifact_id && other.group_id == self.group_id && other.classifier == self.classifier
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// tests/GradleSpecifier_test.cpp: test_Positive_Pass, test_Path, test_Negative
    #[test]
    fn prism_gradle_specifier_cases() {
        for through in [
            "org.gradle.test.classifiers:service:1.0",
            "org.gradle.test.classifiers:service:1.0:jdk15",
            "org.gradle.test.classifiers:service:1.0@jar",
            "org.gradle.test.classifiers:service:1.0:jdk15@jar",
            "org.gradle.test.classifiers:service:1.0:jdk15@jar.pack.xz",
        ] {
            let g = GradleSpecifier::parse(through);
            assert!(g.valid(), "{through}");
            assert_eq!(g.serialize(), through);
        }
        assert_eq!(GradleSpecifier::parse("group.id:artifact:1.0").to_path(""), "group/id/artifact/1.0/artifact-1.0.jar");
        assert_eq!(GradleSpecifier::parse("id.software:doom:1.666:demons@wad").to_path(""), "id/software/doom/1.666/doom-1.666-demons.wad");
        for bad in ["org:gradle.test:class:::ifiers:service:1.0::", "I like turtles", "", "herp.derp:artifact"] {
            let g = GradleSpecifier::parse(bad);
            assert!(!g.valid(), "{bad}");
            assert_eq!(g.serialize(), bad);
            assert_eq!(g.to_path(""), "");
        }
    }
}
