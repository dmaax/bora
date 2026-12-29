//! Building an instance's `LaunchProfile` from `mmc-pack.json` (PackProfile /
//! Component): each enabled component, in file order, applies either its custom
//! patch (`patches/<uid>.json`) or the meta version file
//! (`<data>/meta/<uid>/<version>.json`).

use std::path::{Path, PathBuf};

use bora_instance::pack::PackProfileFile;

use crate::profile::LaunchProfile;
use crate::runtime::RuntimeContext;
use crate::version_file::VersionFile;
use crate::ProblemSeverity;

#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
    #[error("reading {path}: {source}")]
    Io { path: PathBuf, source: std::io::Error },
    #[error(transparent)]
    Pack(#[from] bora_instance::pack::PackError),
    #[error(transparent)]
    Json(#[from] crate::json::JsonError),
}

/// Where a component's version file came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Patch(PathBuf),
    Meta(PathBuf),
    Missing,
}

#[derive(Debug)]
pub struct ResolvedComponent {
    pub uid: String,
    pub version: String,
    pub source: Source,
    pub file: Option<VersionFile>,
}

pub struct InstanceProfile {
    pub profile: LaunchProfile,
    pub components: Vec<ResolvedComponent>,
}

fn read(path: &Path) -> Result<Vec<u8>, ProfileError> {
    std::fs::read(path).map_err(|source| ProfileError::Io { path: path.to_owned(), source })
}

/// `meta_root` is normally `<data>/meta`.
pub fn build(instance_dir: &Path, meta_root: &Path, ctx: &RuntimeContext) -> Result<InstanceProfile, ProfileError> {
    let pack = PackProfileFile::parse(&read(&instance_dir.join("mmc-pack.json"))?)?;
    let mut profile = LaunchProfile::default();
    let mut components = Vec::new();
    for c in &pack.components {
        let patch = instance_dir.join("patches").join(format!("{}.json", c.uid));
        let meta = meta_root.join(&c.uid).join(format!("{}.json", c.version));
        let (source, file) = if patch.exists() {
            let f = VersionFile::parse(&read(&patch)?, &patch.display().to_string(), true)?;
            (Source::Patch(patch), Some(f))
        } else if meta.exists() {
            let f = VersionFile::parse(&read(&meta)?, &meta.display().to_string(), false)?;
            (Source::Meta(meta), Some(f))
        } else {
            (Source::Missing, None)
        };
        if !c.disabled {
            match &file {
                Some(f) => f.apply_to(&mut profile, ctx),
                None => profile.apply_problem_severity(ProblemSeverity::Error),
            }
        }
        components.push(ResolvedComponent { uid: c.uid.clone(), version: c.version.clone(), source, file });
    }
    Ok(InstanceProfile { profile, components })
}
