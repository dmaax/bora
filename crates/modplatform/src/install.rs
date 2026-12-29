//! Dependency resolution and installation into a resource folder.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use bora_net::{Algorithm, Download, NetJob, Sink};
use bora_resources::modfolder::ResourceFolder;
use tokio_util::sync::CancellationToken;

use crate::modrinth::{Dependency, Kind, Modrinth, Project, Version};
use crate::{Error, packwiz};

/// Where to install, and for which game.
#[derive(Debug, Clone)]
pub struct Target {
    pub kind: Kind,
    pub folder: PathBuf,
    pub minecraft: String,
    pub loaders: Vec<&'static str>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub project: Project,
    pub version: Version,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Plan {
    /// The chosen resource first, then its dependencies.
    pub items: Vec<Item>,
    /// Required dependencies without a compatible version.
    pub missing: Vec<String>,
}

#[derive(Debug, Default)]
pub struct Installed {
    pub names: Vec<String>,
    pub failed: Vec<(String, Error)>,
}

/// `getOverrideDeps`: (quilt, fabric) projects that stand in for each other.
const OVERRIDES: [(&str, &str); 2] = [("qvIfYCYJ", "P7dR8mSH"), ("lwVhp9o5", "Ha28R6CL")];

/// `laxCompare`: equal apart from case and separators.
fn lax(name: &str) -> String {
    name.to_lowercase().replace(['-', '+', '.', '_'], " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// File names in the folder, without the `.disabled` suffix.
fn existing_files(folder: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries.filter_map(|e| e.file_name().into_string().ok()).map(|n| n.strip_suffix(".disabled").map(str::to_owned).unwrap_or(n)).collect()
}

impl Target {
    pub(crate) fn index(&self) -> PathBuf {
        self.folder.join(".index")
    }

    /// `getOverride`: on Quilt the Quilt variant, on Fabric the Fabric one.
    fn variant(&self, id: &str) -> String {
        let quilt = self.loaders.contains(&"quilt");
        let found = OVERRIDES.iter().find(|(q, f)| id == if quilt { *f } else { *q });
        match found {
            Some((q, f)) if quilt || self.loaders.contains(&"fabric") => if quilt { *q } else { *f }.to_owned(),
            _ => id.to_owned(),
        }
    }

    async fn find(&self, api: &Modrinth, dep: &Dependency) -> Result<Option<Version>, Error> {
        let id = self.variant(&dep.project_id);
        if !dep.version_id.is_empty() && id == dep.project_id {
            return api.version(&dep.version_id).await.map(Some);
        }
        let newest = |v: Vec<Version>| v.into_iter().next();
        let found = newest(api.versions(self.kind, &id, &self.minecraft, &self.loaders).await?);
        // Quilt variants lag behind: fall back to Fabric's.
        match OVERRIDES.iter().find(|(q, _)| found.is_none() && *q == id) {
            Some((_, fabric)) => Ok(newest(api.versions(self.kind, fabric, &self.minecraft, &self.loaders).await?)),
            None => Ok(found),
        }
    }

    /// `GetModDependenciesTask`: the version plus everything it requires that is
    /// not installed yet.
    pub async fn plan(&self, api: &Modrinth, project: Project, version: Version, with_dependencies: bool) -> Result<Plan, Error> {
        let files = existing_files(&self.folder);
        let mut known: Vec<String> =
            packwiz::read_all(&self.index()).into_iter().filter(|m| m.provider == "modrinth" && files.contains(&m.file_name)).map(|m| m.project_id).collect();
        known.push(project.id.clone());
        let files: Vec<String> = files.iter().map(|f| lax(f)).collect();
        let mut plan = Plan::default();
        let mut queue: VecDeque<Dependency> = VecDeque::new();
        let mut next = Some(Item { project, version });
        while let Some(item) = next.take() {
            if with_dependencies {
                queue.extend(item.version.dependencies.iter().filter(|d| d.kind == "REQUIRED").cloned());
            }
            plan.items.push(item);
            while let Some(dep) = queue.pop_front() {
                let id = self.variant(&dep.project_id);
                if !id.is_empty() {
                    if known.contains(&id) {
                        continue;
                    }
                    known.push(id.clone());
                }
                let name = || if id.is_empty() { dep.version_id.clone() } else { id.clone() };
                let version = match self.find(api, &dep).await {
                    Ok(Some(v)) => v,
                    // Gone from Modrinth, or nothing for this game version.
                    Ok(None) | Err(Error::Network(bora_net::DownloadError::Status(404))) => {
                        let name = api.project(&name()).await.map(|p| p.name).unwrap_or_else(|_| name());
                        plan.missing.push(name);
                        continue;
                    }
                    Err(e) => return Err(e),
                };
                if version.project_id != id {
                    if known.contains(&version.project_id) {
                        continue;
                    }
                    known.push(version.project_id.clone());
                }
                if files.contains(&lax(&version.file_name)) {
                    continue;
                }
                next = Some(Item { project: api.project(&version.project_id).await?, version });
                break;
            }
        }
        Ok(plan)
    }

    /// `ResourceDownloadTask`: download, verify, replace the previous file of the
    /// same project, write the metadata.
    pub async fn install(&self, job: &NetJob, items: &[Item], with_metadata: bool) -> Installed {
        let algorithm = |v: &Version| if v.hash_format == "sha512" { Algorithm::Sha512 } else { Algorithm::Sha1 };
        let downloads = items.iter().map(|i| Download::new(&i.version.url, Sink::File(self.folder.join(&i.version.file_name))).checksum(algorithm(&i.version), &i.version.hash));
        let results = job.run(downloads.collect(), None, CancellationToken::new()).await;
        let mut out = Installed::default();
        for (item, result) in items.iter().zip(results) {
            let done = result.map_err(Error::from).and_then(|_| if with_metadata { self.register(item) } else { Ok(()) });
            match done {
                Ok(()) => out.names.push(item.project.name.clone()),
                Err(e) => out.failed.push((item.project.name.clone(), e)),
            }
        }
        out
    }

    fn register(&self, item: &Item) -> Result<(), Error> {
        let old = packwiz::read_all(&self.index()).into_iter().find(|m| m.provider == "modrinth" && m.project_id == item.project.id);
        if let Some(old) = old.filter(|m| m.file_name != item.version.file_name) {
            ResourceFolder::new(&self.folder).uninstall(&old.file_name);
        }
        // A disabled file of the same name was replaced too.
        match std::fs::remove_file(self.folder.join(format!("{}.disabled", item.version.file_name))) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
        packwiz::write(&self.index(), &item.project, &item.version, false)
    }
}
