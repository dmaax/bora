//! Game file update, ported from Prism Launcher 12.0.0:
//! `minecraft/update/{FoldersTask, LibrariesTask, LegacyFMLLibrariesTask,
//! AssetUpdateTask}`, `minecraft/AssetsUtils`, `minecraft/VersionFilterData`
//! (FML libs) and `meta/BaseEntity` (meta file loading).
//!
//! [`plan`] is pure (what must be fetched and where); [`run`] executes a plan
//! with `bora-net`.

pub mod assets;
pub mod fmllibs;
pub mod meta_files;
pub mod plan;
pub mod run;
