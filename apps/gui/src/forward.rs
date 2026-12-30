//! One launcher per data dir (PLAT-04): `Application.cpp`'s use of
//! `LocalPeer` and `ApplicationMessage` (transport: `bora-peer`). A second
//! start sends `activate` (and an `import` per URL) or `launch` to the first
//! and exits; the first acts on them (`Application::messageReceived`).

use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use bora_peer::{ApplicationId, Message, Peer, Server};
use slint::ComponentHandle;

use bora_engine::Buttons;

use crate::startup::Launch;
use crate::urls::{self, Action};
use crate::{MainWindow, lifecycle};

/// `normalizeImportUrl` on the sending side: an existing local file becomes
/// a `file://` URL of its absolute path (relative to *our* working dir).
pub fn normalize(url: &str) -> String {
    let p = Path::new(url);
    if p.exists()
        && let Ok(abs) = std::path::absolute(p)
    {
        return format!("file://{}", abs.display()).replace('\\', "/");
    }
    url.to_owned()
}

/// What the import dialog takes: a `file://` URL as a path, anything else as is.
pub fn import_text(url: &str) -> String {
    let Some(rest) = url.strip_prefix("file://") else { return url.to_owned() };
    // percent-decoding, as QUrl::toLocalFile
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(b) = u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("zz"), 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    let path = String::from_utf8_lossy(&out).into_owned();
    // file:///C:/x on Windows
    if cfg!(windows) { path.trim_start_matches('/').to_owned() } else { path }
}

/// The messages a second start sends (`Application.cpp`).
pub fn messages(launch: Option<&Launch>, imports: &[String]) -> Vec<Message> {
    match launch {
        None => {
            let mut out = vec![Message::new("activate")];
            out.extend(imports.iter().map(|u| Message::new("import").arg("url", normalize(u))));
            out
        }
        Some(l) => {
            let mut m = Message::new("launch").arg("id", l.instance.as_str());
            if let Some(s) = &l.server {
                m = m.arg("server", s.as_str());
            } else if let Some(w) = &l.world {
                m = m.arg("world", w.as_str());
            }
            if let Some(p) = &l.profile {
                m = m.arg("profile", p.as_str());
            }
            if let Some(o) = &l.offline {
                m = m.arg("offline_enabled", "true").arg("offline_name", o.as_str());
            }
            vec![m]
        }
    }
}

/// `launch` back into the options (`messageReceived`).
pub fn launch_of(m: &Message) -> Option<Launch> {
    let get = |k: &str| m.args.get(k).filter(|v| !v.is_empty()).cloned();
    Some(Launch {
        instance: get("id")?,
        server: get("server"),
        world: get("world"),
        profile: get("profile"),
        offline: (m.args.get("offline_enabled").map(String::as_str) == Some("true")).then(|| m.args.get("offline_name").cloned().unwrap_or_default()),
    })
}

/// Before the window exists: the first start gets the server; a later one
/// forwards its command and exits (1 when nobody answered, as Prism).
pub fn claim(data: &Path, launch: Option<&Launch>, imports: &[String]) -> Option<Server> {
    let id = ApplicationId::from_path_and_version(&data.display().to_string(), env!("CARGO_PKG_VERSION"));
    match bora_peer::start(&id) {
        Ok(Peer::Primary(server)) => Some(server),
        Ok(Peer::Secondary(client)) => {
            let mut sent = false;
            for m in messages(launch, imports) {
                sent = client.send(&m.serialize(), Duration::from_millis(2000));
            }
            if sent {
                std::process::exit(0);
            }
            eprintln!("Unable to redirect command to already running instance");
            std::process::exit(1);
        }
        Err(e) => {
            // no single-instance lock: go on as Prism does when listen() fails
            eprintln!("Single-instance check failed: {e}");
            None
        }
    }
}

/// Opens the import dialog with `url`, as a dropped file does.
fn import(ui: &MainWindow, url: &str) {
    if ui.get_show_import() && ui.get_download_busy() {
        return;
    }
    if !ui.get_show_import() {
        ui.invoke_open_import();
    }
    ui.set_import_path(import_text(url).into());
    ui.invoke_import_path_edited();
}

/// `MainWindow::processURLs` for one URL (urls.rs): an import, an import
/// link to confirm, a Modrinth modpack link or a CurseForge link.
pub fn open_url(ui: &MainWindow, life: &lifecycle::Shared, url: &str) {
    match urls::classify(url) {
        Action::Import(url) => import(ui, &url),
        Action::ExternalImport { host, url } => {
            let weak = ui.as_weak();
            let text = format!("Do you want to download and import a modpack from:\n{host}\n\nURL:\n{url}");
            lifecycle::message(ui, life, "Install modpack", &text, Buttons::YesNo { default_yes: true }, move |answer| {
                if let (true, Some(ui)) = (answer.yes, weak.upgrade()) {
                    import(&ui, &url);
                }
            });
        }
        Action::ModrinthPack(id) => crate::downloads::open_modpacks_with(ui, &format!("#{id}")),
        Action::CurseForge { addon, file } => {
            // FlameAPI::getFile, then the import dialog with the file's download URL
            let text = format!("This build of Bora cannot install from CurseForge yet (project {addon}, file {file}).");
            lifecycle::message(ui, life, "Error", &text, Buttons::Ok, |_| {});
        }
        Action::Error(text) => lifecycle::message(ui, life, "Error", &text, Buttons::Ok, |_| {}),
        Action::Ignore(why) => eprintln!("Ignoring {url}: {why}"),
    }
}

/// `--import`/positional URLs of the first start (`processURLs`): one import
/// dialog, with the first URL.
pub fn startup_imports(ui: &MainWindow, life: &lifecycle::Shared, imports: &[String]) {
    if let Some(first) = imports.first() {
        open_url(ui, life, &normalize(first));
    }
}

/// Serves messages from later starts into the window.
pub fn serve(server: Server, ui: &MainWindow, data: &Path, life: lifecycle::Shared, select: crate::manage::Select) {
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    let tx = std::sync::Mutex::new(tx);
    server.run(move |bytes| {
        if let Ok(tx) = tx.lock() {
            let _ = tx.send(bytes);
        }
        // wake the event loop
        let _ = slint::invoke_from_event_loop(|| {});
    });
    let (weak, data) = (ui.as_weak(), data.to_owned());
    let timer = slint::Timer::default();
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(100), move || {
        let Some(ui) = weak.upgrade() else { return };
        while let Ok(bytes) = rx.try_recv() {
            let m = match Message::parse(&bytes) {
                Ok(m) => m,
                Err(e) => {
                    eprintln!("Received invalid message: {e}");
                    continue;
                }
            };
            match m.command.as_str() {
                "activate" => {
                    let _ = ui.window().show();
                    ui.window().set_minimized(false);
                    ui.set_status_text("Activated by another start of Bora".into());
                }
                "import" => match m.args.get("url").filter(|u| !u.is_empty()) {
                    Some(url) => open_url(&ui, &life, url),
                    None => eprintln!("Received import message without a zip path/URL."),
                },
                "launch" => match launch_of(&m) {
                    Some(l) => crate::startup::launch(&ui, &data, &l, &*select),
                    None => eprintln!("Launch command called without an instance ID..."),
                },
                other => eprintln!("Received invalid message {other}"),
            }
        }
    });
    std::mem::forget(timer);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_second_start_sends() {
        let plain = messages(None, &["https://example.org/pack.mrpack".into()]);
        assert_eq!(plain, [Message::new("activate"), Message::new("import").arg("url", "https://example.org/pack.mrpack")]);
        let launch = Launch { instance: "demo".into(), server: Some("mc.example.org".into()), world: Some("ignored".into()), offline: Some("Alex".into()), profile: None };
        let sent = messages(Some(&launch), &[]);
        assert_eq!(
            String::from_utf8(sent[0].serialize()).unwrap(),
            r#"{"args":{"id":"demo","offline_enabled":"true","offline_name":"Alex","server":"mc.example.org"},"command":"launch"}"#
        );
        // and what the first start makes of it
        assert_eq!(launch_of(&sent[0]).unwrap(), Launch { world: None, ..launch });
        assert!(launch_of(&Message::new("launch")).is_none());
    }

    #[test]
    fn local_files_travel_as_file_urls() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("my pack.zip");
        std::fs::write(&zip, "").unwrap();
        let url = normalize(&zip.display().to_string());
        assert!(url.starts_with("file://"), "{url}");
        assert_eq!(Path::new(&import_text(&url)), zip);
        assert_eq!(import_text("file:///tmp/a%20b.zip"), if cfg!(windows) { "tmp/a b.zip" } else { "/tmp/a b.zip" });
        assert_eq!(normalize("https://x.org/a.zip"), "https://x.org/a.zip");
        assert_eq!(import_text("https://x.org/a.zip"), "https://x.org/a.zip");
    }
}
