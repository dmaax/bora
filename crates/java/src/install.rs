//! `ManifestDownloadTask`, `ArchiveDownloadTask`, `SymlinkTask`.

use std::path::{Component, Path, PathBuf};

use bora_net::{Algorithm, Download, DownloadError, DownloadOutcome, JobEvent, NetJob, Sink};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Download(#[from] DownloadError),
    #[error("invalid Java package: {0}")]
    Invalid(String),
}

fn bad(what: impl std::fmt::Display) -> Error {
    Error::Invalid(what.to_string())
}

/// A download from `net.minecraft.java`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Runtime {
    pub name: String,
    pub url: String,
    /// A list of files, else an archive.
    pub manifest: bool,
    pub checksum: (Algorithm, String),
}

/// `SysInfo::getSupportedJavaArchitecture`
pub fn platform() -> Option<String> {
    let os = match std::env::consts::OS {
        "macos" => "mac-os",
        os @ ("linux" | "windows") => os,
        _ => return None,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "arm" => "arm32",
        arch => arch,
    };
    Some(format!("{os}-{arch}"))
}

/// The runtime for a platform in a `net.minecraft.java` version file.
/// Entries without a checksum are not used.
pub fn runtime(version_file: &[u8], platform: &str, name: &str) -> Option<Runtime> {
    let file: Value = serde_json::from_slice(version_file).ok()?;
    let found = file.get("runtimes")?.as_array()?.iter().find(|r| r["runtimeOS"] == platform && r["name"] == name)?;
    let algorithm = match found["checksum"]["type"].as_str()? {
        "sha256" => Algorithm::Sha256,
        "sha1" => Algorithm::Sha1,
        _ => return None,
    };
    Some(Runtime {
        name: name.to_owned(),
        url: found["url"].as_str()?.to_owned(),
        manifest: match found["downloadType"].as_str()? {
            "manifest" => true,
            "archive" => false,
            _ => return None,
        },
        checksum: (algorithm, found["checksum"]["hash"].as_str()?.to_owned()),
    })
}

/// Whether `path`, seen from the folder `from`, stays in the installation.
fn inside(from: &Path, path: &Path) -> bool {
    let mut depth = from.components().count();
    path.components().all(|c| match c {
        Component::Normal(_) => {
            depth += 1;
            true
        }
        Component::CurDir => true,
        Component::ParentDir if depth > 0 => {
            depth -= 1;
            true
        }
        _ => false,
    })
}

#[cfg(unix)]
fn link(target: &Path, at: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, at)
}

#[cfg(not(unix))]
fn link(_: &Path, _: &Path) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

#[cfg(unix)]
fn make_executable(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(path)?.permissions().mode();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode | 0o111))
}

#[cfg(not(unix))]
fn make_executable(_: &Path) -> std::io::Result<()> {
    Ok(())
}

async fn from_manifest(job: &NetJob, manifest: &[u8], root: &Path, progress: &dyn Fn(usize, usize)) -> Result<(), Error> {
    let manifest: Value = serde_json::from_slice(manifest).map_err(bad)?;
    let (mut downloads, mut executables, mut links) = (Vec::new(), Vec::new(), Vec::new());
    for (name, meta) in manifest["files"].as_object().ok_or_else(|| bad("no file list"))? {
        let relative = Path::new(name);
        if !relative.components().all(|c| matches!(c, Component::Normal(_))) {
            return Err(bad(format!("unsafe path {name}")));
        }
        let path = root.join(relative);
        match meta["type"].as_str() {
            Some("directory") => std::fs::create_dir_all(path)?,
            Some("link") => {
                let target = Path::new(meta["target"].as_str().unwrap_or_default());
                if !inside(relative.parent().unwrap_or(Path::new("")), target) {
                    return Err(bad(format!("unsafe link {name}")));
                }
                links.push((target.to_owned(), path));
            }
            Some("file") => {
                let raw = &meta["downloads"]["raw"];
                let (Some(url), Some(sha1)) = (raw["url"].as_str(), raw["sha1"].as_str()) else { return Err(bad(format!("{name} has no download"))) };
                downloads.push(Download::new(url, Sink::File(path.clone())).checksum(Algorithm::Sha1, sha1));
                if meta["executable"] == true {
                    executables.push(path);
                }
            }
            _ => {}
        }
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
    let (results, ()) = tokio::join!(job.run(downloads, Some(tx), CancellationToken::new()), count);
    results.into_iter().collect::<Result<Vec<_>, _>>()?;
    for path in executables {
        make_executable(&path)?;
    }
    // Last, so that no file is written through a link.
    for (target, path) in links {
        std::fs::create_dir_all(path.parent().unwrap_or(root))?;
        link(&target, &path)?;
    }
    Ok(())
}

/// Unpacks into `out`; returns the archive's top folder.
fn unpack(archive: &Path, is_zip: bool, out: &Path) -> Result<PathBuf, Error> {
    let file = std::io::BufReader::new(std::fs::File::open(archive)?);
    if is_zip {
        zip::ZipArchive::new(file).and_then(|mut z| z.extract(out)).map_err(bad)?;
    } else {
        tar::Archive::new(flate2::read::GzDecoder::new(file)).unpack(out)?;
    }
    let top = std::fs::read_dir(out)?.flatten().map(|e| e.path()).find(|p| p.is_dir());
    top.ok_or_else(|| bad("the archive has no folder"))
}

/// `SymlinkTask`: macOS packages keep Java in `[*/]Contents/Home`.
fn link_bundle(root: &Path) -> Result<(), Error> {
    if root.join("bin/java").exists() {
        return Ok(());
    }
    let home = Path::new("Contents/Home");
    let nested = std::fs::read_dir(root)?.flatten().map(|e| Path::new(&e.file_name()).join(home));
    let home = std::iter::once(home.to_owned()).chain(nested).find(|h| root.join(h).join("bin/java").exists()).ok_or_else(|| bad("it has no bin/java"))?;
    for entry in std::fs::read_dir(root.join(&home))? {
        let name = entry?.file_name();
        if !root.join(&name).exists() {
            link(&home.join(&name), &root.join(&name))?;
        }
    }
    Ok(())
}

async fn fill(job: &NetJob, runtime: &Runtime, part: &Path, progress: &dyn Fn(usize, usize)) -> Result<PathBuf, Error> {
    let (algorithm, hash) = &runtime.checksum;
    let get = async |sink| job.run(vec![Download::new(&runtime.url, sink).checksum(*algorithm, hash)], None, CancellationToken::new()).await.remove(0);
    let root = part.join("files");
    std::fs::create_dir_all(&root)?;
    let root = if runtime.manifest {
        let DownloadOutcome::Memory(manifest) = get(Sink::Memory).await? else { return Err(bad("no manifest")) };
        from_manifest(job, &manifest, &root, progress).await?;
        root
    } else {
        let archive = part.join("archive");
        get(Sink::File(archive.clone())).await?;
        unpack(&archive, runtime.url.ends_with(".zip"), &root)?
    };
    link_bundle(&root)?;
    Ok(root)
}

/// Installs the runtime into `java_dir`; returns its executable. An
/// installation is complete or not there at all.
pub async fn install(job: &NetJob, runtime: &Runtime, java_dir: &Path, progress: &dyn Fn(usize, usize)) -> Result<PathBuf, Error> {
    let java = crate::managed(java_dir, &runtime.name).ok_or_else(|| bad(format!("unsafe name {}", runtime.name)))?;
    let target = java_dir.join(&runtime.name);
    let part = java_dir.join(format!(".{}.part", runtime.name));
    let remove = |dir: &Path| if dir.exists() { std::fs::remove_dir_all(dir) } else { Ok(()) };
    // Left over if the launcher was killed.
    remove(&part)?;
    let result = async {
        let root = fill(job, runtime, &part, progress).await?;
        remove(&target)?;
        std::fs::rename(root, &target)?;
        Ok(java)
    };
    let result = result.await;
    let _ = remove(&part);
    result
}
