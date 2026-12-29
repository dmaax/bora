//! Component dependency resolution, ported from Prism 12.0.0
//! `minecraft/ComponentUpdateTask.cpp` (`loadComponents`, `resolveDependencies`,
//! `gatherRequirementsFromComponents`, `getTrivialRemovals`,
//! `getTrivialComponentChanges`) and `Component::updateCachedData`.
//!
//! The algorithm is Prism's "naive" one, reproduced exactly (including its
//! insertion-position behaviour), because the resulting `mmc-pack.json` must be
//! identical to what Prism writes.

use bora_instance::pack::{ComponentEntry, PackProfileFile, Require as PackRequire};

use crate::version::Version;
use crate::version_file::{Require, VersionFile};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ResolveError {
    /// Components whose version file could not be loaded: `(uid, version)`.
    #[error("Some component metadata load tasks failed: {}", .0.iter().map(|(u, v)| format!("{u}:{v}")).collect::<Vec<_>>().join(", "))]
    LoadFailed(Vec<(String, String)>),
    #[error("Conflicting requirements detected during dependency checking!")]
    ConflictingRequirements,
    #[error("Instance has conflicting dependencies.")]
    ConflictingDependencies,
    #[error("Instance has unresolved dependencies while loading/checking for launch.")]
    Unresolved,
}

/// Where version files come from. `custom` = a `patches/<uid>.json` file.
pub trait VersionSource {
    /// `None` if the file cannot be loaded (offline and not cached, or missing).
    fn load(&self, uid: &str, version: &str) -> Option<(VersionFile, bool)>;
}

#[derive(Debug, Clone)]
struct Comp {
    entry: ComponentEntry,
    file: Option<VersionFile>,
    custom: bool,
    loaded: bool,
}

#[derive(Debug, Clone)]
struct RequireEx {
    uid: String,
    equals: String,
    suggests: String,
    index_of_first_dependee: usize,
}

fn to_pack_requires(r: &[Require]) -> Vec<PackRequire> {
    r.iter().map(|x| PackRequire { uid: x.uid.clone(), equals: x.equals.clone(), suggests: x.suggests.clone() }).collect()
}

impl Comp {
    /// `Component::updateCachedData`
    fn update_cached_data(&mut self) {
        match &self.file {
            Some(f) => {
                self.entry.cached_name = f.name.clone();
                self.entry.cached_version = f.version.clone();
                self.entry.cached_volatile = f.volatile;
                self.entry.cached_requires = to_pack_requires(&f.requires);
                self.entry.cached_conflicts = to_pack_requires(&f.conflicts);
            }
            None => {
                self.entry.cached_requires.clear();
                self.entry.cached_conflicts.clear();
            }
        }
    }
}

/// `composeRequirement`
fn compose(a: &RequireEx, b: &RequireEx) -> Option<RequireEx> {
    let equals = if a.equals.is_empty() {
        b.equals.clone()
    } else if b.equals.is_empty() || a.equals == b.equals {
        a.equals.clone()
    } else {
        return None;
    };
    let suggests = if a.suggests.is_empty() {
        b.suggests.clone()
    } else if b.suggests.is_empty() {
        a.suggests.clone()
    } else if Version::new(&a.suggests) < Version::new(&b.suggests) {
        b.suggests.clone()
    } else {
        a.suggests.clone()
    };
    Some(RequireEx { uid: a.uid.clone(), equals, suggests, index_of_first_dependee: a.index_of_first_dependee.min(b.index_of_first_dependee) })
}

/// RequireExSet is a `std::set` ordered by uid (QString `<`).
fn insert_sorted(set: &mut Vec<RequireEx>, r: RequireEx) {
    if set.iter().any(|x| x.uid == r.uid) {
        return;
    }
    let pos = set.partition_point(|x| x.uid.encode_utf16().lt(r.uid.encode_utf16()));
    set.insert(pos, r);
}

/// `gatherRequirementsFromComponents`
fn gather(components: &[Comp], out: &mut Vec<RequireEx>) -> bool {
    let mut ok = true;
    for (n, c) in components.iter().enumerate() {
        for r in &c.entry.cached_requires {
            let ex = RequireEx { uid: r.uid.clone(), equals: r.equals.clone(), suggests: r.suggests.clone(), index_of_first_dependee: n };
            match out.iter().position(|x| x.uid == r.uid) {
                Some(i) => match compose(&ex, &out[i]) {
                    Some(res) => {
                        out.remove(i);
                        insert_sorted(out, res);
                    }
                    None => ok = false,
                },
                None => insert_sorted(out, ex),
            }
        }
    }
    ok
}

pub struct Resolver<'a> {
    pub source: &'a dyn VersionSource,
}

impl Resolver<'_> {
    fn load_all(&self, comps: &mut [Comp]) -> Result<(), ResolveError> {
        let mut failed = Vec::new();
        for c in comps.iter_mut() {
            if !c.loaded {
                match self.source.load(&c.entry.uid, &c.entry.version) {
                    Some((file, custom)) => {
                        c.file = Some(file);
                        c.custom = custom;
                        c.loaded = true;
                    }
                    None => failed.push((c.entry.uid.clone(), c.entry.version.clone())),
                }
            }
            if c.loaded {
                c.update_cached_data();
            }
        }
        if failed.is_empty() { Ok(()) } else { Err(ResolveError::LoadFailed(failed)) }
    }

    /// Resolve `pack` in place (`ComponentUpdateTask` in Resolution mode).
    /// `check_only` mirrors launch-time checking: report instead of fixing.
    pub fn resolve(&self, pack: &mut PackProfileFile, check_only: bool) -> Result<(), ResolveError> {
        let mut comps: Vec<Comp> = pack.components.iter().map(|e| Comp { entry: e.clone(), file: None, custom: false, loaded: false }).collect();
        let result = self.resolve_inner(&mut comps, check_only);
        pack.components = comps.into_iter().map(|c| c.entry).collect();
        result
    }

    fn resolve_inner(&self, comps: &mut Vec<Comp>, check_only: bool) -> Result<(), ResolveError> {
        loop {
            self.load_all(comps)?;
            // performUpdateActions: no pending actions in this flow (they come from UI edits).
            let mut all: Vec<RequireEx>;
            loop {
                all = Vec::new();
                if !gather(comps, &mut all) {
                    return Err(ResolveError::ConflictingRequirements);
                }
                // getTrivialRemovals: dependency-only, volatile, no longer required.
                let to_remove: Vec<String> = comps
                    .iter()
                    .filter(|c| c.entry.dependency_only && c.entry.cached_volatile && !all.iter().any(|r| r.uid == c.entry.uid))
                    .map(|c| c.entry.uid.clone())
                    .collect();
                if to_remove.is_empty() {
                    break;
                }
                // PackProfile::remove refuses non-removable (important) components.
                let before = comps.len();
                comps.retain(|c| !(to_remove.contains(&c.entry.uid) && !c.entry.important));
                if comps.len() == before {
                    break;
                }
            }
            // getTrivialComponentChanges
            let mut to_add: Vec<RequireEx> = Vec::new();
            let mut to_change: Vec<RequireEx> = Vec::new();
            for req in &all {
                let existing = comps.iter().find(|c| c.entry.uid == req.uid);
                if req.equals.is_empty() {
                    if existing.is_none() {
                        insert_sorted(&mut to_add, req.clone());
                    }
                    continue;
                }
                match existing {
                    None => insert_sorted(&mut to_add, req.clone()),
                    Some(c) if c.entry.version != req.equals => {
                        if !c.custom && c.entry.dependency_only {
                            insert_sorted(&mut to_change, req.clone());
                        } else {
                            return Err(ResolveError::ConflictingDependencies);
                        }
                    }
                    Some(_) => {}
                }
            }
            if check_only {
                return if to_add.is_empty() && to_change.is_empty() { Ok(()) } else { Err(ResolveError::Unresolved) };
            }
            if to_add.is_empty() && to_change.is_empty() {
                return Ok(());
            }
            for add in &to_add {
                let version = if !add.equals.is_empty() {
                    add.equals.clone()
                } else if !add.suggests.is_empty() {
                    add.suggests.clone()
                } else {
                    match add.uid.as_str() {
                        "org.lwjgl" => "2.9.1".into(),
                        "org.lwjgl3" => "3.1.2".into(),
                        "net.fabricmc.intermediary" | "org.quiltmc.hashed" => {
                            comps.iter().find(|c| c.entry.uid == "net.minecraft").map(|c| c.entry.version.clone()).unwrap_or_default()
                        }
                        _ => String::new(),
                    }
                };
                if comps.iter().any(|c| c.entry.uid == add.uid) {
                    continue; // insertComponent ignores duplicates
                }
                let entry = ComponentEntry { uid: add.uid.clone(), version, dependency_only: true, ..Default::default() };
                let at = add.index_of_first_dependee.min(comps.len());
                comps.insert(at, Comp { entry, file: None, custom: false, loaded: false });
            }
            for change in &to_change {
                if let Some(c) = comps.iter_mut().find(|c| c.entry.uid == change.uid) {
                    // Component::setVersion: new version, metadata reloaded.
                    c.entry.version = change.equals.clone();
                    c.loaded = false;
                    c.file = None;
                }
            }
        }
    }
}

/// Version files from an instance's `patches/` and a meta cache directory.
pub struct DirSource {
    pub patches_dir: std::path::PathBuf,
    pub meta_root: std::path::PathBuf,
}

impl VersionSource for DirSource {
    fn load(&self, uid: &str, version: &str) -> Option<(VersionFile, bool)> {
        let patch = self.patches_dir.join(format!("{uid}.json"));
        if let Ok(bytes) = std::fs::read(&patch) {
            // loadComponent: a patch's uid is forced to the component's uid.
            let mut f = VersionFile::parse(&bytes, &patch.display().to_string(), false).ok()?;
            f.uid = uid.to_owned();
            return Some((f, true));
        }
        let meta = self.meta_root.join(uid).join(format!("{version}.json"));
        let bytes = std::fs::read(&meta).ok()?;
        VersionFile::parse(&bytes, &meta.display().to_string(), false).ok().map(|f| (f, false))
    }
}
