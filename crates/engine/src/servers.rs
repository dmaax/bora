//! The multiplayer servers of an instance: `ServersPage.cpp`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use bora_resources::servers;
pub use bora_resources::servers::{AcceptsTextures, Server};
pub use bora_serverping::Status;

fn file(dir: Option<&Path>, instance: &str) -> Result<PathBuf> {
    let data = crate::open_data(dir)?;
    let root = crate::find_instance(&data.path, &data.global, instance)?;
    let file = crate::game_root(&root).join(servers::FILE_NAME);
    // Instances may share it by a link, which stays.
    Ok(bora_paths::canonical(&file).unwrap_or(file))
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
    bora_config::fsx::atomic_write(&file, &servers::to_bytes(new)).with_context(|| format!("writing {}", file.display()))
}

/// `ServerPingTask` for an address as the list has it (`MinecraftTarget::parse`).
pub async fn status(address: &str) -> std::result::Result<Status, String> {
    let target = bora_launch::MinecraftTarget::parse(address, false);
    bora_serverping::ping(&target.address, target.port, bora_serverping::DEFAULT_TIMEOUT).await
}

/// `ServersModel::queryServersStatus`: pings them all, at most
/// `NumberOfConcurrentTasks` at once, and gives each result by its index as
/// it comes. Stops when `each` returns false, like Prism's abort.
pub async fn statuses(dir: Option<&Path>, addresses: Vec<String>, mut each: impl FnMut(usize, std::result::Result<Status, String>) -> bool) -> Result<()> {
    let limit = crate::open_data(dir)?.global.get("NumberOfConcurrentTasks")?.to_int().max(1) as usize;
    let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(limit));
    let mut tasks = tokio::task::JoinSet::new();
    for (i, address) in addresses.into_iter().enumerate() {
        let semaphore = semaphore.clone();
        tasks.spawn(async move {
            let _permit = semaphore.acquire_owned().await;
            (i, status(&address).await)
        });
    }
    while let Some(done) = tasks.join_next().await {
        if let Ok((i, result)) = done
            && !each(i, result)
        {
            break;
        }
    }
    Ok(())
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

    #[tokio::test]
    async fn statuses_of_all() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let dir = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            socket.read_exact(&mut [0; 19]).await.unwrap();
            let json = br#"{"players":{"max":8,"online":4}}"#;
            let mut answer = vec![json.len() as u8 + 2, 0, json.len() as u8];
            answer.extend_from_slice(json);
            socket.write_all(&answer).await.unwrap();
        });
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let mut got = Vec::new();
        let addresses = vec![format!("127.0.0.1:{port}"), format!("127.0.0.1:{closed}")];
        statuses(Some(dir.path()), addresses, |i, r| {
            got.push((i, r.map(|s| s.online)));
            true
        })
        .await
        .unwrap();
        got.sort();
        assert_eq!(got, [(0, Ok(4)), (1, Err("Socket disconnected: Connection refused".into()))]);
    }
}
