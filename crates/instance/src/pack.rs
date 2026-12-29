//! `mmc-pack.json` (component list), ported from Prism 12.0.0
//! `minecraft/PackProfile.cpp` (`componentToJsonV1`, `componentFromJsonV1`,
//! `savePackProfile`, `loadPackProfile`) and `meta/JsonFormat.cpp` (requires).

use serde_json::{Map, Value};

pub const FORMAT_VERSION: i64 = 1;

/// One entry of `cachedRequires` / `cachedConflicts` (`Meta::Require`). Prism keeps
/// them in a `std::set` ordered (and deduplicated) by `uid`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Require {
    pub uid: String,
    pub equals: String,
    pub suggests: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ComponentEntry {
    pub uid: String,
    pub version: String,
    pub dependency_only: bool,
    pub important: bool,
    pub disabled: bool,
    pub cached_version: String,
    pub cached_name: String,
    pub cached_requires: Vec<Require>,
    pub cached_conflicts: Vec<Require>,
    /// Written as `cachedVolatile` but read back from `volatile` — a Prism quirk
    /// reproduced on purpose (PackProfile.cpp). After a load this is therefore
    /// usually `false` until the component is resolved again.
    pub cached_volatile: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PackProfileFile {
    pub components: Vec<ComponentEntry>,
}

#[derive(Debug, thiserror::Error)]
pub enum PackError {
    #[error("couldn't parse mmc-pack.json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("bad mmc-pack.json format: {0}")]
    Format(String),
}

fn qstring(v: Option<&Value>) -> String {
    // QJsonValue::toString(): only strings convert.
    v.and_then(Value::as_str).unwrap_or_default().to_owned()
}

fn qbool(v: Option<&Value>) -> bool {
    // QJsonValue::toBool(): only `true` is true.
    v.and_then(Value::as_bool).unwrap_or(false)
}

fn parse_requires(obj: &Map<String, Value>, key: &str) -> Result<Vec<Require>, PackError> {
    let mut set: Vec<Require> = Vec::new();
    let Some(v) = obj.get(key) else { return Ok(set) };
    let arr = v.as_array().ok_or_else(|| PackError::Format(format!("{key} is not an array")))?;
    for item in arr {
        let o = item.as_object().ok_or_else(|| PackError::Format(format!("{key} entry is not an object")))?;
        let uid = o.get("uid").and_then(Value::as_str).ok_or_else(|| PackError::Format(format!("{key} entry without uid")))?;
        let r = Require { uid: uid.to_owned(), equals: qstring(o.get("equals")), suggests: qstring(o.get("suggests")) };
        // std::set::insert keeps the first element with an equal uid.
        if !set.iter().any(|x| x.uid == r.uid) {
            set.push(r);
        }
    }
    set.sort_by(|a, b| a.uid.encode_utf16().cmp(b.uid.encode_utf16()));
    Ok(set)
}

fn requires_to_json(reqs: &[Require]) -> Value {
    Value::Array(
        reqs.iter()
            .map(|r| {
                let mut o = Map::new();
                o.insert("uid".into(), r.uid.clone().into());
                if !r.equals.is_empty() {
                    o.insert("equals".into(), r.equals.clone().into());
                }
                if !r.suggests.is_empty() {
                    o.insert("suggests".into(), r.suggests.clone().into());
                }
                Value::Object(o)
            })
            .collect(),
    )
}

impl ComponentEntry {
    fn from_json(obj: &Map<String, Value>) -> Result<Self, PackError> {
        let uid = obj.get("uid").and_then(Value::as_str).ok_or_else(|| PackError::Format("component without uid".into()))?;
        Ok(ComponentEntry {
            uid: uid.to_owned(),
            version: qstring(obj.get("version")),
            dependency_only: qbool(obj.get("dependencyOnly")),
            important: qbool(obj.get("important")),
            disabled: qbool(obj.get("disabled")),
            cached_version: qstring(obj.get("cachedVersion")),
            cached_name: qstring(obj.get("cachedName")),
            cached_requires: parse_requires(obj, "cachedRequires")?,
            cached_conflicts: parse_requires(obj, "cachedConflicts")?,
            cached_volatile: qbool(obj.get("volatile")),
        })
    }

    fn to_json(&self) -> Value {
        let mut o = Map::new();
        o.insert("uid".into(), self.uid.clone().into());
        if !self.version.is_empty() {
            o.insert("version".into(), self.version.clone().into());
        }
        if self.dependency_only {
            o.insert("dependencyOnly".into(), true.into());
        }
        if self.important {
            o.insert("important".into(), true.into());
        }
        if self.disabled {
            o.insert("disabled".into(), true.into());
        }
        if !self.cached_version.is_empty() {
            o.insert("cachedVersion".into(), self.cached_version.clone().into());
        }
        if !self.cached_name.is_empty() {
            o.insert("cachedName".into(), self.cached_name.clone().into());
        }
        if !self.cached_requires.is_empty() {
            o.insert("cachedRequires".into(), requires_to_json(&self.cached_requires));
        }
        if !self.cached_conflicts.is_empty() {
            o.insert("cachedConflicts".into(), requires_to_json(&self.cached_conflicts));
        }
        if self.cached_volatile {
            o.insert("cachedVolatile".into(), true.into());
        }
        Value::Object(o)
    }
}

impl PackProfileFile {
    /// `loadPackProfile`: whole file rejected on any structural error.
    pub fn parse(data: &[u8]) -> Result<Self, PackError> {
        let v: Value = serde_json::from_slice(data)?;
        let obj = v.as_object().ok_or_else(|| PackError::Format("top level is not an object".into()))?;
        let version = obj.get("formatVersion").and_then(Value::as_i64).ok_or_else(|| PackError::Format("formatVersion missing".into()))?;
        if version != FORMAT_VERSION {
            return Err(PackError::Format(format!("Invalid component file version, expected {FORMAT_VERSION}")));
        }
        let arr = obj.get("components").and_then(Value::as_array).ok_or_else(|| PackError::Format("components missing".into()))?;
        let components = arr
            .iter()
            .map(|c| c.as_object().ok_or_else(|| PackError::Format("Component must be an object.".into())).and_then(ComponentEntry::from_json))
            .collect::<Result<_, _>>()?;
        Ok(PackProfileFile { components })
    }

    /// `savePackProfile` (QJsonDocument::Indented).
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut o = Map::new();
        o.insert("formatVersion".into(), FORMAT_VERSION.into());
        o.insert("components".into(), Value::Array(self.components.iter().map(ComponentEntry::to_json).collect()));
        bora_qtjson::to_indented(&Value::Object(o)).into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volatile_asymmetry_is_reproduced() {
        let p = PackProfileFile::parse(br#"{"formatVersion":1,"components":[{"uid":"a","cachedVolatile":true}]}"#).unwrap();
        assert!(!p.components[0].cached_volatile);
        let p = PackProfileFile::parse(br#"{"formatVersion":1,"components":[{"uid":"a","volatile":true}]}"#).unwrap();
        assert!(p.components[0].cached_volatile);
    }

    #[test]
    fn rejects_wrong_version_and_missing_uid() {
        assert!(PackProfileFile::parse(br#"{"formatVersion":2,"components":[]}"#).is_err());
        assert!(PackProfileFile::parse(br#"{"formatVersion":1,"components":[{}]}"#).is_err());
    }

    #[test]
    fn requires_are_a_set_ordered_by_uid() {
        let p = PackProfileFile::parse(br#"{"formatVersion":1,"components":[{"uid":"a","cachedRequires":[{"uid":"z"},{"uid":"b","equals":"1"},{"uid":"z","suggests":"2"}]}]}"#).unwrap();
        let r = &p.components[0].cached_requires;
        assert_eq!(r.iter().map(|x| x.uid.as_str()).collect::<Vec<_>>(), vec!["b", "z"]);
        assert_eq!(r[1].suggests, "");
    }
}
