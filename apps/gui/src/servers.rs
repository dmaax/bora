//! The servers tab, over `bora_engine::servers`.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use bora_engine::servers::{self, AcceptsTextures, Server, Status};
use slint::{ComponentHandle, Image, Model, Rgba8Pixel, SharedPixelBuffer, VecModel};

use crate::accounts::block_on;
use crate::downloads::Selected;
use crate::{MainWindow, ServerAction, ServerRow};

/// In the order of the dialog.
const TEXTURES: [AcceptsTextures; 3] = [AcceptsTextures::Ask, AcceptsTextures::Always, AcceptsTextures::Never];

#[derive(Default)]
struct State {
    /// The instance whose servers are shown.
    instance: String,
    /// All of them; the rows leave out the hidden ones.
    servers: Vec<Server>,
    rows: Rc<VecModel<ServerRow>>,
    /// Counts the status queries; results of an older one are dropped.
    queries: u64,
}

impl State {
    /// The index in `servers` of a row.
    fn index(&self, row: i32) -> Option<usize> {
        let visible = self.servers.iter().enumerate().filter(|(_, s)| !s.hidden());
        visible.map(|(i, _)| i).nth(usize::try_from(row).ok()?)
    }
}

/// The `icon` of `servers.dat`, as Prism shows it (column 0's decoration).
fn icon(server: &Server) -> Image {
    let Ok(image) = image::load_from_memory_with_format(&server.icon, image::ImageFormat::Png) else { return Image::default() };
    let image = image.into_rgba8();
    Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(image.as_raw(), image.width(), image.height()))
}

/// The "Online" column: "..." until the answer is there. Prism shows the
/// player count, and -1 when the ping failed (D-031).
fn show_status(row: ServerRow, status: Option<Result<Status, String>>) -> ServerRow {
    let (players, details, failed) = match status {
        None => ("...".to_owned(), String::new(), false),
        Some(Ok(s)) => (s.max.map_or_else(|| s.online.to_string(), |max| format!("{} / {max}", s.online)), s.version.unwrap_or_default(), false),
        Some(Err(e)) => ("Offline".to_owned(), e, true),
    };
    ServerRow { players: players.into(), details: details.into(), failed, ..row }
}

fn refresh(ui: &MainWindow, shared: &Rc<RefCell<State>>, dir: &Path, instance: Option<Selected>) {
    let mut state = shared.borrow_mut();
    let id = instance.map(|i| i.id).unwrap_or_default();
    if state.instance != id {
        ui.set_server_selected(-1);
    }
    let result = if id.is_empty() { Ok(Vec::new()) } else { servers::list(Some(dir), &id) };
    let failed = result.as_ref().err().map(|e| format!("{e:#}"));
    state.servers = result.unwrap_or_default();
    state.instance = id;
    let row = |s: &Server| show_status(ServerRow { name: s.name.as_str().into(), address: s.address.as_str().into(), icon: icon(s), ..Default::default() }, None);
    let visible: Vec<_> = state.servers.iter().filter(|s| !s.hidden()).collect();
    let rows: Vec<_> = visible.iter().map(|s| row(s)).collect();
    let addresses: Vec<String> = visible.iter().map(|s| s.address.clone()).collect();
    let empty = if rows.is_empty() && !state.instance.is_empty() { "No servers" } else { "" };
    ui.set_servers_message(failed.unwrap_or_else(|| empty.into()).into());
    state.rows.set_vec(rows);
    state.queries += 1;

    // `ServersPage::openedImpl` and Refresh ping them all, in the background.
    if addresses.is_empty() || !ui.get_servers_shown() {
        return;
    }
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let dir = dir.to_owned();
    std::thread::spawn(move || block_on(servers::statuses(Some(&dir), addresses, |i, result| tx.send((i, result)).is_ok())));
    let (shared, query) = (shared.clone(), state.queries);
    let _ = slint::spawn_local(async move {
        while let Some((i, result)) = rx.recv().await {
            let rows = {
                let state = shared.borrow();
                if state.queries != query {
                    break;
                }
                state.rows.clone()
            };
            if let Some(row) = rows.row_data(i) {
                rows.set_row_data(i, show_status(row, Some(result)));
            }
        }
    });
}

pub fn setup(ui: &MainWindow, data: &Path, selected: impl Fn() -> Option<Selected> + Clone + 'static) {
    let state = Rc::new(RefCell::new(State::default()));
    ui.set_servers(state.borrow().rows.clone().into());

    let (weak, shared, dir, current) = (ui.as_weak(), state.clone(), data.to_owned(), selected.clone());
    ui.on_server_action(move |action| {
        let Some(ui) = weak.upgrade() else { return };
        let instance = current();
        if action == ServerAction::Refresh {
            return refresh(&ui, &shared, &dir, instance);
        }
        let state = shared.borrow();
        // Minecraft writes the list, too.
        if instance.as_ref().is_none_or(|i| i.running) {
            ui.set_status_text("Close the game before changing its servers".into());
            return;
        }
        let row = ui.get_server_selected();
        let index = state.index(row);
        let server = match index {
            _ if action == ServerAction::Add => Server::default(),
            Some(i) => state.servers[i].clone(),
            None => return,
        };
        match action {
            ServerAction::Join => {
                drop(state);
                ui.set_join_server(server.address.as_str().into());
                ui.invoke_launch_selected();
            }
            ServerAction::Up | ServerAction::Down => {
                let other = if action == ServerAction::Up { row - 1 } else { row + 1 };
                let (Some(a), Some(b)) = (index, state.index(other)) else { return };
                let mut new = state.servers.clone();
                new.swap(a, b);
                match servers::save(Some(&dir), &state.instance, &state.servers, &new) {
                    Ok(()) => {
                        drop(state);
                        ui.set_server_selected(other);
                        refresh(&ui, &shared, &dir, instance);
                    }
                    Err(e) => ui.set_status_text(format!("{e:#}").into()),
                }
            }
            _ => {
                ui.set_server_dialog_action(action);
                ui.set_server_dialog_message(if action == ServerAction::Remove { "The server will be removed from the list." } else { "" }.into());
                ui.set_server_dialog_name(server.name.as_str().into());
                ui.set_server_dialog_address(server.address.as_str().into());
                ui.set_server_dialog_textures(TEXTURES.iter().position(|t| *t == server.accepts_textures).unwrap_or(0) as i32);
                ui.set_show_server_dialog(true);
            }
        }
    });

    let (weak, dir) = (ui.as_weak(), data.to_owned());
    ui.on_accept_server_dialog(move || {
        let Some(ui) = weak.upgrade() else { return };
        let shared = &state;
        let state = shared.borrow();
        let action = ui.get_server_dialog_action();
        let mut new = state.servers.clone();
        let index = state.index(ui.get_server_selected());
        if action == ServerAction::Remove {
            let Some(i) = index else { return };
            new.remove(i);
        } else {
            let (name, address) = (ui.get_server_dialog_name(), ui.get_server_dialog_address());
            if address.trim().is_empty() {
                ui.set_server_dialog_message("The server needs an address".into());
                return;
            }
            let i = match index {
                Some(i) if action == ServerAction::Edit => i,
                // Like Prism, after the selected one.
                _ => {
                    let i = index.map_or(new.len(), |i| i + 1);
                    new.insert(i, Server::default());
                    i
                }
            };
            let server = &mut new[i];
            server.name = if name.trim().is_empty() { "Minecraft Server" } else { name.trim() }.to_owned();
            server.address = address.trim().to_owned();
            server.accepts_textures = usize::try_from(ui.get_server_dialog_textures()).ok().and_then(|i| TEXTURES.get(i)).copied().unwrap_or_default();
        }
        match servers::save(Some(&dir), &state.instance, &state.servers, &new) {
            Ok(()) => {
                drop(state);
                ui.set_show_server_dialog(false);
                if action == ServerAction::Remove {
                    ui.set_server_selected(-1);
                }
                refresh(&ui, shared, &dir, selected());
            }
            Err(e) => ui.set_server_dialog_message(format!("{e:#}").into()),
        }
    });
}
