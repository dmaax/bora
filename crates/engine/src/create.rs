//! Choosing the Minecraft version and mod loader of a new instance
//! (`ui/pages/modplatform/CustomPage.cpp`) or an existing one
//! (`ui/pages/instance/VersionPage.cpp`, `ui/dialogs/InstallLoaderDialog.cpp`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, ensure};
use bora_gamefiles::meta_files::{DEFAULT_META_URL, MetaFiles, NetMode};
use bora_instance::create::{Staging, VanillaCreate};
use bora_instance::pack::{ComponentEntry, PackProfileFile};
pub use bora_meta::index::{VersionEntry, VersionList};
use bora_meta::version::Version;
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

const LITELOADER: &str = LOADERS[4].0;

pub(crate) async fn meta_files(data: &crate::Data) -> Result<MetaFiles> {
    let client = bora_net::job::build_client(&crate::proxy_from(&data.global)).map_err(|e| anyhow!("{e}"))?;
    let cache = Arc::new(Mutex::new(bora_net::MetaCache::with_prism_bases(&data.path)));
    // Not saved: a launch may be writing it.
    cache.lock().await.load();
    let job = Arc::new(bora_net::NetJob::new(client, crate::job_config(&data.global)?, Some(cache.clone())));
    let url = Some(data.global.get("MetaURLOverride")?.to_qstring()).filter(|s| !s.is_empty()).unwrap_or_else(|| DEFAULT_META_URL.to_owned());
    Ok(MetaFiles::new(&url, data.path.join("meta"), job, cache))
}

/// All versions of a component, newest first. Without a connection, those of the last time.
pub async fn versions(dir: Option<&Path>, uid: &str) -> Result<VersionList> {
    let meta = meta_files(&crate::open_data(dir)?).await?;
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

fn read_pack(root: &Path) -> Result<PackProfileFile> {
    Ok(PackProfileFile::parse(&std::fs::read(root.join("mmc-pack.json")).context("reading mmc-pack.json")?)?)
}

/// The Minecraft version of an instance, and its loader's component and version.
pub fn current(dir: Option<&Path>, instance: &str) -> Result<(String, Option<(&'static str, String)>)> {
    let data = crate::open_data(dir)?;
    let pack = read_pack(&crate::find_instance(&data.path, &data.global, instance)?)?;
    let version = |uid: &str| pack.components.iter().find(|c| c.uid == uid && !c.disabled).map(|c| c.version.clone());
    let loader = LOADERS.iter().find_map(|(uid, _)| Some((*uid, version(uid)?)));
    Ok((version(MINECRAFT).context("the instance has no Minecraft version")?, loader))
}

/// Replaces the version and loader. What the user added stays.
fn replace(pack: &mut PackProfileFile, minecraft: &str, loader: Option<(&str, &str)>) {
    let moved = pack.components.iter().all(|c| c.uid != MINECRAFT || c.version != minecraft);
    let wanted = loader.map(|l| l.0);
    pack.components.retain(|c| match c.uid.as_str() {
        MINECRAFT => true,
        // These follow from the others.
        "net.fabricmc.intermediary" | "org.quiltmc.hashed" => false,
        "org.lwjgl" | "org.lwjgl3" => !moved,
        // It also works next to Forge.
        LITELOADER => wanted == Some(LITELOADER) || (wanted.is_some() && !moved),
        uid if LOADERS.iter().any(|l| l.0 == uid) => wanted == Some(uid),
        _ => !(moved && c.dependency_only),
    });
    let mut set = |uid: &str, version: &str, important: bool, at: usize| {
        let at = pack.components.iter().position(|c| c.uid == uid).unwrap_or_else(|| {
            let at = at.min(pack.components.len());
            pack.components.insert(at, ComponentEntry { uid: uid.to_owned(), ..Default::default() });
            at
        });
        let c = &mut pack.components[at];
        (c.version, c.important, c.disabled, c.dependency_only) = (version.to_owned(), important, false, false);
        at
    };
    let at = set(MINECRAFT, minecraft, true, 0);
    if let Some((uid, version)) = loader {
        set(uid, version, false, at + 1);
    }
}

/// Changes an instance's version and loader. Nothing is changed if they do not fit together.
pub async fn change(dir: Option<&Path>, instance: &str, minecraft: &str, loader: Option<(&str, &str)>) -> Result<()> {
    let mut data = crate::open_data(dir)?;
    let root = crate::find_instance(&data.path, &data.global, instance)?;
    let meta = meta_files(&data).await?;
    let old = read_pack(&root)?;
    let mut pack = old.clone();
    replace(&mut pack, minecraft, loader);

    // `Component::revert`: a customised component would hide its new version. Kept as a backup.
    let patches = root.join("patches");
    let version = |pack: &PackProfileFile, uid: &str| pack.components.iter().find(|c| c.uid == uid).map(|c| c.version.clone());
    let mut aside = Vec::new();
    for uid in std::iter::once(MINECRAFT).chain(LOADERS.map(|l| l.0)) {
        let patch = patches.join(format!("{uid}.json"));
        if version(&old, uid) != version(&pack, uid) && patch.exists() {
            let backup = (1..).map(|n| patches.join(format!("{uid}.json.old{n}"))).find(|p| !p.exists()).context("too many backups")?;
            aside.push((patch, backup));
        }
    }
    let result = async {
        for (patch, backup) in &aside {
            std::fs::rename(patch, backup)?;
        }
        let mut resolved = pack.clone();
        if let Err(e) = crate::resolve_components(&mut resolved, &patches, &data.path, &meta, NetMode::Online).await {
            // Without a connection, what is already here may be enough.
            resolved = pack;
            crate::resolve_components(&mut resolved, &patches, &data.path, &meta, NetMode::Offline).await.map_err(|_| e)?;
        }
        bora_config::fsx::atomic_write(&root.join("mmc-pack.json"), &resolved.to_bytes())?;
        anyhow::Ok(())
    }
    .await;
    if result.is_err() {
        for (patch, backup) in aside.iter().filter(|(_, backup)| backup.exists()) {
            std::fs::rename(backup, patch)?;
        }
        return result;
    }
    if version(&old, MINECRAFT).as_deref() != Some(minecraft) {
        crate::java::forget_automatic(&root, &mut data.global)?;
    }
    Ok(())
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
    fn replacing_keeps_what_the_user_added() {
        let after = |minecraft: &str, loader: Option<(&str, &str)>, pack: &str| {
            let components: Vec<_> = pack
                .split(' ')
                .map(|c| {
                    let (uid, version) = c.trim_start_matches('~').split_once('@').unwrap();
                    format!(r#"{{"uid":"{uid}","version":"{version}","dependencyOnly":{}}}"#, c.starts_with('~'))
                })
                .collect();
            let mut pack = PackProfileFile::parse(format!(r#"{{"formatVersion":1,"components":[{}]}}"#, components.join(",")).as_bytes()).unwrap();
            replace(&mut pack, minecraft, loader);
            pack.components.iter().map(|c| format!("{}@{}", c.uid, c.version)).collect::<Vec<_>>().join(" ")
        };
        let fabric = "~org.lwjgl3@3.3.3 net.minecraft@1.21.4 ~net.fabricmc.intermediary@1.21.4 net.fabricmc.fabric-loader@0.16 custom@1";
        let (forge, loader) = (LOADERS[1].0, LOADERS[2].0);
        assert_eq!(after("1.21.5", Some((loader, "0.17")), fabric), "net.minecraft@1.21.5 net.fabricmc.fabric-loader@0.17 custom@1");
        assert_eq!(after("1.21.4", Some((forge, "54")), fabric), "org.lwjgl3@3.3.3 net.minecraft@1.21.4 net.minecraftforge@54 custom@1");
        assert_eq!(after("1.21.4", None, fabric), "org.lwjgl3@3.3.3 net.minecraft@1.21.4 custom@1");
        let both = "net.minecraft@1.12.2 net.minecraftforge@14 com.mumfrey.liteloader@1.12.2";
        assert_eq!(after("1.12.2", Some((forge, "15")), both), "net.minecraft@1.12.2 net.minecraftforge@15 com.mumfrey.liteloader@1.12.2");
        assert_eq!(after("1.10.2", Some((forge, "12")), both), "net.minecraft@1.10.2 net.minecraftforge@12");
    }

    #[tokio::test]
    async fn a_failed_change_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        // Nothing listens here.
        std::fs::write(dir.path().join("prismlauncher.cfg"), "[General]\nConfigVersion=1.3\nMetaURLOverride=http://127.0.0.1:9/\nNetworkRetryLimit=0\n").unwrap();
        let root = create(Some(dir.path()), "a", "", "1.21.4", Some((LOADERS[2].0, "0.16"))).unwrap();
        std::fs::create_dir(root.join("patches")).unwrap();
        let patch = root.join("patches/net.minecraft.json");
        std::fs::write(&patch, "{}").unwrap();
        let before = std::fs::read(root.join("mmc-pack.json")).unwrap();
        assert_eq!(current(Some(dir.path()), "a").unwrap(), ("1.21.4".to_owned(), Some((LOADERS[2].0, "0.16".to_owned()))));
        assert!(change(Some(dir.path()), "a", "1.21.5", None).await.is_err());
        assert_eq!(std::fs::read(root.join("mmc-pack.json")).unwrap(), before);
        assert!(patch.exists());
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
