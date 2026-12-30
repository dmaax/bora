//! Modrinth modpacks: `ModrinthInstanceCreationTask.cpp`.
//! Format: <https://docs.modrinth.com/docs/modpacks/format_definition/>.

use std::path::{Path, PathBuf};

use bora_instance::create::{Staging, VanillaCreate};
use bora_instance::managed::ManagedPack;
use bora_net::{Algorithm, Download, JobEvent, NetJob, Sink};
use bora_resources::modfolder::ResourceFolder;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::install::Target;
use crate::modrinth::{Kind, Modrinth, Project, Version};
use crate::{Error, clean};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PackFile {
    pub path: PathBuf,
    pub sha512: String,
    pub downloads: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Index {
    pub name: String,
    pub minecraft: String,
    /// Component uid and version.
    pub loader: Option<(String, String)>,
    pub files: Vec<PackFile>,
    /// How many of the files are optional (installed disabled).
    pub optional: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Created {
    /// Folder name of the new instance.
    pub id: String,
    pub name: String,
    /// Optional files, which are installed disabled.
    pub optional: usize,
}

pub(crate) fn bad(what: impl std::fmt::Display) -> Error {
    Error::Pack(what.to_string())
}

/// A path from a pack, relative to the game directory; never outside of it.
pub(crate) fn safe_path(path: &str) -> Result<PathBuf, Error> {
    let path = clean(&path.replace('\\', "/"));
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    if parts.is_empty() || parts.contains(&"..") {
        return Err(Error::FileName(path));
    }
    Ok(parts.iter().collect())
}

/// `parseManifest`
pub(crate) fn parse(data: &[u8]) -> Result<Index, Error> {
    let v: Value = serde_json::from_slice(data).map_err(bad)?;
    let text = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).map(str::to_owned);
    if v.get("formatVersion").and_then(Value::as_i64) != Some(1) || text(&v, "game").as_deref() != Some("minecraft") {
        return Err(bad("unknown format version or game"));
    }
    let mut index = Index { name: text(&v, "name").unwrap_or_default(), minecraft: String::new(), loader: None, files: Vec::new(), optional: 0 };
    for (key, version) in v.get("dependencies").and_then(Value::as_object).ok_or_else(|| bad("no dependencies"))? {
        let version = version.as_str().ok_or_else(|| bad("a dependency has no version"))?.to_owned();
        let uid = match key.as_str() {
            "minecraft" => {
                index.minecraft = version;
                continue;
            }
            "fabric-loader" => "net.fabricmc.fabric-loader",
            "quilt-loader" => "org.quiltmc.quilt-loader",
            "forge" => "net.minecraftforge",
            "neoforge" => "net.neoforged",
            other => return Err(bad(format!("unknown dependency type {other}"))),
        };
        if index.loader.replace((uid.to_owned(), version)).is_some() {
            return Err(bad("more than one mod loader"));
        }
    }
    if index.minecraft.is_empty() {
        return Err(bad("no Minecraft version"));
    }
    for file in v.get("files").and_then(Value::as_array).ok_or_else(|| bad("no file list"))? {
        let mut path = text(file, "path").ok_or_else(|| bad("a file has no path"))?;
        if let Some(env) = file.get("env").and_then(Value::as_object).filter(|e| !e.is_empty()) {
            match env.get("client").and_then(Value::as_str) {
                None | Some("unsupported") => continue,
                Some("optional") => {
                    path += ".disabled";
                    index.optional += 1;
                }
                Some(_) => {}
            }
        }
        let downloads: Vec<String> = file.get("downloads").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
        if downloads.is_empty() {
            return Err(bad(format!("{path} has no download link")));
        }
        let sha512 = file.pointer("/hashes/sha512").and_then(Value::as_str).ok_or_else(|| bad(format!("{path} has no sha512")))?.to_owned();
        index.files.push(PackFile { path: safe_path(&path)?, sha512, downloads });
    }
    Ok(index)
}

/// Extracts the index and the client's overrides. Nothing else in the archive
/// is used; Prism extracts all of it into the instance (D-020).
fn extract(archive: &Path, instance: &Path) -> Result<Index, Error> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(archive).map_err(|e| bad(format!("{}: {e}", archive.display())))?).map_err(bad)?;
    let mut data = Vec::new();
    let mut entry = zip.by_name("modrinth.index.json").map_err(|_| bad("it has no modrinth.index.json, so it is not a Modrinth modpack"))?;
    std::io::copy(&mut entry, &mut data)?;
    drop(entry);
    let index = parse(&data)?;
    // Kept for later updates of the pack, as in Prism.
    let kept = instance.join("mrpack");
    std::fs::create_dir_all(&kept)?;
    std::fs::write(kept.join("modrinth.index.json"), data)?;
    for folder in ["overrides", "client-overrides"] {
        let mut list = String::new();
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i).map_err(bad)?;
            let Some(name) = entry.name().strip_prefix(folder).and_then(|n| n.strip_prefix('/')).map(str::to_owned) else { continue };
            if name.is_empty() || entry.is_dir() {
                continue;
            }
            if entry.is_symlink() {
                return Err(Error::FileName(name));
            }
            let relative = safe_path(&name)?;
            let target = instance.join("minecraft").join(&relative);
            std::fs::create_dir_all(target.parent().unwrap_or(instance))?;
            std::io::copy(&mut entry, &mut std::fs::File::create(target)?)?;
            list += &format!("{}\n", relative.to_string_lossy().replace('\\', "/"));
        }
        if !list.is_empty() {
            std::fs::write(kept.join(format!("{folder}.txt")), list)?;
        }
    }
    Ok(index)
}

/// Downloads the files, trying each one's links in order.
async fn download(job: &NetJob, game: &Path, files: &[&PackFile], progress: &dyn Fn(usize, usize)) -> Result<(), Error> {
    let mut todo: Vec<&PackFile> = files.to_vec();
    let mut done = 0;
    for mirror in 0.. {
        let downloads = todo.iter().map(|f| Download::new(&f.downloads[mirror], Sink::File(game.join(&f.path))).checksum(Algorithm::Sha512, &f.sha512)).collect();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let count = async {
            while let Some(event) = rx.recv().await {
                if matches!(event, JobEvent::Finished { result: Ok(_), .. }) {
                    done += 1;
                    progress(done, files.len());
                }
            }
        };
        let (results, ()) = tokio::join!(job.run(downloads, Some(tx), CancellationToken::new()), count);
        let mut failed = Vec::new();
        for (file, result) in todo.into_iter().zip(results) {
            match result {
                Ok(_) => {}
                Err(_) if file.downloads.len() > mirror + 1 => failed.push(file),
                Err(e) => return Err(bad(format!("{}: {e}", file.path.display()))),
            }
        }
        if failed.is_empty() {
            break;
        }
        todo = failed;
    }
    Ok(())
}

pub(crate) async fn fetch(api: &Modrinth, staging: &Staging, version: &Version) -> Result<PathBuf, Error> {
    let archive = staging.path().join("pack.mrpack");
    let algorithm = if version.hash_format == "sha512" { Algorithm::Sha512 } else { Algorithm::Sha1 };
    let pack = Download::new(&version.url, Sink::File(archive.clone())).checksum(algorithm, &version.hash);
    api.job.run(vec![pack], None, CancellationToken::new()).await.remove(0)?;
    Ok(archive)
}

/// Extracts the pack (`archive` is deleted) and downloads its files, except
/// those already `installed`.
pub(crate) async fn prepare(api: &Modrinth, staging: &Staging, archive: &Path, installed: &[PackFile], metadata: bool, progress: &dyn Fn(usize, usize)) -> Result<Index, Error> {
    let index = extract(archive, staging.path())?;
    std::fs::remove_file(archive)?;
    complete(api, staging, &index, installed, metadata, progress).await?;
    Ok(index)
}

/// Downloads the files of an extracted pack.
async fn complete(api: &Modrinth, staging: &Staging, index: &Index, installed: &[PackFile], metadata: bool, progress: &dyn Fn(usize, usize)) -> Result<(), Error> {
    let game = staging.path().join("minecraft");
    std::fs::create_dir_all(&game)?;
    let files: Vec<&PackFile> = index.files.iter().filter(|f| !installed.iter().any(|i| crate::packupdate::same(f, i))).collect();
    download(&api.job, &game, &files, progress).await?;
    if metadata {
        let loaders = crate::supported_loaders(index.loader.iter().map(|(uid, _)| uid.as_str()), &index.minecraft);
        let mods = Target { kind: Kind::Mod, folder: game.join("mods"), minecraft: index.minecraft.clone(), loaders };
        // Locked: the pack decides its mods' versions (`setUpdateLock(true)`).
        mods.identify(api, &crate::update::files(&ResourceFolder::new(&mods.folder)), true).await?;
    }
    Ok(())
}

/// A pack from a file on disk.
#[derive(Debug, Clone, Default)]
pub struct Import {
    pub archive: PathBuf,
    /// Empty = the file's name.
    pub name: String,
    pub group: Option<String>,
    /// Files from unknown sources the user agreed to.
    pub approved: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Imported {
    Created(Created),
    /// Nothing was installed: the user must agree to these files first.
    Untrusted(Vec<String>),
    /// A CurseForge pack, resolved: the optional and blocked files are to be
    /// asked about, then it is installed (`bora_engine::resources::Catalog::finish_flame`).
    CurseForge(Box<crate::flame::pack::Plan>),
}

/// `promptForUntrustedMods`: downloads from outside Modrinth and bundled mods.
fn untrusted(index: &Index, game: &Path) -> Result<Vec<String>, Error> {
    let foreign = |f: &&PackFile| !f.downloads.iter().all(|url| url.starts_with("https://cdn.modrinth.com/"));
    let mut found: Vec<PathBuf> = index.files.iter().filter(foreign).map(|f| f.path.clone()).collect();
    let mut bundled = Vec::new();
    if game.exists() {
        crate::packupdate::tree(game, &mut bundled)?;
    }
    let bundled = bundled.iter().filter_map(|f| f.strip_prefix(game).ok());
    // Some file systems ignore case.
    found.extend(bundled.filter(|f| f.iter().next().is_some_and(|dir| dir.eq_ignore_ascii_case("mods"))).map(Path::to_owned));
    let mut names: Vec<String> = found.iter().map(|f| f.to_string_lossy().replace('\\', "/")).collect();
    names.sort();
    names.dedup();
    Ok(names)
}

/// Creates an instance from a pack on disk, which is not changed.
pub async fn import(api: &Modrinth, data: &Path, request: &Import, metadata: bool, progress: &dyn Fn(usize, usize)) -> Result<Imported, Error> {
    let staging = Staging::new(data)?;
    let index = extract(&request.archive, staging.path())?;
    let untrusted = untrusted(&index, &staging.path().join("minecraft"))?;
    if untrusted.iter().any(|f| !request.approved.contains(f)) {
        return Ok(Imported::Untrusted(untrusted));
    }
    complete(api, &staging, &index, &[], metadata, progress).await?;
    let name = match request.name.trim() {
        "" => request.archive.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
        name => name.to_owned(),
    };
    let create = VanillaCreate {
        minecraft_version: index.minecraft,
        loader: index.loader,
        name: name.clone(),
        icon_key: "default".into(),
        group: request.group.clone(),
        // As in Prism, the pack's id is unknown.
        managed: Some(ManagedPack { kind: "modrinth".into(), id: String::new(), name: name.clone(), version_id: String::new(), version_name: String::new() }),
    };
    let id = staging.free_id(&name);
    staging.commit(&id, &create)?;
    Ok(Imported::Created(Created { id, name, optional: index.optional }))
}

/// Creates an instance from a pack on Modrinth.
pub async fn install(api: &Modrinth, data: &Path, project: &Project, version: &Version, metadata: bool, progress: &dyn Fn(usize, usize)) -> Result<Created, Error> {
    let staging = Staging::new(data)?;
    let archive = fetch(api, &staging, version).await?;
    create(api, staging, &archive, project, version, metadata, progress).await
}

/// `createInstance`; `archive` is deleted.
pub async fn create(
    api: &Modrinth,
    staging: Staging,
    archive: &Path,
    project: &Project,
    version: &Version,
    metadata: bool,
    progress: &dyn Fn(usize, usize),
) -> Result<Created, Error> {
    let index = prepare(api, &staging, archive, &[], metadata, progress).await?;
    let name = format!("{} {}", project.name, version.name);
    let create = VanillaCreate {
        minecraft_version: index.minecraft,
        loader: index.loader,
        name: name.clone(),
        icon_key: "modrinth".into(),
        group: None,
        managed: Some(ManagedPack {
            kind: "modrinth".into(),
            id: project.id.clone(),
            name: index.name,
            version_id: version.id.clone(),
            version_name: version.name.clone(),
        }),
    };
    let id = staging.free_id(&project.name);
    staging.commit(&id, &create)?;
    Ok(Created { id, name, optional: index.optional })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_in_the_game_directory() {
        for bad in ["../evil", "mods/../../evil", "..\\evil", "", "/", "."] {
            assert!(safe_path(bad).is_err(), "{bad}");
        }
        assert_eq!(safe_path("/etc/passwd").unwrap(), Path::new("etc/passwd"));
        assert_eq!(safe_path("C:\\x").unwrap(), Path::new("C-/x"));
        assert_eq!(safe_path("mods/a b+1.jar").unwrap(), Path::new("mods/a b+1.jar"));
    }
}
