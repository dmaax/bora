//! What a game update must fetch (`LibrariesTask`, `LegacyFMLLibrariesTask`,
//! `AssetUpdateTask` decisions), computed without touching the network.

use std::path::{Path, PathBuf};

use bora_meta::library::{Library, PlannedDownload};
use bora_meta::{LaunchProfile, RuntimeContext};

use crate::fmllibs::{self, FmlLib};

/// A library to fetch into the shared `libraries/` cache base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryDownload {
    /// Relative to the `libraries` cache base.
    pub storage: String,
    pub url: String,
    /// Empty when the metadata has no checksum.
    pub sha1: String,
    pub always_stale: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LibraryPlan {
    pub downloads: Vec<LibraryDownload>,
    /// `hint: local` libraries / jar mods whose file is missing (fatal in Prism).
    pub missing_local: Vec<String>,
}

fn collect(pool: &[&Library], ctx: &RuntimeContext, local_dir: &Path, plan: &mut LibraryPlan, missing: &mut Vec<String>) {
    for lib in pool {
        for d in lib.planned_downloads(ctx, Some(local_dir)) {
            match d {
                PlannedDownload::Remote { storage, url, sha1, always_stale } => plan.downloads.push(LibraryDownload { storage, url, sha1, always_stale }),
                PlannedDownload::Local { file_name, exists } => {
                    if !exists {
                        missing.push(local_dir.join(file_name).display().to_string());
                    }
                }
            }
        }
    }
}

/// `LibrariesTask::executeTask`: libraries, native libraries, maven files, agents
/// and the main jar (local files looked up in the instance `libraries/`), then jar
/// mods (local files looked up in `jarmods/`).
pub fn plan_libraries(profile: &LaunchProfile, ctx: &RuntimeContext, instance_root: &Path) -> LibraryPlan {
    let mut plan = LibraryPlan::default();
    let mut pool: Vec<&Library> = Vec::new();
    pool.extend(profile.libraries.iter());
    pool.extend(profile.native_libraries.iter());
    pool.extend(profile.maven_files.iter());
    pool.extend(profile.agents.iter().map(|a| &a.library));
    pool.extend(profile.main_jar.iter());
    let mut missing_libs = Vec::new();
    collect(&pool, ctx, &instance_root.join("libraries"), &mut plan, &mut missing_libs);
    let jar_mods: Vec<&Library> = profile.jar_mods.iter().collect();
    let mut missing_jarmods = Vec::new();
    collect(&jar_mods, ctx, &instance_root.join("jarmods"), &mut plan, &mut missing_jarmods);
    plan.missing_local = missing_libs.into_iter().chain(missing_jarmods).collect();
    plan
}

/// `LegacyFMLLibrariesTask`: needed only with the `legacyFML` trait, a mapped
/// Minecraft version and a Forge component; files already in `<game>/lib` skipped.
pub fn plan_fml_libs(profile: &LaunchProfile, minecraft_version: &str, has_forge: bool, game_root: &Path, exists: impl Fn(&Path) -> bool) -> Vec<FmlLib> {
    if !profile.has_trait("legacyFML") || !has_forge {
        return Vec::new();
    }
    let Some(libs) = fmllibs::for_minecraft(minecraft_version) else { return Vec::new() };
    libs.iter().filter(|l| !exists(&game_root.join("lib").join(l.filename))).copied().collect()
}

/// The asset index to fetch: `assets/indexes/<id>.json` with the index's SHA-1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetIndexDownload {
    pub id: String,
    pub url: String,
    pub sha1: String,
    pub path: PathBuf,
}

/// `AssetUpdateTask::executeTask`: always refetched (entry forced stale).
pub fn plan_asset_index(profile: &LaunchProfile, data_root: &Path) -> Option<AssetIndexDownload> {
    let a = profile.minecraft_assets();
    let dl = a.download.as_ref()?;
    Some(AssetIndexDownload { id: a.id.clone(), url: dl.url.clone(), sha1: dl.sha1.clone(), path: data_root.join("assets/indexes").join(format!("{}.json", a.id)) })
}
