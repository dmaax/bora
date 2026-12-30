//! Update check: `EnsureMetadataTask.cpp` + `ModrinthCheckUpdate.cpp` +
//! `FlameCheckUpdate.cpp`.

use bora_net::{Algorithm, checksum::digest_hex};
use bora_resources::modfolder::{Resource, ResourceFolder, ResourceKind};

use crate::flame::{self, Flame};
use crate::install::{Item, Target};
use crate::modrinth::{Kind, Modrinth, Project};
use crate::packwiz::{self, Metadata};
use crate::{Error, LOADERS};

#[derive(Debug, Clone, PartialEq)]
pub struct Update {
    pub item: Item,
    /// Installed version number; may be empty.
    pub old: String,
    pub enabled: bool,
}

#[derive(Debug, Default)]
pub struct Check {
    pub updates: Vec<Update>,
    /// (file name, reason) of what could not be checked.
    pub skipped: Vec<(String, &'static str)>,
}

/// The resources that can have metadata.
pub(crate) fn files(folder: &ResourceFolder) -> Vec<&Resource> {
    folder.resources().iter().filter(|r| !matches!(r.kind, ResourceKind::Folder | ResourceKind::Unknown)).collect()
}

impl Target {
    fn sha512(&self, r: &Resource) -> Result<String, Error> {
        Ok(digest_hex(Algorithm::Sha512, &std::fs::read(self.folder.join(&r.file_name))?))
    }

    /// Looks files without metadata up by hash and writes their metadata.
    pub(crate) async fn identify(&self, api: &Modrinth, resources: &[&Resource], locked: bool) -> Result<(), Error> {
        self.identify_with(api, None, resources, locked).await
    }

    /// [`Target::identify`] on Modrinth, then what it does not know on
    /// CurseForge by fingerprint (`EnsureMetadataTask`'s fallback).
    pub(crate) async fn identify_with(&self, api: &Modrinth, flame: Option<&Flame>, resources: &[&Resource], locked: bool) -> Result<(), Error> {
        self.identify_modrinth(api, resources, locked).await?;
        let Some(flame) = flame else { return Ok(()) };
        let index = packwiz::read_all(&self.index());
        let unknown: Vec<&&Resource> = resources.iter().filter(|r| !index.iter().any(|m| m.file_name == r.effective_name())).collect();
        let mut prints = Vec::new();
        for r in &unknown {
            prints.push(flame::murmur2::file(&self.folder.join(&r.file_name))?);
        }
        if prints.is_empty() {
            return Ok(());
        }
        let matches = flame.fingerprints(&prints).await?;
        let mut ids: Vec<String> = matches.iter().map(|m| m.version.project_id.clone()).collect();
        ids.sort();
        ids.dedup();
        let projects = flame.projects(&ids).await?;
        let mut taken: Vec<String> = index.iter().filter(|m| m.provider == "curseforge").map(|m| m.project_id.clone()).collect();
        for (resource, print) in unknown.iter().zip(&prints) {
            let Some(found) = matches.iter().find(|m| m.fingerprint == *print) else { continue };
            let Some((project, _)) = projects.iter().find(|(p, _)| p.id == found.version.project_id && !taken.contains(&p.id)) else { continue };
            taken.push(project.id.clone());
            let mut version = found.version.clone();
            version.file_name = resource.effective_name().to_owned();
            packwiz::write(&self.index(), project, &version, locked)?;
        }
        Ok(())
    }

    async fn identify_modrinth(&self, api: &Modrinth, resources: &[&Resource], locked: bool) -> Result<(), Error> {
        let index = packwiz::read_all(&self.index());
        let (known, unknown): (Vec<&Resource>, Vec<&Resource>) = resources.iter().partition(|r| index.iter().any(|m| m.file_name == r.effective_name()));
        // A second copy of an installed project must not take over its metadata.
        let mut taken: Vec<String> =
            index.iter().filter(|m| m.provider == "modrinth" && known.iter().any(|r| m.file_name == r.effective_name())).map(|m| m.project_id.clone()).collect();
        let hashes = unknown.iter().map(|r| self.sha512(r)).collect::<Result<Vec<_>, _>>()?;
        if hashes.is_empty() {
            return Ok(());
        }
        let versions = api.by_hash(&hashes).await?;
        let mut ids: Vec<&str> = versions.values().map(|v| v.project_id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        if ids.is_empty() {
            return Ok(());
        }
        let projects = api.projects(&ids).await?;
        for (resource, hash) in unknown.iter().zip(&hashes) {
            let Some(mut version) = versions.get(hash).cloned() else { continue };
            let Some(project) = projects.iter().find(|p| p.id == version.project_id && !taken.contains(&p.id)) else { continue };
            taken.push(project.id.clone());
            version.file_name = resource.effective_name().to_owned();
            packwiz::write(&self.index(), project, &version, locked)?;
        }
        Ok(())
    }

    /// `release_types`: `release`, `beta`, `alpha`; empty = all.
    pub async fn check(&self, api: &Modrinth, release_types: &[String]) -> Result<Check, Error> {
        self.check_with(api, None, release_types).await
    }

    /// [`Target::check`], CurseForge's resources too when there is `flame`.
    pub async fn check_with(&self, api: &Modrinth, flame: Option<&Flame>, release_types: &[String]) -> Result<Check, Error> {
        let folder = ResourceFolder::new(&self.folder);
        let mut resources = files(&folder);
        if self.kind != Kind::Mod {
            // Not the text files with the options of shaders.
            resources.retain(|r| r.kind == ResourceKind::ZipFile);
        }
        self.identify_with(api, flame, &resources, false).await?;

        let index = packwiz::read_all(&self.index());
        let mut out = Check::default();
        let mut pending: Vec<(String, &Metadata, bool)> = Vec::new();
        for r in resources {
            match index.iter().find(|m| m.file_name == r.effective_name()) {
                Some(m) if m.locked => out.skipped.push((r.file_name.clone(), "locked to the installed version")),
                Some(m) if m.provider == "modrinth" => {
                    let hash = if m.hash_format == "sha512" { m.hash.clone() } else { self.sha512(r)? };
                    pending.push((hash, m, r.enabled));
                }
                Some(m) => match flame {
                    Some(flame) => self.check_flame(flame, m, r.enabled, release_types, &mut out).await,
                    None => out.skipped.push((r.file_name.clone(), "CurseForge is not available without an API key")),
                },
                None if flame.is_some() => out.skipped.push((r.file_name.clone(), "not found on Modrinth or CurseForge")),
                None => out.skipped.push((r.file_name.clone(), "not found on Modrinth")),
            }
        }

        let rounds: Vec<Option<&str>> = match self.kind {
            Kind::Mod => self.loaders.iter().copied().chain(LOADERS.into_iter().filter(|l| !self.loaders.contains(l))).map(Some).collect(),
            Kind::DataPack => vec![Some("datapack")],
            Kind::ResourcePack | Kind::ShaderPack | Kind::Modpack | Kind::TexturePack => vec![None],
        };
        for loader in rounds {
            // Only mods made for none of the instance's loaders (run through a
            // compatibility layer) are looked up for their own ones (D-019).
            let applies = |m: &Metadata| {
                if self.kind != Kind::Mod {
                    return true;
                }
                let foreign = !m.loaders.is_empty() && !m.loaders.iter().any(|l| self.loaders.contains(&l.as_str()));
                loader.is_none_or(|l| if foreign { m.loaders.iter().any(|x| x == l) } else { self.loaders.contains(&l) })
            };
            let hashes: Vec<String> = pending.iter().filter(|(_, m, _)| applies(m)).map(|(h, ..)| h.clone()).collect();
            if hashes.is_empty() {
                continue;
            }
            let latest = api.latest(&hashes, loader, &self.minecraft, release_types).await?;
            pending.retain(|(hash, m, enabled)| {
                let Some(found) = latest.get(hash).filter(|_| applies(m)) else { return true };
                if let Some(version) = found.clone().filter(|v| v.hash != *hash && self.kind.accepts(v)) {
                    let slug = m.path.file_name().unwrap_or_default().to_string_lossy().trim_end_matches(".pw.toml").to_owned();
                    let side = ["client", "server", "both"].into_iter().find(|s| *s == m.side).unwrap_or_default();
                    let project = Project { id: m.project_id.clone(), slug, name: m.name.clone(), side, ..Project::default() };
                    out.updates.push(Update { item: Item { project, version }, old: m.version_number.clone(), enabled: *enabled });
                }
                false
            });
        }
        out.skipped.extend(pending.iter().map(|(_, m, _)| (m.file_name.clone(), "no version for this game version and loader")));
        out.updates.sort_by_key(|u| u.item.project.name.to_lowercase());
        Ok(out)
    }

    /// `FlameCheckUpdate::getLatestVersionCallback` for one resource.
    async fn check_flame(&self, flame: &Flame, m: &Metadata, enabled: bool, release_types: &[String], out: &mut Check) {
        // `getVersionsURL` with the game version only.
        let versions = match flame.versions(self.kind, &m.project_id, &self.minecraft, &[]).await {
            Ok(v) => v,
            Err(_) => return out.skipped.push((m.file_name.clone(), "CurseForge could not be asked")),
        };
        let Some(latest) = flame::latest(&versions, &self.loaders, &m.loaders, !self.loaders.is_empty(), release_types) else {
            return out.skipped.push((m.file_name.clone(), "no version for this game version and loader"));
        };
        if flame::blocked(&latest) && latest.id != m.version_id {
            // `collectBlockedMods`
            return out.skipped.push((m.file_name.clone(), "the new version is not downloadable using CurseForge"));
        }
        if latest.hash.is_empty() || latest.hash == m.hash {
            return;
        }
        let slug = m.path.file_name().unwrap_or_default().to_string_lossy().trim_end_matches(".pw.toml").to_owned();
        let side = ["client", "server", "both"].into_iter().find(|s| *s == m.side).unwrap_or_default();
        let project = Project { id: m.project_id.clone(), slug, name: m.name.clone(), side, provider: crate::Provider::Flame, ..Project::default() };
        let mut version = latest;
        version.changelog = flame.changelog(&m.project_id, &version.id).await;
        out.updates.push(Update { item: Item { project, version }, old: m.version_number.clone(), enabled });
    }
}
