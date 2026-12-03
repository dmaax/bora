//! Finding and installing mods and resource packs for an instance.

use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use rl_modplatform::modrinth;
pub use rl_modplatform::{Kind, Project, Version};
use rl_modplatform::{Modrinth, Target};

pub struct Catalog {
    api: Modrinth,
    target: Target,
    metadata: bool,
    dependencies: bool,
}

impl Catalog {
    pub fn open(dir: Option<&Path>, instance: &str, kind: Kind) -> Result<Catalog> {
        let data = crate::open_data(dir)?;
        let root = crate::find_instance(&data.path, &data.global, instance)?;
        let pack = rl_instance::pack::PackProfileFile::parse(&std::fs::read(root.join("mmc-pack.json")).context("reading mmc-pack.json")?)?;
        let enabled = || pack.components.iter().filter(|c| !c.disabled);
        let minecraft = enabled().find(|c| c.uid == "net.minecraft").context("the instance has no Minecraft version")?.version.clone();
        let loaders = rl_modplatform::supported_loaders(enabled().map(|c| c.uid.as_str()), &minecraft);
        if kind == Kind::Mod && loaders.is_empty() {
            bail!("Please install a mod loader first!");
        }
        let folder = crate::game_root(&root).join(match kind {
            Kind::Mod => "mods",
            Kind::ResourcePack => "resourcepacks",
        });
        let client = rl_net::job::build_client(&crate::proxy_from(&data.global)).map_err(|e| anyhow::anyhow!("{e}"))?;
        let job = Arc::new(rl_net::NetJob::new(client, crate::job_config(&data.global)?, None));
        let flag = |id: &str| data.global.get(id).map(|v| v.to_bool());
        Ok(Catalog {
            api: Modrinth { job, base: modrinth::API.into(), token: data.global.get("ModrinthToken")?.to_qstring() },
            target: Target { kind, folder, minecraft, loaders },
            metadata: !flag("ModMetadataDisabled")?,
            dependencies: kind == Kind::Mod && !flag("ModDependenciesDisabled")?,
        })
    }

    pub async fn search(&self, query: &str, offset: usize) -> Result<Vec<Project>> {
        Ok(self.api.search(self.target.kind, query, &self.target.minecraft, &self.target.loaders, offset).await?)
    }

    /// Versions that fit the instance, newest first.
    pub async fn versions(&self, project: &str) -> Result<Vec<Version>> {
        Ok(self.api.versions(self.target.kind, project, &self.target.minecraft, &self.target.loaders).await?)
    }

    /// Installs the version and its missing dependencies; returns what was installed.
    pub async fn install(&self, project: Project, version: Version) -> Result<Vec<String>> {
        let plan = self.target.plan(&self.api, project, version, self.dependencies).await?;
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
