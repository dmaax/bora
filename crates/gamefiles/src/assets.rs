//! Asset index parsing and object planning (`AssetsUtils.cpp`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const DEFAULT_RESOURCE_BASE: &str = "https://resources.download.minecraft.net/";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetObject {
    pub hash: String,
    pub size: i64,
}

impl AssetObject {
    /// `getRelPath`: `<first two hash chars>/<hash>`
    pub fn rel_path(&self) -> String {
        format!("{}/{}", self.hash.get(..2).unwrap_or(""), self.hash)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AssetsIndex {
    pub id: String,
    pub is_virtual: bool,
    pub map_to_resources: bool,
    /// Keyed by asset name (QVariantMap = sorted).
    pub objects: BTreeMap<String, AssetObject>,
}

/// `loadAssetsIndexJson`: lenient like Prism (non-object entries become empty objects).
pub fn parse_index(id: &str, data: &[u8]) -> Option<AssetsIndex> {
    let v: serde_json::Value = serde_json::from_slice(data).ok()?;
    let root = v.as_object()?;
    let mut idx = AssetsIndex { id: id.to_owned(), ..Default::default() };
    idx.is_virtual = root.get("virtual").and_then(serde_json::Value::as_bool).unwrap_or(false);
    idx.map_to_resources = root.get("map_to_resources").and_then(serde_json::Value::as_bool).unwrap_or(false);
    if let Some(objs) = root.get("objects").and_then(serde_json::Value::as_object) {
        for (name, o) in objs {
            let hash = o.get("hash").and_then(serde_json::Value::as_str).unwrap_or("").to_owned();
            let size = o.get("size").and_then(serde_json::Value::as_f64).unwrap_or(0.0) as i64;
            idx.objects.insert(name.clone(), AssetObject { hash, size });
        }
    }
    Some(idx)
}

/// An object that must be (re)downloaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectDownload {
    pub url: String,
    pub path: PathBuf,
    pub sha1: String,
    pub size: i64,
}

/// `AssetsIndex::getDownloadJob`: objects whose file is missing or has a different
/// size. Duplicate hashes are planned once (Prism would queue the same file twice).
pub fn plan_objects(index: &AssetsIndex, data_root: &Path, resource_base: &str, file_size: impl Fn(&Path) -> Option<u64>) -> Vec<ObjectDownload> {
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for o in index.objects.values() {
        let rel = o.rel_path();
        let path = data_root.join("assets/objects").join(&rel);
        let ok = file_size(&path).is_some_and(|s| s as i64 == o.size);
        if !ok && seen.insert(rel.clone()) {
            out.push(ObjectDownload { url: format!("{resource_base}{rel}"), path, sha1: o.hash.clone(), size: o.size });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan() {
        let idx = parse_index("x", br#"{"map_to_resources":true,"objects":{"b.png":{"hash":"bdf48ef6b5d0d23bbb02e17d04865216179f510a","size":3665},"a.ogg":{"hash":"00aa","size":1},"dup":{"hash":"00aa","size":1}}}"#).unwrap();
        assert!(idx.map_to_resources && !idx.is_virtual);
        let have = Path::new("/d/assets/objects/00/00aa");
        let p = plan_objects(&idx, Path::new("/d"), DEFAULT_RESOURCE_BASE, |q| (q == have).then_some(1));
        assert_eq!(p, vec![ObjectDownload {
            url: "https://resources.download.minecraft.net/bd/bdf48ef6b5d0d23bbb02e17d04865216179f510a".into(),
            path: PathBuf::from("/d/assets/objects/bd/bdf48ef6b5d0d23bbb02e17d04865216179f510a"),
            sha1: "bdf48ef6b5d0d23bbb02e17d04865216179f510a".into(),
            size: 3665,
        }]);
        let p = plan_objects(&idx, Path::new("/d"), DEFAULT_RESOURCE_BASE, |_| None);
        assert_eq!(p.len(), 2, "duplicate hash planned once");
    }
}
