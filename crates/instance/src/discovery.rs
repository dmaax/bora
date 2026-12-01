//! Instance discovery, ported from Prism 12.0.0 `InstanceList::discoverInstances`.
//!
//! Every directory (hidden ones included, symlinks followed) directly inside each
//! instance root that contains `instance.cfg` is an instance; its folder name is
//! the instance id. A symlinked directory is skipped when its target lies inside
//! any configured root (it would be a duplicate). The first root claiming an id
//! wins. Roots are `InstanceDir` followed by `AdditionalInstanceDirs` (JSON list).

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Discovered {
    pub id: String,
    pub root: PathBuf,
    pub path: PathBuf,
}

/// `QDirListing` iteration order is filesystem order; we sort by file name for
/// determinism (Prism's own order is not specified either).
pub fn discover(roots: &[PathBuf]) -> Vec<Discovered> {
    let canonical_roots: Vec<PathBuf> = roots.iter().filter_map(|r| std::fs::canonicalize(r).ok()).collect();
    let mut out: Vec<Discovered> = Vec::new();
    for root in roots {
        let Ok(rd) = std::fs::read_dir(root) else { continue };
        let mut entries: Vec<_> = rd.filter_map(Result::ok).collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let path = e.path();
            if !path.is_dir() || !path.join("instance.cfg").exists() {
                continue;
            }
            let is_symlink = std::fs::symlink_metadata(&path).map(|m| m.file_type().is_symlink()).unwrap_or(false);
            if is_symlink
                && let Ok(target) = std::fs::canonicalize(&path)
                && canonical_roots.iter().any(|r| target.starts_with(r))
            {
                continue;
            }
            let id = e.file_name().to_string_lossy().into_owned();
            if out.iter().any(|d| d.id == id) {
                continue;
            }
            out.push(Discovered { id, root: root.clone(), path });
        }
    }
    out
}

/// Instance roots from the `InstanceDir` and `AdditionalInstanceDirs` settings,
/// resolved against the data root (relative paths are relative to it).
pub fn roots(data_root: &Path, instance_dir: &str, additional_json: &str) -> Vec<PathBuf> {
    let resolve = |p: &str| {
        let p = Path::new(p);
        if p.is_absolute() { p.to_owned() } else { data_root.join(p) }
    };
    let mut v = vec![resolve(instance_dir)];
    if let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(additional_json) {
        for i in items {
            if let Some(s) = i.as_str() {
                v.push(resolve(s));
            }
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(dir: &Path, name: &str) {
        std::fs::create_dir_all(dir.join(name)).unwrap();
        std::fs::write(dir.join(name).join("instance.cfg"), "").unwrap();
    }

    #[test]
    fn finds_instances_and_rules() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("instances");
        let b = d.path().join("more");
        mk(&a, "one");
        mk(&a, ".hidden");
        std::fs::create_dir_all(a.join("not-an-instance")).unwrap();
        mk(&b, "one"); // duplicate id: first root wins
        mk(&b, "two");
        #[cfg(unix)]
        std::os::unix::fs::symlink(a.join("one"), b.join("link-into-root")).unwrap();
        let found = discover(&roots(d.path(), "instances", r#"["more"]"#));
        let ids: Vec<_> = found.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, vec![".hidden", "one", "two"]);
        assert_eq!(found[1].root, a);
    }
}
