//! Creating an instance from a Minecraft version and a mod loader:
//! `ui/pages/modplatform/CustomPage.cpp`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Result, anyhow, ensure};
use rl_gamefiles::meta_files::{DEFAULT_META_URL, MetaFiles, NetMode};
use rl_instance::create::{Staging, VanillaCreate};
pub use rl_meta::index::{VersionEntry, VersionList};
use rl_meta::version::Version;
use tokio::sync::Mutex;

pub const MINECRAFT: &str = "net.minecraft";

/// Component and name.
pub const LOADERS: [(&str, &str); 5] = [
    ("net.neoforged", "NeoForge"),
    ("net.minecraftforge", "Forge"),
    ("net.fabricmc.fabric-loader", "Fabric"),
    ("org.quiltmc.quilt-loader", "Quilt"),
    ("com.mumfrey.liteloader", "LiteLoader"),
];

/// All versions of a component, newest first. Without a connection, those of the last time.
pub async fn versions(dir: Option<&Path>, uid: &str) -> Result<VersionList> {
    let data = crate::open_data(dir)?;
    let client = rl_net::job::build_client(&crate::proxy_from(&data.global)).map_err(|e| anyhow!("{e}"))?;
    let cache = Arc::new(Mutex::new(rl_net::MetaCache::with_prism_bases(&data.path)));
    // Not saved: a launch may be writing it.
    cache.lock().await.load();
    let job = Arc::new(rl_net::NetJob::new(client, crate::job_config(&data.global)?, Some(cache.clone())));
    let url = Some(data.global.get("MetaURLOverride")?.to_qstring()).filter(|s| !s.is_empty()).unwrap_or_else(|| DEFAULT_META_URL.to_owned());
    let meta = MetaFiles::new(&url, data.path.join("meta"), job, cache);
    match meta.load_list(uid, NetMode::Online).await {
        Ok(list) => Ok(list),
        Err(e) => meta.load_list(uid, NetMode::Offline).await.map_err(|_| e.into()),
    }
}

/// `CustomPage::loaderFilterChanged`: the versions of a loader for this Minecraft.
pub fn compatible<'a>(loader: &'a VersionList, minecraft: &str) -> Vec<&'a VersionEntry> {
    // Fabric and Quilt do not say which versions they support.
    let any = ["net.fabricmc.fabric-loader", "org.quiltmc.quilt-loader"].contains(&loader.uid.as_str());
    let parent = if any { "" } else { minecraft };
    if any && Version::new(minecraft) < Version::new("1.14") {
        return Vec::new();
    }
    let requires = |v: &VersionEntry| v.requires.iter().find(|r| r.uid == MINECRAFT).map(|r| r.equals.clone()).unwrap_or_default();
    loader.versions.iter().filter(|v| requires(v) == parent).collect()
}

/// Returns the folder of the new instance.
pub fn create(dir: Option<&Path>, name: &str, group: &str, minecraft: &str, loader: Option<(&str, &str)>) -> Result<PathBuf> {
    let (name, group) = (name.trim(), group.trim());
    ensure!(!name.is_empty(), "the instance needs a name");
    let staging = Staging::new(&crate::open_data(dir)?.path)?;
    let id = staging.free_id(name);
    let create = VanillaCreate {
        minecraft_version: minecraft.to_owned(),
        loader: loader.map(|(uid, version)| (uid.to_owned(), version.to_owned())),
        name: name.to_owned(),
        icon_key: "default".into(),
        group: Some(group.to_owned()).filter(|g| !g.is_empty()),
        managed: None,
    };
    Ok(staging.commit(&id, &create)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(uid: &str, versions: &str) -> VersionList {
        VersionList::parse(format!(r#"{{"formatVersion":1,"uid":"{uid}","versions":[{versions}]}}"#).as_bytes()).unwrap()
    }

    #[test]
    fn loader_versions_fit_minecraft() {
        let names = |l: &VersionList, mc: &str| compatible(l, mc).iter().map(|v| v.version.clone()).collect::<Vec<_>>();
        let entry = |v: &str, requires: &str| format!(r#"{{"version":"{v}","releaseTime":"2024-01-01T00:00:00+00:00","requires":[{requires}]}}"#);
        let forge = list("net.minecraftforge", &[entry("54", r#"{"uid":"net.minecraft","equals":"1.21.4"}"#), entry("47", r#"{"uid":"net.minecraft","equals":"1.20.1"}"#)].join(","));
        assert_eq!(names(&forge, "1.20.1"), ["47"]);
        assert!(names(&forge, "1.20").is_empty());
        let fabric = list("net.fabricmc.fabric-loader", &entry("0.16", r#"{"uid":"net.fabricmc.intermediary"}"#));
        assert_eq!(names(&fabric, "1.21.4"), ["0.16"]);
        assert_eq!(names(&fabric, "24w14a"), ["0.16"]);
        assert!(names(&fabric, "1.12.2").is_empty());
    }

    #[test]
    fn names_may_repeat() {
        let dir = tempfile::tempdir().unwrap();
        let new = || create(Some(dir.path()), " 1.21.4 Fabric ", "", "1.21.4", Some((LOADERS[2].0, "0.16.10")));
        let folder = |p: PathBuf| p.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!([folder(new().unwrap()), folder(new().unwrap())], ["1.21.4 Fabric", "1.21.4 Fabric(1)"]);
        assert!(create(Some(dir.path()), " ", "", "1.21.4", None).is_err());
    }
}
