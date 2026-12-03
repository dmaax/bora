//! The servers tab, over `rl_engine::servers`.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use rl_engine::servers::{self, AcceptsTextures, Server};
use slint::{ComponentHandle, ModelRc, VecModel};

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
}

impl State {
    /// The index in `servers` of a row.
    fn index(&self, row: i32) -> Option<usize> {
        let visible = self.servers.iter().enumerate().filter(|(_, s)| !s.hidden());
        visible.map(|(i, _)| i).nth(usize::try_from(row).ok()?)
    }
}

fn refresh(ui: &MainWindow, state: &mut State, dir: &Path, instance: Option<Selected>) {
    let id = instance.map(|i| i.id).unwrap_or_default();
    if state.instance != id {
        ui.set_server_selected(-1);
    }
    let result = if id.is_empty() { Ok(Vec::new()) } else { servers::list(Some(dir), &id) };
    let failed = result.as_ref().err().map(|e| format!("{e:#}"));
    state.servers = result.unwrap_or_default();
    state.instance = id;
    let row = |s: &Server| ServerRow { name: s.name.as_str().into(), address: s.address.as_str().into() };
    let rows: Vec<_> = state.servers.iter().filter(|s| !s.hidden()).map(row).collect();
    let empty = if rows.is_empty() && !state.instance.is_empty() { "No servers" } else { "" };
    ui.set_servers_message(failed.unwrap_or_else(|| empty.into()).into());
    ui.set_servers(ModelRc::new(VecModel::from(rows)));
}

pub fn setup(ui: &MainWindow, data: &Path, selected: impl Fn() -> Option<Selected> + Clone + 'static) {
    let state = Rc::new(RefCell::new(State::default()));

    let (weak, shared, dir, current) = (ui.as_weak(), state.clone(), data.to_owned(), selected.clone());
    ui.on_server_action(move |action| {
        let Some(ui) = weak.upgrade() else { return };
        let mut state = shared.borrow_mut();
        let instance = current();
        if action == ServerAction::Refresh {
            return refresh(&ui, &mut state, &dir, instance);
        }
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
                        ui.set_server_selected(other);
                        refresh(&ui, &mut state, &dir, instance);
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
        let mut state = state.borrow_mut();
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
                ui.set_show_server_dialog(false);
                if action == ServerAction::Remove {
                    ui.set_server_selected(-1);
                }
                refresh(&ui, &mut state, &dir, selected());
            }
            Err(e) => ui.set_server_dialog_message(format!("{e:#}").into()),
        }
    });
}
