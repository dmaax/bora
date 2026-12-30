//! Finding and installing mods and resource packs for an instance, and
//! modpacks, from Modrinth or CurseForge (`ResourceDownloadDialog`'s pages).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use bora_modplatform::modrinth;

use crate::packs::Place;
pub use bora_modplatform::mrpack::{Created, Import, Imported};
pub use bora_modplatform::{Check, Item, Kind, Project, Provider, Update, Version};
use bora_modplatform::flame::Flame;
use bora_modplatform::{Modrinth, Plan, Target};

pub struct Catalog {
    data: PathBuf,
    instance: String,
    api: Modrinth,
    /// Without a key, only what needs no request works.
    flame: Flame,
    provider: Provider,
    target: Target,
    metadata: bool,
    dependencies: bool,
    /// `ModUpdateReleaseTypes`; empty = all.
    release_types: Vec<String>,
}

/// `TexturePackResourceModel::createSearchArguments`: texture packs are for
/// every Minecraft version up to `maximumTexturePackVersion` (1.6), whatever
/// the instance's version. Without the version list, any version (as Prism,
/// which "falls back to showing all entries").
async fn texture_pack_versions(data: &Path) -> Vec<String> {
    let Ok(list) = crate::create::versions(Some(data), crate::create::MINECRAFT).await else { return Vec::new() };
    let newest = bora_meta::version::Version::new("1.6");
    list.versions.iter().filter(|v| bora_meta::version::Version::new(&v.version) <= newest).map(|v| v.version.clone()).collect()
}

impl Catalog {
    /// For modpacks, `instance` is the one to update, or empty. Modrinth.
    pub fn open(dir: Option<&Path>, instance: &str, place: &Place) -> Result<Catalog> {
        Self::open_with(dir, instance, place, Provider::Modrinth)
    }

    /// [`Catalog::open`] for searching and installing from `provider`.
    pub fn open_with(dir: Option<&Path>, instance: &str, place: &Place, provider: Provider) -> Result<Catalog> {
        let kind = place.kind;
        let data = crate::open_data(dir)?;
        let target = if kind == Kind::Modpack {
            Target { kind, folder: data.path.join("instances"), minecraft: String::new(), loaders: Vec::new() }
        } else {
            Self::target(&data, instance, place)?
        };
        let client = bora_net::job::build_client(&crate::proxy_from(&data.global)).map_err(|e| anyhow::anyhow!("{e}"))?;
        let job = Arc::new(bora_net::NetJob::new(client, crate::job_config(&data.global)?, None));
        let flag = |id: &str| data.global.get(id).map(|v| v.to_bool());
        let release_types: Vec<String> = serde_json::from_str(&data.global.get("ModUpdateReleaseTypes")?.to_qstring()).unwrap_or_default();
        Ok(Catalog {
            flame: crate::flame::api(&data)?,
            provider,
            release_types: release_types.iter().map(|t| t.to_lowercase()).filter(|t| ["release", "beta", "alpha"].contains(&t.as_str())).collect(),
            api: Modrinth { job, base: modrinth::API.into(), token: data.global.get("ModrinthToken")?.to_qstring() },
            target,
            data: data.path,
            instance: instance.to_owned(),
            metadata: !flag("ModMetadataDisabled")?,
            dependencies: kind == Kind::Mod && !flag("ModDependenciesDisabled")?,
        })
    }

    fn target(data: &crate::Data, instance: &str, place: &Place) -> Result<Target> {
        let root = crate::find_instance(&data.path, &data.global, instance)?;
        let pack = bora_instance::pack::PackProfileFile::parse(&std::fs::read(root.join("mmc-pack.json")).context("reading mmc-pack.json")?)?;
        let enabled = || pack.components.iter().filter(|c| !c.disabled);
        let minecraft = enabled().find(|c| c.uid == "net.minecraft").context("the instance has no Minecraft version")?.version.clone();
        let loaders = bora_modplatform::supported_loaders(enabled().map(|c| c.uid.as_str()), &minecraft);
        if place.kind == Kind::Mod && loaders.is_empty() {
            bail!("Please install a mod loader first!");
        }
        let folder = place.folder(&root, &data.global)?;
        Ok(Target { kind: place.kind, folder, minecraft, loaders })
    }

    /// The versions to filter by; none = any. Shaders rarely list all the
    /// versions they work with.
    async fn minecraft(&self) -> Vec<String> {
        match self.target.kind {
            Kind::ShaderPack => Vec::new(),
            Kind::TexturePack => texture_pack_versions(&self.data).await,
            _ => Some(self.target.minecraft.clone()).filter(|m| !m.is_empty()).into_iter().collect(),
        }
    }

    /// The CurseForge API, or the "no key" error (`Application::SupportsFlame`).
    pub fn flame(&self) -> Result<&Flame> {
        Ok(Some(&self.flame).filter(|f| f.has_key()).ok_or(bora_modplatform::Error::NoFlameKey)?)
    }

    /// The one version CurseForge filters by (it takes no list); texture
    /// packs are for the instance's version (`FlameTexturePackModel`).
    fn flame_minecraft(&self) -> &str {
        match self.target.kind {
            Kind::ShaderPack => "",
            _ => &self.target.minecraft,
        }
    }

    /// A search; on Modrinth `#<id>` is the project with that id or slug
    /// (`ModpackListModel::performPaginatedSearch`, `ResourceModel::search`).
    pub async fn search(&self, query: &str, offset: usize) -> Result<Vec<Project>> {
        if self.provider == Provider::Flame {
            // The first of `getSortingMethods`, as the pages start with.
            let sort = bora_modplatform::flame::SORTING[0].0;
            return Ok(self.flame()?.search(self.target.kind, query, self.flame_minecraft(), &self.target.loaders, offset, sort).await?);
        }
        if let Some(id) = query.strip_prefix('#').map(str::trim).filter(|id| !id.is_empty()) {
            return Ok(if offset == 0 { vec![self.api.project(id).await?] } else { Vec::new() });
        }
        Ok(self.api.search_any(self.target.kind, query, &self.minecraft().await, &self.target.loaders, offset).await?)
    }

    /// Versions that fit the instance, newest first.
    pub async fn versions(&self, project: &str) -> Result<Vec<Version>> {
        if self.provider == Provider::Flame {
            return Ok(self.flame()?.versions(self.target.kind, project, self.flame_minecraft(), &self.target.loaders).await?);
        }
        Ok(self.api.versions_any(self.target.kind, project, &self.minecraft().await, &self.target.loaders).await?)
    }

    /// CurseForge's modpack: downloaded and resolved, to be finished with
    /// [`Catalog::finish_flame`] once the dialogs are answered.
    pub async fn prepare_flame(&self, project: &Project, version: &Version) -> Result<crate::flame::Plan> {
        crate::flame::Client::open(Some(&self.data))?.prepare(project, version).await
    }

    /// Installs a resolved CurseForge pack (from the page or a file).
    pub async fn finish_flame(&self, plan: crate::flame::Plan, request: &crate::flame::Request, mut answers: crate::flame::Answers, progress: &dyn Fn(usize, usize)) -> Result<Created> {
        answers.metadata = self.metadata;
        crate::flame::Client::open(Some(&self.data))?.install(plan, request, &answers, progress).await
    }

    /// Updates the instance to a resolved version of its CurseForge pack.
    pub async fn update_flame(&self, plan: crate::flame::Plan, mut answers: crate::flame::Answers, progress: &dyn Fn(usize, usize)) -> Result<()> {
        answers.metadata = self.metadata;
        crate::flame::Client::open(Some(&self.data))?.update(&self.instance, plan, &answers, progress).await
    }

    /// Creates an instance from a modpack. `progress` gets finished and total files.
    pub async fn install_pack(&self, project: &Project, version: &Version, progress: &dyn Fn(usize, usize)) -> Result<Created> {
        Ok(bora_modplatform::mrpack::install(&self.api, &self.data, project, version, self.metadata, progress).await?)
    }

    /// Creates an instance from an `.mrpack` file.
    pub async fn import_pack(&self, request: &Import, progress: &dyn Fn(usize, usize)) -> Result<Imported> {
        Ok(bora_modplatform::mrpack::import(&self.api, &self.data, request, self.metadata, progress).await?)
    }

    /// Creates an instance from a file, a folder or a URL: a Prism/MultiMC
    /// instance or a Modrinth pack (`InstanceImportTask`).
    pub async fn import(&self, request: &crate::import::Request, progress: &dyn Fn(usize, usize)) -> Result<Imported> {
        crate::import::import(&self.api, &self.data, self.metadata, request, progress).await
    }

    fn instance_root(&self) -> Result<PathBuf> {
        crate::find_instance(&self.data, &crate::open_data(Some(&self.data))?.global, &self.instance)
    }

    /// The instance's modpack, its versions (newest first) and the installed
    /// one's id; a CurseForge pack's project says so in `provider`.
    pub async fn managed_pack(&self) -> Result<(Project, Vec<Version>, String)> {
        let pack = bora_instance::managed::read(&self.instance_root()?)?;
        if pack.as_ref().is_some_and(|p| p.kind == "flame") {
            return crate::flame::Client::open(Some(&self.data))?.managed_pack(&self.instance).await;
        }
        let pack = pack.filter(|p| p.kind == "modrinth").context("the instance does not come from a Modrinth or CurseForge modpack")?;
        Ok((self.api.project(&pack.id).await?, self.versions(&pack.id).await?, pack.version_id))
    }

    pub async fn update_pack(&self, version: &Version, progress: &dyn Fn(usize, usize)) -> Result<()> {
        let root = self.instance_root()?;
        bora_modplatform::packupdate::update(&self.api, &self.data, &root, &crate::game_root(&root), version, self.metadata, progress).await?;
        crate::java::forget_automatic(&root, &mut crate::open_data(Some(&self.data))?.global)
    }

    pub async fn updates(&self) -> Result<Check> {
        if !self.metadata {
            bail!("Updates are unavailable when metadata is disabled!");
        }
        Ok(self.target.check_with(&self.api, self.flame().ok(), &self.release_types).await?)
    }

    /// Installs the items and their missing dependencies; returns what was installed.
    pub async fn install(&self, items: Vec<Item>) -> Result<Vec<String>> {
        let mut plan = Plan::default();
        for item in items {
            let one = match item.project.provider {
                Provider::Flame => self.target.plan(self.flame()?, item.project, item.version, self.dependencies).await?,
                Provider::Modrinth => self.target.plan(&self.api, item.project, item.version, self.dependencies).await?,
            };
            for item in one.items {
                if !plan.items.iter().any(|i| i.project.id == item.project.id) {
                    plan.items.push(item);
                }
            }
            plan.missing.extend(one.missing);
        }
        plan.missing.sort();
        plan.missing.dedup();
        let done = self.target.install(&self.api.job, &plan.items, self.metadata).await;
        let mut problems: Vec<String> = done.failed.iter().map(|(name, e)| format!("{name}: {e}")).collect();
        problems.extend(plan.missing.iter().map(|name| format!("{name} is required but has no compatible version")));
        if !problems.is_empty() {
            let installed = if done.names.is_empty() { "nothing".into() } else { done.names.join(", ") };
            bail!("{} (installed: {installed})", problems.join("; "));
        }
        Ok(done.names)
    }
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn texture_packs_are_for_versions_up_to_1_6() {
        let dir = tempfile::tempdir().unwrap();
        // Nothing listens here: the version list of the last time is used.
        std::fs::write(dir.path().join("prismlauncher.cfg"), "[General]\nConfigVersion=1.3\nMetaURLOverride=http://127.0.0.1:9/\nNetworkRetryLimit=0\n").unwrap();
        assert!(super::texture_pack_versions(dir.path()).await.is_empty(), "no list: any version");
        let meta = dir.path().join("meta/net.minecraft");
        std::fs::create_dir_all(&meta).unwrap();
        let versions = ["1.7.2", "13w16a", "1.6.1", "1.6", "1.5.2", "b1.7.3", "rd-132211"];
        let entries: Vec<String> = versions.iter().map(|v| format!(r#"{{"version":"{v}","releaseTime":"2013-01-01T00:00:00+00:00"}}"#)).collect();
        let list = format!(r#"{{"formatVersion":1,"uid":"net.minecraft","versions":[{}]}}"#, entries.join(","));
        std::fs::write(meta.join("index.json"), &list).unwrap();
        let sha = bora_net::checksum::digest_hex(bora_net::Algorithm::Sha256, list.as_bytes());
        std::fs::write(dir.path().join("meta/index.json"), format!(r#"{{"formatVersion":1,"packages":[{{"uid":"net.minecraft","sha256":"{sha}"}}]}}"#)).unwrap();
        // `Version`'s ordering puts the letters of "b1.7.3" and "rd-132211" after
        // the digits of "1.6", so Prism leaves the betas and alphas out too.
        assert_eq!(super::texture_pack_versions(dir.path()).await, ["1.6", "1.5.2"]);
    }
}
