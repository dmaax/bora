//! Data of another launcher (Prism, PolyMC, MultiMC) on this machine:
//! `rl_migration` with the real environment and our own data locations.

use std::path::{Path, PathBuf};

use anyhow::Result;
pub use rl_migration::{InstancePreview, Install, Launcher, Location, Preview};

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default())
}

/// Our persistent data dir, which can name another one (`rl_paths::LOCATION_FILE`).
pub fn own_dir() -> PathBuf {
    rl_paths::persistent_data_path(rl_paths::Os::current(), crate::NAME, &|k| std::env::var(k).ok(), &home())
}

/// Where backups of other launchers' files go (MIG-04).
pub fn backups_dir() -> PathBuf {
    own_dir().join("backups")
}

/// The installs on this machine and in the `chosen` folders, except `current` (our data dir).
pub fn detect(chosen: &[PathBuf], current: &Path) -> Vec<Install> {
    let (env, home) = (|k: &str| std::env::var(k).ok(), home());
    rl_migration::detect(&rl_migration::Roots { os: rl_paths::Os::current(), env: &env, home: &home }, chosen, current)
}

pub fn preview(install: &Install) -> Preview {
    rl_migration::preview(install)
}

/// Copies the install's data into `target`; returns the files copied.
pub fn migrate(install: &Install, target: &Path, progress: &mut dyn FnMut(usize, usize)) -> Result<usize> {
    Ok(rl_migration::migrate(install, target, progress)?)
}

/// Backs up and opens the install in place from the next start; returns the backup.
pub fn open_in_place(install: &Install) -> Result<PathBuf> {
    Ok(rl_migration::open_in_place(install, &own_dir(), &backups_dir())?)
}

pub fn opened_in_place() -> Option<PathBuf> {
    rl_migration::opened_in_place(&own_dir())
}

pub fn close_in_place() -> Result<()> {
    Ok(rl_migration::close_in_place(&own_dir())?)
}
