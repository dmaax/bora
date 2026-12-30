//! CurseForge modpacks: port of Prism 12.0.0
//! `modplatform/flame/FlameInstanceCreationTask.cpp` (`createInstance`,
//! `idResolverSucceeded`, `setupDownloadJob`, `copyBlockedMods`,
//! `validateOtherResources`, the update path of `executeTask`) and
//! `FileResolvingTask.cpp` (the file ids, the Modrinth fallback for blocked
//! files `FallbackMRBlockedMods`, the projects).
//!
//! In two steps, as the dialogs come in between: [`prepare`] extracts the
//! pack and resolves its files; the caller asks about optional files
//! (`OptionalModDialog`) and files to download by hand (`BlockedModsDialog`,
//! [`Plan::blocked_mods`]); then [`install`] or [`update`].

use std::path::{Path, PathBuf};

use bora_instance::create::{Staging, VanillaCreate};
use bora_instance::managed::{self, ManagedPack};
use bora_net::{Algorithm, Download, JobEvent, Sink};
use tokio_util::sync::CancellationToken;

use super::manifest::{self, Manifest};
use super::{Flame, class_folder, download_page};
use crate::blocked::BlockedMod;
use crate::modrinth::{Modrinth, Project, Version};
use crate::mrpack::{Created, Index, PackFile, bad, safe_path};
use crate::{Error, packupdate, packwiz};

/// A file of the pack, resolved (`Flame::File` with `pack` and `version`).
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub file: manifest::File,
    pub version: Version,
    /// Default when CurseForge did not say.
    pub project: Project,
    /// `targetFolder`, in the game folder.
    pub folder: &'static str,
}

impl Entry {
    /// `FS::PathCombine(targetFolder, fileName)`
    pub fn path(&self) -> String {
        format!("{}/{}", self.folder, self.version.file_name)
    }

    pub fn blocked(&self) -> bool {
        super::blocked(&self.version)
    }
}

/// Where the pack comes from: its page on CurseForge (a trusted source,
/// the instance knows its pack), or a file.
#[derive(Debug, Clone, PartialEq)]
pub enum Origin {
    Api { project: Box<Project>, version: Box<Version> },
    File,
}

/// An extracted, resolved pack waiting for the user's answers.
#[derive(Debug)]
pub struct Plan {
    staging: Staging,
    pub manifest: Manifest,
    pub entries: Vec<Entry>,
    pub origin: Origin,
    /// Files in the pack's own `mods` folder (`promptForUntrustedMods`);
    /// empty for packs from CurseForge.
    pub untrusted: Vec<String>,
    /// (component uid, version); a version `recommended` must be resolved
    /// against the meta index before installing (`getVersionForLoader`).
    pub loader: Option<(String, String)>,
    /// `loaderType`: `neoforge`, `forge`, `fabric`, `quilt`.
    pub loader_type: &'static str,
}

impl PartialEq for Plan {
    fn eq(&self, other: &Plan) -> bool {
        self.staging.path() == other.staging.path()
    }
}

impl Eq for Plan {}

impl Plan {
    /// The files that can be left out (`OptionalModDialog`), as `folder/name`.
    pub fn optional(&self) -> Vec<String> {
        self.entries.iter().filter(|e| !e.file.required).map(Entry::path).collect()
    }

    /// `idResolverSucceeded`: the files to download by hand, for the
    /// dialog; `selected` are the optional files the user wants.
    pub fn blocked_mods(&self, selected: &[String]) -> Vec<BlockedMod> {
        let blocked = self.entries.iter().filter(|e| e.blocked());
        blocked
            .map(|e| BlockedMod {
                name: e.version.file_name.clone(),
                website_url: download_page(&e.project.website_url, &e.version.id),
                hash: e.version.hash.clone(),
                target_folder: e.folder.to_owned(),
                disabled: !e.file.required && !selected.contains(&e.path()),
                ..BlockedMod::default()
            })
            .collect()
    }

    /// `minecraft.recommendedRam`
    pub fn recommended_ram(&self) -> i64 {
        self.manifest.recommended_ram
    }

    /// The Minecraft version, without trailing dots.
    pub fn minecraft(&self) -> &str {
        manifest::minecraft(&self.manifest)
    }
}

/// What the dialogs answered.
#[derive(Debug, Clone, Default)]
pub struct Answers {
    /// Optional files to install enabled, as `folder/name`.
    pub selected: Vec<String>,
    /// The blocked files, those found with their `local` path.
    pub blocked: Vec<BlockedMod>,
    /// Write packwiz metadata for the mods (`ModMetadataDisabled` off).
    pub metadata: bool,
}

/// The instance to create.
#[derive(Debug, Clone, Default)]
pub struct Request {
    /// Empty = the pack's name (from CurseForge) or the file's.
    pub name: String,
    /// `default` = [`icon`].
    pub icon: String,
    pub group: Option<String>,
}

/// The default icons of `createInstance`.
pub fn icon(name: &str) -> &'static str {
    if name.contains("Direwolf20") {
        "steve"
    } else if name.contains("FTB") || name.contains("Feed The Beast") {
        "ftb_logo"
    } else {
        "flame"
    }
}

/// Extracts `manifest.json` (kept as `flame/manifest.json`) and the overrides
/// (listed in `flame/overrides.txt`) into `staging`. Nothing else in the
/// archive is used; Prism extracts all of it into the instance (D-049b).
fn extract(archive: &Path, staging: &Path) -> Result<Manifest, Error> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(archive).map_err(|e| bad(format!("{}: {e}", archive.display())))?).map_err(bad)?;
    let mut data = Vec::new();
    let mut entry = zip.by_name("manifest.json").map_err(|_| bad("it has no manifest.json, so it is not a CurseForge modpack"))?;
    std::io::copy(&mut entry, &mut data)?;
    drop(entry);
    let manifest = manifest::parse(&data).map_err(|e| bad(format!("Could not understand pack manifest:\n{e}")))?;
    let kept = staging.join("flame");
    std::fs::create_dir_all(&kept)?;
    std::fs::write(kept.join("manifest.json"), data)?;
    if manifest.overrides.is_empty() {
        return Ok(manifest);
    }
    // "This means we somehow got out of the root folder, so abort here to prevent exploits"
    let overrides = safe_path(&manifest.overrides).map_err(|_| {
        bad(format!("The overrides has a path that leads to an arbitrary location ({}). This is a security risk and isn't allowed.", manifest.overrides))
    })?;
    let prefix = format!("{}/", overrides.to_string_lossy().replace('\\', "/"));
    let mut list = String::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(bad)?;
        let Some(name) = entry.name().strip_prefix(&prefix).map(str::to_owned) else { continue };
        if name.is_empty() || entry.is_dir() {
            continue;
        }
        if entry.is_symlink() {
            return Err(Error::FileName(name));
        }
        let relative = safe_path(&name)?;
        let target = staging.join("minecraft").join(&relative);
        std::fs::create_dir_all(target.parent().unwrap_or(staging))?;
        std::io::copy(&mut entry, &mut std::fs::File::create(target)?)?;
        list += &format!("{}\n", relative.to_string_lossy().replace('\\', "/"));
    }
    std::fs::create_dir_all(staging.join("minecraft"))?;
    // Prism writes the list even when there is nothing in the folder.
    std::fs::write(kept.join("overrides.txt"), list)?;
    Ok(manifest)
}

/// `FileResolvingTask`: the files of `manifest`, by file id.
pub async fn resolve(api: &Flame, fallback: Option<&Modrinth>, manifest: &Manifest) -> Result<Vec<Entry>, Error> {
    let ids: Vec<String> = manifest.files.keys().map(i64::to_string).collect();
    let mut entries = Vec::new();
    for version in api.files(&ids).await? {
        let Some(file) = version.id.parse().ok().and_then(|id: i64| manifest.files.get(&id)) else { continue };
        entries.push(Entry { file: file.clone(), version, project: Project::default(), folder: "mods" });
    }
    if entries.len() < manifest.files.len() {
        let missing: Vec<String> = manifest.files.keys().filter(|id| !entries.iter().any(|e| e.file.file_id == **id)).map(i64::to_string).collect();
        return Err(bad(format!("Invalid data returned from the API: no file {}", missing.join(", "))));
    }
    // "job to check modrinth for blocked projects"
    let hashes: Vec<String> = entries.iter().filter(|e| e.blocked() && e.version.hash_format == "sha1" && !e.version.hash.is_empty()).map(|e| e.version.hash.clone()).collect();
    if let Some(modrinth) = fallback.filter(|_| !hashes.is_empty()) {
        // A failure only means the files stay blocked.
        if let Ok(found) = modrinth.by_sha1(&hashes).await {
            for e in entries.iter_mut().filter(|e| e.blocked()) {
                if let Some(alternative) = found.get(&e.version.hash) {
                    e.version.url = alternative.url.clone();
                    e.version.hash_format = alternative.hash_format;
                    e.version.hash = alternative.hash.clone();
                }
            }
        }
    }
    let mut project_ids: Vec<String> = entries.iter().map(|e| e.file.project_id.to_string()).collect();
    project_ids.sort();
    project_ids.dedup();
    for (project, class) in api.projects(&project_ids).await? {
        for e in entries.iter_mut().filter(|e| e.file.project_id.to_string() == project.id) {
            e.project = project.clone();
            e.folder = class_folder(class);
        }
    }
    Ok(entries)
}

/// Everything in `mods` that came with the pack.
fn bundled_mods(game: &Path) -> Result<Vec<String>, Error> {
    let mut found: Vec<PathBuf> = Vec::new();
    let Ok(entries) = std::fs::read_dir(game) else { return Ok(Vec::new()) };
    for entry in entries.flatten() {
        // Some file systems ignore case.
        if entry.file_name().to_string_lossy().eq_ignore_ascii_case("mods") && entry.path().is_dir() {
            packupdate::tree(&entry.path(), &mut found)?;
        }
    }
    let mut names: Vec<String> = found.iter().filter_map(|f| f.strip_prefix(game).ok()).map(|f| f.to_string_lossy().replace('\\', "/")).collect();
    names.sort();
    Ok(names)
}

/// Extracts the pack in `archive` (left as it is) and resolves its files.
/// `fallback`: Modrinth, when `FallbackMRBlockedMods` is on.
pub async fn prepare(api: &Flame, fallback: Option<&Modrinth>, data: &Path, archive: &Path, origin: Origin) -> Result<Plan, Error> {
    let staging = Staging::new(data)?;
    let manifest = extract(archive, staging.path())?;
    let entries = resolve(api, fallback, &manifest).await.map_err(|e| bad(format!("Unable to resolve mod IDs:\n{e}")))?;
    let untrusted = if origin == Origin::File { bundled_mods(&staging.path().join("minecraft"))? } else { Vec::new() };
    let (loader_type, loader) = match manifest::loader(&manifest) {
        Some((kind, uid, version)) => (kind, Some((uid.to_owned(), version))),
        None => ("", None),
    };
    if loader.as_ref().is_some_and(|(_, v)| v.is_empty()) {
        return Err(bad("No loader version set for modpack!"));
    }
    Ok(Plan { staging, manifest, entries, origin, untrusted, loader, loader_type })
}

/// Downloads `version` (a modpack file) into a new staging folder, then [`prepare`].
pub async fn prepare_from_api(api: &Flame, fallback: Option<&Modrinth>, data: &Path, project: &Project, version: &Version) -> Result<Plan, Error> {
    if super::blocked(version) {
        return Err(bad(format!(
            "{} is not available for download in third party launchers; download it from {} and import the file",
            version.name,
            download_page(&project.website_url, &version.id)
        )));
    }
    let download = Staging::new(data)?;
    let archive = download.path().join("pack.zip");
    let mut d = Download::new(&version.url, Sink::File(archive.clone()));
    if let Some(algorithm) = checksum(version) {
        d = d.checksum(algorithm, &version.hash);
    }
    api.job.run(vec![d], None, CancellationToken::new()).await.remove(0)?;
    prepare(api, fallback, data, &archive, Origin::Api { project: Box::new(project.clone()), version: Box::new(version.clone()) }).await
}

fn checksum(version: &Version) -> Option<Algorithm> {
    match version.hash_format {
        _ if version.hash.is_empty() => None,
        "sha1" => Some(Algorithm::Sha1),
        "md5" => Some(Algorithm::Md5),
        "sha512" => Some(Algorithm::Sha512),
        _ => None,
    }
}

/// The path of an entry in the game folder, `.disabled` when not wanted.
fn wanted_path(entry: &Entry, selected: &[String]) -> Result<PathBuf, Error> {
    let mut path = entry.path();
    if !entry.file.required && !selected.contains(&path) {
        path += ".disabled";
    }
    // `getSafePathInRoot`
    safe_path(&path).map_err(|_| {
        bad(format!("The modpack is trying to download a file outside of the instance folder ({path}). This is a security risk and isn't allowed."))
    })
}

/// `copyBlockedMods`, `setupDownloadJob` and the metadata of
/// `validateOtherResources`, into `game`; `skip` = files already there.
async fn fill(api: &Flame, plan: &Plan, game: &Path, answers: &Answers, skip: &[i64], progress: &dyn Fn(usize, usize)) -> Result<(), Error> {
    std::fs::create_dir_all(game)?;
    for blocked in answers.blocked.iter().filter(|b| b.matched()) {
        let Some(local) = &blocked.local else { continue };
        let mut path = safe_path(&format!("{}/{}", blocked.target_folder, blocked.name))?;
        if blocked.disabled {
            path = PathBuf::from(format!("{}.disabled", path.to_string_lossy()));
        }
        let dest = game.join(path);
        std::fs::create_dir_all(dest.parent().unwrap_or(game))?;
        // Prism logs a failed copy and goes on.
        let moved = blocked.move_file && std::fs::rename(local, &dest).is_ok();
        if !moved && let Err(e) = std::fs::copy(local, &dest) {
            eprintln!("[Flame] copying {} to {} failed: {e}", local.display(), dest.display());
        }
    }
    let todo: Vec<&Entry> = plan.entries.iter().filter(|e| !e.blocked() && !skip.contains(&e.file.file_id)).collect();
    let mut downloads = Vec::new();
    for e in &todo {
        let mut d = Download::new(&e.version.url, Sink::File(game.join(wanted_path(e, &answers.selected)?)));
        if let Some(algorithm) = checksum(&e.version) {
            d = d.checksum(algorithm, &e.version.hash);
        }
        downloads.push(d);
    }
    let total = downloads.len();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let count = async {
        let mut done = 0;
        while let Some(event) = rx.recv().await {
            if matches!(event, JobEvent::Finished { result: Ok(_), .. }) {
                done += 1;
                progress(done, total);
            }
        }
    };
    let (results, ()) = tokio::join!(api.job.run(downloads, Some(tx), CancellationToken::new()), count);
    for (e, result) in todo.iter().zip(results) {
        result.map_err(|err| bad(format!("{}: {err}", e.path())))?;
    }
    if answers.metadata {
        // "TODO make this work with other sorts of resource": mods only, locked to the pack.
        let index = game.join("mods/.index");
        for e in plan.entries.iter().filter(|e| e.folder == "mods" && !e.project.id.is_empty()) {
            let disabled = game.join(format!("{}.disabled", e.path()));
            if game.join(e.path()).exists() || disabled.exists() {
                packwiz::write(&index, &e.project, &e.version, true)?;
            }
        }
    }
    Ok(())
}

/// `setManagedPack`: packs without an id (imported from a file) are only
/// marked as CurseForge's.
fn managed(plan: &Plan, name: &str) -> ManagedPack {
    match &plan.origin {
        Origin::Api { project, version } => ManagedPack {
            kind: "flame".into(),
            id: project.id.clone(),
            name: plan.manifest.name.clone(),
            version_id: version.id.clone(),
            version_name: plan.manifest.version.clone(),
        },
        Origin::File => ManagedPack { kind: "flame".into(), id: String::new(), name: name.to_owned(), version_id: String::new(), version_name: String::new() },
    }
}

/// Creates the instance (`createInstance` … `finishInstall`).
pub async fn install(api: &Flame, plan: Plan, request: &Request, answers: &Answers, progress: &dyn Fn(usize, usize)) -> Result<Created, Error> {
    let game = plan.staging.path().join("minecraft");
    fill(api, &plan, &game, answers, &[], progress).await?;
    let name = match (request.name.trim(), &plan.origin) {
        ("", Origin::Api { project, .. }) => project.name.clone(),
        ("", Origin::File) => plan.manifest.name.clone(),
        (name, _) => name.to_owned(),
    };
    let icon = if request.icon.is_empty() || request.icon == "default" { icon(&plan.manifest.name).to_owned() } else { request.icon.clone() };
    let create = VanillaCreate {
        minecraft_version: plan.minecraft().to_owned(),
        loader: plan.loader.clone(),
        name: name.clone(),
        icon_key: icon,
        group: request.group.clone(),
        managed: Some(managed(&plan, &name)),
    };
    let optional = plan.entries.iter().filter(|e| !e.file.required && !answers.selected.contains(&e.path())).count();
    let id = plan.staging.free_id(&name);
    plan.staging.commit(&id, &create)?;
    Ok(Created { id, name, optional })
}

/// The pack files as [`packupdate`] compares them: by file id.
fn pack_file(path: PathBuf, file_id: i64) -> PackFile {
    PackFile { path, sha512: format!("curseforge:{file_id}"), downloads: Vec::new() }
}

/// Updates `instance` (game folder `game`) to the plan's version: the update
/// path of `executeTask`. Files of the old version that are still there are
/// not downloaded again; old overrides and files are set aside in
/// `flame/previous` (as Modrinth's, D-021).
pub async fn update(api: &Flame, plan: Plan, instance: &Path, game: &Path, answers: &Answers, progress: &dyn Fn(usize, usize)) -> Result<(), Error> {
    packupdate::check_pending(instance, "flame")?;
    let mut pack = managed::read(instance)?.filter(|p| p.kind == "flame").ok_or_else(|| bad("the instance does not come from a CurseForge modpack"))?;
    // "We don't have an old index file, so we may duplicate stuff!": Prism asks and goes on.
    let old = std::fs::read(instance.join("flame/manifest.json")).ok().and_then(|d| manifest::parse(&d).ok()).unwrap_or_default();
    let kept: Vec<i64> = plan.entries.iter().map(|e| e.file.file_id).filter(|id| old.files.contains_key(id)).collect();
    let gone: Vec<String> = old.files.keys().filter(|id| !kept.contains(id)).map(i64::to_string).collect();
    // "We don't care about blocked mods, we just need local data to delete the file"
    let gone = api.files(&gone).await.map_err(|e| bad(format!("Failed to fetch the old files: {e}")))?;

    let mut new_files = Vec::new();
    for e in &plan.entries {
        new_files.push(pack_file(wanted_path(e, &answers.selected)?, e.file.file_id));
    }
    // Unchanged files are where the new version puts them.
    let unchanged = plan.entries.iter().zip(&new_files).filter(|(e, _)| kept.contains(&e.file.file_id));
    let mut old_files: Vec<PackFile> = unchanged.map(|(_, f)| f.clone()).collect();
    for v in &gone {
        if let (Ok(path), Ok(id)) = (safe_path(&format!("mods/{}", v.file_name)), v.id.parse()) {
            // A blocked file cannot be downloaded again: it stays in flame/previous.
            old_files.push(PackFile { downloads: vec![v.url.clone()].into_iter().filter(|u| !u.is_empty()).collect(), ..pack_file(path, id) });
        }
    }

    let game_staged = plan.staging.path().join("minecraft");
    fill(api, &plan, &game_staged, answers, &kept, progress).await?;
    if let Origin::Api { project, version } = &plan.origin {
        pack.id = project.id.clone();
        pack.version_id = version.id.clone();
    }
    pack.name = plan.manifest.name.clone();
    pack.version_name = plan.manifest.version.clone();
    let index = |files: Vec<PackFile>, m: &Manifest, loader: Option<(String, String)>| Index {
        name: m.name.clone(),
        minecraft: manifest::minecraft(m).to_owned(),
        loader,
        files,
        optional: 0,
    };
    let old_index = index(old_files, &old, None);
    let new_index = index(new_files, &plan.manifest, plan.loader.clone());
    packupdate::commit(&plan.staging, instance, game, "flame", &old_index, &new_index, &pack)
}
