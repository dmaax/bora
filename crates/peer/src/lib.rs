//! Single-instance enforcement and argument forwarding (PLAT-04).
//!
//! Port of Prism's `libraries/LocalPeer` (`LocalPeer.cpp`, `LockedFile*`)
//! and `launcher/ApplicationMessage.cpp`, as used by `Application.cpp`:
//!
//! * the id is `ApplicationId::fromPathAndVersion(dataPath, version)`: the
//!   first 12 hex digits of SHA-1(`<data path>-<version>`), so one data dir
//!   has one running launcher of a version;
//! * the first process takes an exclusive lock on `<temp>/<id>-lockfile` and
//!   listens on the local socket `<id>`; later ones see the lock, connect,
//!   send their command and exit;
//! * a message is a `quint32` big-endian length and the bytes (`QDataStream::
//!   writeBytes`); the server answers `ack`;
//! * the bytes are `{"args":{…},"command":"…"}` (`QJsonDocument` compact),
//!   commands `activate`, `import` (`url`) and `launch` (`id`, `server`,
//!   `world`, `profile`, `offline_enabled`, `offline_name`).
//!
//! The transport is Qt's: a Unix domain socket in the temp dir (named pipe
//! `\\.\pipe\<id>` on Windows). Bora's ids start with `bora` instead of
//! `pl`, and the socket is made private to the user (D-047b).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha1::{Digest, Sha1};

/// `ApplicationId`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplicationId(String);

impl ApplicationId {
    /// `fromPathAndVersion`: `bora` + SHA-1(`<data path>-<version>`)[..12] (Prism: `pl`…).
    pub fn from_path_and_version(data_path: &str, version: &str) -> Self {
        let hash = hex::encode(Sha1::digest(format!("{data_path}-{version}").as_bytes()));
        ApplicationId(format!("bora{}", &hash[..12]))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// `ApplicationMessage`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Message {
    pub command: String,
    pub args: BTreeMap<String, String>,
}

impl Message {
    pub fn new(command: &str) -> Self {
        Message { command: command.into(), args: BTreeMap::new() }
    }

    pub fn arg(mut self, key: &str, value: impl Into<String>) -> Self {
        self.args.insert(key.into(), value.into());
        self
    }

    /// `ApplicationMessage::parse`: an object; `command` and the `args`
    /// values as strings (`toString()`: empty when not a string).
    pub fn parse(input: &[u8]) -> Result<Self, String> {
        let root: serde_json::Value = serde_json::from_slice(input).map_err(|e| format!("ApplicationMessage: {e}"))?;
        let obj = root.as_object().ok_or("ApplicationMessage is not an object")?;
        let text = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_owned();
        let command = obj.get("command").map(text).unwrap_or_default();
        let args = obj.get("args").and_then(|a| a.as_object()).map(|a| a.iter().map(|(k, v)| (k.clone(), text(v))).collect()).unwrap_or_default();
        Ok(Message { command, args })
    }

    /// `ApplicationMessage::serialize`.
    pub fn serialize(&self) -> Vec<u8> {
        let args: serde_json::Map<String, serde_json::Value> = self.args.iter().map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone()))).collect();
        let root = serde_json::json!({ "command": self.command, "args": args });
        bora_qtjson::to_compact(&root).into_bytes()
    }
}

/// The reply to a message.
const ACK: &[u8] = b"ack";
/// Messages larger than this are dropped (Prism has no limit).
const MAX_MESSAGE: u32 = 1 << 20;

/// What `LocalPeer::isClient` found.
pub enum Peer {
    /// We are the first: messages arrive through [`Server::run`].
    Primary(Server),
    /// Another process holds the lock: send it our command.
    Secondary(Client),
}

/// The lock file and socket name of an id in `temp` (`QDir::tempPath()`).
fn paths(id: &ApplicationId, temp: &Path) -> (PathBuf, String) {
    (temp.join(format!("{}-lockfile", id.as_str())), id.as_str().to_owned())
}

/// `LocalPeer` + `isClient()`, with the temp dir of the system.
pub fn start(id: &ApplicationId) -> std::io::Result<Peer> {
    start_in(id, &std::env::temp_dir())
}

/// [`start`] with another folder for the lock file and socket (tests).
pub fn start_in(id: &ApplicationId, temp: &Path) -> std::io::Result<Peer> {
    let (lock_path, name) = paths(id, temp);
    let lock = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&lock_path)?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => return Ok(Peer::Secondary(Client { endpoint: transport::endpoint(temp, &name) })),
        Err(std::fs::TryLockError::Error(e)) => return Err(e),
    }
    let listener = transport::listen(temp, &name)?;
    Ok(Peer::Primary(Server { _lock: lock, listener }))
}

/// The primary process's side.
pub struct Server {
    /// Held for the whole run; the OS releases it when the process ends.
    _lock: std::fs::File,
    listener: transport::Listener,
}

impl Server {
    /// `receiveConnection` on a thread of its own: every message (after its
    /// `ack`) goes to `on_message`, for as long as the process runs.
    pub fn run(self, on_message: impl Fn(Vec<u8>) + Send + 'static) {
        std::thread::Builder::new()
            .name("bora-peer".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                    Ok(rt) => rt,
                    Err(_) => return,
                };
                let lock = self._lock;
                rt.block_on(transport::serve(self.listener, &on_message));
                drop(lock);
            })
            .expect("spawn the bora-peer thread");
    }
}

/// The secondary process's side.
pub struct Client {
    endpoint: transport::Endpoint,
}

impl Client {
    /// `sendMessage`: two tries to connect (the primary may be starting),
    /// then the message and the `ack`, each within `timeout`.
    pub fn send(&self, message: &[u8], timeout: Duration) -> bool {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return false };
        rt.block_on(async {
            let mut stream = None;
            for i in 0..2 {
                if let Ok(Ok(s)) = tokio::time::timeout(timeout / 2, transport::connect(&self.endpoint)).await {
                    stream = Some(s);
                    break;
                }
                if i == 0 {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
            }
            let Some(stream) = stream else { return false };
            tokio::time::timeout(timeout, exchange(stream, message)).await.is_ok_and(|ok| ok)
        })
    }
}

async fn exchange<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(mut s: S, message: &[u8]) -> bool {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut frame = (message.len() as u32).to_be_bytes().to_vec();
    frame.extend_from_slice(message);
    if s.write_all(&frame).await.is_err() || s.flush().await.is_err() {
        return false;
    }
    let mut ack = [0u8; 3];
    s.read_exact(&mut ack).await.is_ok() && ack == ACK
}

/// One connection: length, bytes, `ack`.
async fn receive<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(mut s: S) -> Option<Vec<u8>> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let read = async {
        let mut len = [0u8; 4];
        s.read_exact(&mut len).await.ok()?;
        let len = u32::from_be_bytes(len);
        if len > MAX_MESSAGE {
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        s.read_exact(&mut buf).await.ok()?;
        Some(buf)
    };
    let msg = tokio::time::timeout(Duration::from_secs(5), read).await.ok().flatten()?;
    let _ = tokio::time::timeout(Duration::from_secs(1), async {
        let _ = s.write_all(ACK).await;
        let _ = s.flush().await;
        // waitForDisconnected(1000): make sure the client reads the ack
        let mut rest = [0u8; 1];
        let _ = s.read(&mut rest).await;
    })
    .await;
    Some(msg)
}

#[cfg(unix)]
mod transport {
    use std::path::{Path, PathBuf};

    /// Registered with a reactor only in [`serve`], on the thread that serves it.
    pub type Listener = std::os::unix::net::UnixListener;
    pub type Endpoint = PathBuf;

    /// `QLocalServer::listen(name)`: `<temp>/<name>`.
    pub fn endpoint(temp: &Path, name: &str) -> Endpoint {
        temp.join(name)
    }

    pub fn listen(temp: &Path, name: &str) -> std::io::Result<Listener> {
        let path = endpoint(temp, name);
        // we hold the lock: a socket left there is stale (Prism's "### Workaround")
        let _ = std::fs::remove_file(&path);
        let listener = Listener::bind(&path)?;
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        }
        listener.set_nonblocking(true)?;
        Ok(listener)
    }

    pub async fn connect(endpoint: &Endpoint) -> std::io::Result<tokio::net::UnixStream> {
        tokio::net::UnixStream::connect(endpoint).await
    }

    pub async fn serve(listener: Listener, on_message: &dyn Fn(Vec<u8>)) {
        let Ok(listener) = tokio::net::UnixListener::from_std(listener) else { return };
        loop {
            let Ok((stream, _)) = listener.accept().await else { continue };
            if let Some(msg) = super::receive(stream).await {
                on_message(msg);
            }
        }
    }
}

#[cfg(windows)]
mod transport {
    use std::path::Path;

    use tokio::net::windows::named_pipe::{ClientOptions, ServerOptions};

    pub type Endpoint = String;

    /// The pipe name; the first instance is created when serving starts.
    pub struct Listener(String);

    /// `QLocalServer` on Windows: `\\.\pipe\<name>`.
    pub fn endpoint(_temp: &Path, name: &str) -> Endpoint {
        format!(r"\\.\pipe\{name}")
    }

    pub fn listen(temp: &Path, name: &str) -> std::io::Result<Listener> {
        Ok(Listener(endpoint(temp, name)))
    }

    pub async fn connect(endpoint: &Endpoint) -> std::io::Result<tokio::net::windows::named_pipe::NamedPipeClient> {
        ClientOptions::new().open(endpoint)
    }

    pub async fn serve(listener: Listener, on_message: &dyn Fn(Vec<u8>)) {
        let Ok(mut server) = ServerOptions::new().first_pipe_instance(true).reject_remote_clients(true).create(&listener.0) else { return };
        loop {
            if server.connect().await.is_err() {
                continue;
            }
            let connected = server;
            server = match ServerOptions::new().reject_remote_clients(true).create(&listener.0) {
                Ok(s) => s,
                Err(_) => return,
            };
            if let Some(msg) = super::receive(connected).await {
                on_message(msg);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn ids_like_prism() {
        // Prism: "pl" + sha1("<path>-<version>").toHex().left(12)
        let id = ApplicationId::from_path_and_version("/home/u/.local/share/Bora", "1.0.0");
        let hash = hex::encode(Sha1::digest(b"/home/u/.local/share/Bora-1.0.0"));
        assert_eq!(id.as_str(), format!("bora{}", &hash[..12]));
        assert_ne!(id, ApplicationId::from_path_and_version("/home/u/.local/share/Bora", "1.0.1"));
        assert_eq!(id.as_str().len(), 16);
    }

    #[test]
    fn messages_like_qjsondocument() {
        let launch = Message::new("launch").arg("id", "demo").arg("server", "mc.example.org:25565");
        // QJsonObject sorts its keys
        assert_eq!(String::from_utf8(launch.serialize()).unwrap(), r#"{"args":{"id":"demo","server":"mc.example.org:25565"},"command":"launch"}"#);
        assert_eq!(Message::parse(&launch.serialize()).unwrap(), launch);
        assert_eq!(String::from_utf8(Message::new("activate").serialize()).unwrap(), r#"{"args":{},"command":"activate"}"#);
        // toString(): not a string is empty
        let odd = Message::parse(br#"{"command":"import","args":{"url":5}}"#).unwrap();
        assert_eq!(odd.args["url"], "");
        assert!(Message::parse(b"[1]").is_err());
        assert!(Message::parse(b"garbage").is_err());
    }

    #[test]
    fn second_start_forwards_to_the_first() {
        let dir = tempfile::tempdir().unwrap();
        let id = ApplicationId::from_path_and_version(&dir.path().display().to_string(), "test");
        let Peer::Primary(server) = start_in(&id, dir.path()).unwrap() else { panic!("the first start is the primary") };
        let (tx, rx) = mpsc::channel();
        let tx = std::sync::Mutex::new(tx);
        server.run(move |m| {
            let _ = tx.lock().unwrap().send(m);
        });
        for (i, msg) in [Message::new("activate"), Message::new("import").arg("url", "/tmp/pack.zip")].iter().enumerate() {
            let Peer::Secondary(client) = start_in(&id, dir.path()).unwrap() else { panic!("start {} is a secondary", i + 2) };
            assert!(client.send(&msg.serialize(), Duration::from_secs(2)));
            let got = rx.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(&Message::parse(&got).unwrap(), msg);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(dir.path().join(id.as_str())).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "the socket is private: {mode:o}");
        }
        // another data dir is another launcher
        let other = ApplicationId::from_path_and_version("/elsewhere", "test");
        assert!(matches!(start_in(&other, dir.path()).unwrap(), Peer::Primary(_)));
    }

    #[test]
    fn nobody_listening() {
        let dir = tempfile::tempdir().unwrap();
        let client = Client { endpoint: transport::endpoint(dir.path(), "bora000000000000") };
        let t = std::time::Instant::now();
        assert!(!client.send(b"{}", Duration::from_millis(400)));
        assert!(t.elapsed() < Duration::from_secs(3));
    }
}
