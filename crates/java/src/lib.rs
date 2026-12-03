//! Java installations:
//!
//! * [`find`] — where Java may be installed (`java/JavaUtils.cpp`).
//! * [`install`] — installing the Java a Minecraft version needs (`java/download/*`).

pub mod find;
pub mod install;

use std::path::{Component, Path, PathBuf};

/// The executable of the Java installed as `name` in the launcher's Java
/// folder, whether it exists or not. `None` = not a folder name.
pub fn managed(java_dir: &Path, name: &str) -> Option<PathBuf> {
    let mut parts = Path::new(name).components();
    let plain = matches!((parts.next(), parts.next()), (Some(Component::Normal(_)), None)) && !name.starts_with('.');
    plain.then(|| java_dir.join(name).join("bin/java"))
}
