//! The multiplayer servers of an instance: `ServersPage.cpp`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use rl_resources::servers;
pub use rl_resources::servers::{AcceptsTextures, Server};

fn file(dir: Option<&Path>, instance: &str) -> Result<PathBuf> {
    let data = crate::open_data(dir)?;
    let root = crate::find_instance(&data.path, &data.global, instance)?;
    let file = crate::game_root(&root).join(servers::FILE_NAME);
    // Instances may share it by a link, which stays.
    Ok(file.canonicalize().unwrap_or(file))
}

fn read(file: &Path) -> Result<Vec<Server>> {
    if !file.exists() {
        return Ok(Vec::new());
    }
    servers::load(file).with_context(|| format!("reading {}", file.display()))
}

/// Also has Minecraft's hidden ones, see [`Server::hidden`].
pub fn list(dir: Option<&Path>, instance: &str) -> Result<Vec<Server>> {
    read(&file(dir, instance)?)
}

/// Replaces the list, if it is still `old`.
pub fn save(dir: Option<&Path>, instance: &str, old: &[Server], new: &[Server]) -> Result<()> {
    let file = file(dir, instance)?;
    ensure!(read(&file)? == old, "the list was changed by something else; refresh it and try again");
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    rl_config::fsx::atomic_write(&file, &servers::to_bytes(new)).with_context(|| format!("writing {}", file.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_only_over_the_known_list() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("instances/a");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("mmc-pack.json"), r#"{"formatVersion":1,"components":[]}"#).unwrap();
        std::fs::write(root.join("instance.cfg"), "[General]\nConfigVersion=1.3\nInstanceType=OneSix\nname=A\n").unwrap();
        let data = Some(dir.path());
        assert!(list(data, "a").unwrap().is_empty());
        let one = [Server::new("One", "one.example")];
        save(data, "a", &[], &one).unwrap();
        assert_eq!(list(data, "a").unwrap(), one);
        assert!(save(data, "a", &[], &[]).is_err());

        // A damaged list is not replaced.
        let file = file(data, "a").unwrap();
        std::fs::write(&file, "damaged").unwrap();
        assert!(list(data, "a").is_err() && save(data, "a", &[], &one).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"damaged");
    }
}
