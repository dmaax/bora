//! CurseForge over `bora_modplatform::flame`: the key (`Application::getFlameAPIKey`,
//! `FlameKeyOverride` / `CFKeyOverride`, else one built in with
//! `BORA_CURSEFORGE_KEY`; never Prism's, D-007/D-049), the modpack page
//! (`ui/pages/modplatform/flame/FlamePage.cpp`), installing and updating
//! packs (`FlameCreationTask`, `getVersionForLoader`, the memory of
//! `recommendedRam`, `jarmods`) and the managed pack page
//! (`ui/pages/instance/ManagedPackPage.cpp`, `FlameManagedPackPage`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, anyhow};
use bora_config::{Flavor, InstanceSettings, SettingsFile};
use bora_modplatform::flame::{self, Flame};
use bora_modplatform::modrinth::{self, Modrinth};
use bora_modplatform::mrpack::Created;

pub use bora_modplatform::flame::pack::{Answers, Entry, Origin, Plan, Request};
pub use bora_modplatform::flame::{SORTING, latest, meta_url};
pub use bora_modplatform::{Kind, Project, Version};

/// The key built into this binary, if any (`BuildConfig.FLAME_API_KEY`).
pub const BUILT_IN_KEY: Option<&str> = option_env!("BORA_CURSEFORGE_KEY");

/// Another API server, for tests (D-049a); not a setting.
pub const BASE_ENV: &str = "BORA_CURSEFORGE_API";

/// `Application::getFlameAPIKey`: the override, else the built-in key.
pub fn api_key(global: &bora_config::GlobalSettings) -> Result<String> {
    let key = global.get("FlameKeyOverride")?.to_qstring();
    let key = key.trim();
    Ok(if key.is_empty() { BUILT_IN_KEY.unwrap_or_default().trim().to_owned() } else { key.to_owned() })
}

/// `Application::SupportsFlame`
pub fn available(dir: Option<&Path>) -> bool {
    crate::open_data(dir).and_then(|d| api_key(&d.global)).is_ok_and(|k| !k.is_empty())
}

fn base() -> String {
    std::env::var(BASE_ENV).ok().filter(|b| !b.trim().is_empty()).unwrap_or_else(|| flame::API.to_owned())
}

/// The API for the data folder. Without a key its requests fail with the
/// "no key" message; a pack whose files are all in it needs none (as in
/// Prism, whose `FileResolvingTask` asks nothing then).
pub(crate) fn api(data: &crate::Data) -> Result<Flame> {
    let client = bora_net::job::build_client(&crate::proxy_from(&data.global)).map_err(|e| anyhow!("{e}"))?;
    let job = Arc::new(bora_net::NetJob::new(client, crate::job_config(&data.global)?, None));
    Ok(Flame::new(job, &base(), &api_key(&data.global)?))
}

pub struct Client {
    data: PathBuf,
    api: Flame,
    /// Modrinth, when `FallbackMRBlockedMods` is on.
    fallback: Option<Modrinth>,
}

impl Client {
    pub fn open(dir: Option<&Path>) -> Result<Client> {
        let data = crate::open_data(dir)?;
        let api = api(&data)?;
        let fallback = data.global.get("FallbackMRBlockedMods")?.to_bool().then(|| -> Result<Modrinth> {
            Ok(Modrinth { job: api.job.clone(), base: modrinth::API.into(), token: data.global.get("ModrinthToken")?.to_qstring() })
        });
        Ok(Client { fallback: fallback.transpose()?, api, data: data.path })
    }

    /// For tests: another API server.
    pub fn with_base(mut self, base: &str) -> Client {
        self.api.base = base.trim_end_matches('/').to_owned();
        self
    }

    /// For tests: another Modrinth server for the blocked files' fallback.
    pub fn with_modrinth_base(mut self, base: &str) -> Client {
        if let Some(m) = &mut self.fallback {
            m.base = base.to_owned();
        }
        self
    }

    pub fn api(&self) -> &Flame {
        &self.api
    }

    /// `FlamePage`'s list: modpacks, `sort` a `sortField` of [`SORTING`].
    pub async fn search_packs(&self, query: &str, offset: usize, sort: u8) -> Result<Vec<Project>> {
        Ok(self.api.search(Kind::Modpack, query, "", &[], offset, sort).await?)
    }

    /// A pack's files, newest first (`getProjectVersions` with no filter).
    pub async fn pack_versions(&self, project: &str) -> Result<Vec<Version>> {
        Ok(self.api.versions(Kind::Modpack, project, "", &[]).await?)
    }

    /// Downloads and resolves a pack file from CurseForge.
    pub async fn prepare(&self, project: &Project, version: &Version) -> Result<Plan> {
        let mut plan = flame::pack::prepare_from_api(&self.api, self.fallback.as_ref(), &self.data, project, version).await?;
        self.resolve_loader(&mut plan).await?;
        Ok(plan)
    }

    /// Resolves a pack file on disk (an import).
    pub async fn prepare_file(&self, archive: &Path) -> Result<Plan> {
        let mut plan = flame::pack::prepare(&self.api, self.fallback.as_ref(), &self.data, archive, Origin::File).await?;
        self.resolve_loader(&mut plan).await?;
        Ok(plan)
    }

    /// `getVersionForLoader`: `recommended` is the first recommended version,
    /// for this Minecraft for Forge and NeoForge.
    async fn resolve_loader(&self, plan: &mut Plan) -> Result<()> {
        let minecraft = plan.minecraft().to_owned();
        let kind = plan.loader_type;
        let Some((uid, version)) = plan.loader.as_mut().filter(|(_, v)| v == "recommended") else { return Ok(()) };
        let list = crate::create::versions(Some(&self.data), uid).await.with_context(|| format!("Failed to get local metadata index for {uid}"))?;
        let found = if matches!(kind, "forge" | "neoforge") {
            list.recommended_for_parent(crate::create::MINECRAFT, &minecraft)
        } else {
            list.versions.iter().find(|v| v.recommended)
        };
        *version = found.ok_or_else(|| anyhow!("Failed to find version for {kind} loader"))?.version.clone();
        Ok(())
    }

    /// Creates the instance; a fresh one gets the pack's memory and its jar mods.
    pub async fn install(&self, plan: Plan, request: &Request, answers: &Answers, progress: &dyn Fn(usize, usize)) -> Result<Created> {
        let ram = plan.recommended_ram();
        let created = flame::pack::install(&self.api, plan, request, answers, progress).await?;
        let data = crate::open_data(Some(&self.data))?;
        let root = crate::find_instance(&data.path, &data.global, &created.id)?;
        if ram > 0 {
            set_memory(&self.data, &root, ram)?;
        }
        install_jar_mods(&self.data, &created.id, &crate::game_root(&root))?;
        Ok(created)
    }

    /// Updates the instance to the plan's version.
    pub async fn update(&self, instance: &str, plan: Plan, answers: &Answers, progress: &dyn Fn(usize, usize)) -> Result<()> {
        let data = crate::open_data(Some(&self.data))?;
        let root = crate::find_instance(&data.path, &data.global, instance)?;
        let game = crate::game_root(&root);
        flame::pack::update(&self.api, plan, &root, &game, answers, progress).await?;
        install_jar_mods(&self.data, instance, &game)?;
        crate::java::forget_automatic(&root, &mut crate::open_data(Some(&self.data))?.global)
    }

    /// `FlameManagedPackPage::parseManagedPack`: the instance's pack, its
    /// files and the installed one's id.
    pub async fn managed_pack(&self, instance: &str) -> Result<(Project, Vec<Version>, String)> {
        let data = crate::open_data(Some(&self.data))?;
        let root = crate::find_instance(&data.path, &data.global, instance)?;
        let pack = bora_instance::managed::read(&root)?.filter(|p| p.kind == "flame").context("the instance does not come from a CurseForge modpack")?;
        if pack.id.is_empty() {
            // "It seems like your Pack ID is null."
            anyhow::bail!("This instance was imported from a file, so its CurseForge pack is unknown: re-download the modpack from the CurseForge page to update it");
        }
        Ok((self.api.project(&pack.id).await?, self.pack_versions(&pack.id).await?, pack.version_id))
    }

    /// `getModFileChangelog`
    pub async fn changelog(&self, project: &str, file: &str) -> String {
        self.api.changelog(project, file).await
    }
}

/// "only set memory if this is a fresh instance": at most 90 % of the RAM.
fn set_memory(data_dir: &Path, root: &Path, recommended: i64) -> Result<()> {
    let max = (crate::lifecycle::total_ram_mib() as f64 * 0.9) as i64;
    let ram = if max > 0 && recommended > max { max } else { recommended };
    let mut data = crate::open_data(Some(data_dir))?;
    let mut settings = InstanceSettings::new(SettingsFile::load(&root.join("instance.cfg"), Flavor::native())?);
    settings.set("OverrideMemory", true, &mut data.global)?;
    settings.set("MaxMemAlloc", ram, &mut data.global)?;
    Ok(())
}

/// "install all the jar mods": `jarmods/` of the pack become components.
fn install_jar_mods(data: &Path, id: &str, game: &Path) -> Result<()> {
    let dir = game.join("jarmods");
    if !dir.is_dir() {
        return Ok(());
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)?.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
    files.sort();
    if !files.is_empty() {
        crate::components::add_jar_mods(Some(data), id, &files)?;
    }
    // nuke the original files
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}
