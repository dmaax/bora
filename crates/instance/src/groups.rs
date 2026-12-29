//! `instgroups.json`, ported from Prism 12.0.0 `InstanceList::saveGroupList` /
//! `loadGroupList`.
//!
//! * Location: data root; if absent, the legacy `<InstanceDir>/instgroups.json` is
//!   read and re-saved at the data root ([`LoadSource::Legacy`]).
//! * `formatVersion` is written as the string `"1"`, compared as an int on read.
//! * Groups carry `hidden`, `icon` (new in 12.0.0) and `instances`.
//! * Prism stores a group's instances in a `QSet`, so their order on disk is
//!   hash-dependent and not stable even in Prism; we write them sorted. Readers
//!   (Prism included) must not depend on that order.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

pub const FILE_NAME: &str = "instgroups.json";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Group {
    pub hidden: bool,
    pub icon: String,
    pub instances: BTreeSet<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GroupList {
    pub groups: BTreeMap<String, Group>,
    pub ungrouped_hidden: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadSource {
    None,
    DataRoot,
    /// Found only in the instance dir; Prism migrates it to the data root.
    Legacy,
}

impl GroupList {
    pub fn group_of(&self, instance_id: &str) -> Option<&str> {
        // Prism's index is id -> group, filled in iteration order; a later group wins.
        self.groups.iter().filter(|(_, g)| g.instances.contains(instance_id)).map(|(n, _)| n.as_str()).next_back()
    }

    /// `loadGroupList` on file contents. Invalid files yield an empty list, like Prism.
    pub fn parse(data: &[u8]) -> GroupList {
        let mut out = GroupList::default();
        let Ok(Value::Object(root)) = serde_json::from_slice::<Value>(data) else { return out };
        let version = match root.get("formatVersion") {
            Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(0),
            Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
            Some(Value::Bool(b)) => *b as i64,
            _ => 0,
        };
        if version != 1 {
            return out;
        }
        let Some(Value::Object(groups)) = root.get("groups") else { return out };
        for (name, v) in groups {
            if name.is_empty() {
                continue;
            }
            let Value::Object(g) = v else { continue };
            let Some(Value::Array(instances)) = g.get("instances") else { continue };
            let entry = out.groups.entry(name.clone()).or_default();
            entry.hidden = g.get("hidden").and_then(Value::as_bool).unwrap_or(false);
            entry.icon = g.get("icon").and_then(Value::as_str).unwrap_or("").to_owned();
            for i in instances {
                // QJsonValue::toString() of a non-string is "".
                entry.instances.insert(i.as_str().unwrap_or("").to_owned());
            }
        }
        out.ungrouped_hidden = root.get("ungrouped").and_then(|u| u.get("hidden")).and_then(Value::as_bool).unwrap_or(false);
        out
    }

    /// Load from the data root, falling back to the legacy location.
    pub fn load(data_root: &Path, instance_dir: &Path) -> std::io::Result<(GroupList, LoadSource)> {
        let primary = data_root.join(FILE_NAME);
        let (path, source) = if primary.exists() {
            (primary, LoadSource::DataRoot)
        } else {
            let legacy = instance_dir.join(FILE_NAME);
            if !legacy.exists() {
                return Ok((GroupList::default(), LoadSource::None));
            }
            (legacy, LoadSource::Legacy)
        };
        Ok((GroupList::parse(&std::fs::read(path)?), source))
    }

    /// `saveGroupList` (empty groups are not written: Prism builds the file from
    /// the id -> group index).
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut groups = Map::new();
        for (name, g) in &self.groups {
            if g.instances.is_empty() {
                continue;
            }
            let mut o = Map::new();
            o.insert("hidden".into(), g.hidden.into());
            o.insert("icon".into(), g.icon.clone().into());
            o.insert("instances".into(), Value::Array(g.instances.iter().map(|i| Value::String(i.clone())).collect()));
            groups.insert(name.clone(), Value::Object(o));
        }
        let mut top = Map::new();
        top.insert("formatVersion".into(), "1".into());
        top.insert("groups".into(), Value::Object(groups));
        if self.ungrouped_hidden {
            let mut u = Map::new();
            u.insert("hidden".into(), true.into());
            top.insert("ungrouped".into(), Value::Object(u));
        }
        bora_qtjson::to_indented(&Value::Object(top)).into_bytes()
    }

    pub fn path(data_root: &Path) -> PathBuf {
        data_root.join(FILE_NAME)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_write() {
        let src = br#"{"formatVersion":"1","groups":{"Mods":{"hidden":true,"icon":"diamond","instances":["b","a"]},"":{"instances":["x"]},"Bad":{"hidden":true}},"ungrouped":{"hidden":true}}"#;
        let g = GroupList::parse(src);
        assert_eq!(g.groups.len(), 1);
        assert_eq!(g.group_of("a"), Some("Mods"));
        assert!(g.ungrouped_hidden);
        let out = String::from_utf8(g.to_bytes()).unwrap();
        assert_eq!(
            out,
            "{\n    \"formatVersion\": \"1\",\n    \"groups\": {\n        \"Mods\": {\n            \"hidden\": true,\n            \"icon\": \"diamond\",\n            \"instances\": [\n                \"a\",\n                \"b\"\n            ]\n        }\n    },\n    \"ungrouped\": {\n        \"hidden\": true\n    }\n}\n"
        );
        assert_eq!(GroupList::parse(out.as_bytes()), g);
    }

    #[test]
    fn version_mismatch_or_garbage_is_empty() {
        assert_eq!(GroupList::parse(br#"{"formatVersion":"2","groups":{"A":{"instances":["x"]}}}"#), GroupList::default());
        assert_eq!(GroupList::parse(b"not json"), GroupList::default());
        // numeric formatVersion is accepted (toVariant().toInt())
        assert_eq!(GroupList::parse(br#"{"formatVersion":1,"groups":{"A":{"instances":["x"]}}}"#).groups.len(), 1);
    }

    #[test]
    fn legacy_location_fallback() {
        let d = tempfile::tempdir().unwrap();
        let inst = d.path().join("instances");
        std::fs::create_dir_all(&inst).unwrap();
        std::fs::write(inst.join(FILE_NAME), br#"{"formatVersion":"1","groups":{"G":{"instances":["i"]}}}"#).unwrap();
        let (g, src) = GroupList::load(d.path(), &inst).unwrap();
        assert_eq!(src, LoadSource::Legacy);
        assert_eq!(g.group_of("i"), Some("G"));
    }
}
