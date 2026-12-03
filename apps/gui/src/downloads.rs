//! The "Download…" dialog: Modrinth search and installation, over
//! `rl_engine::resources`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rl_engine::resources::{Catalog, Kind, Project, Version};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel, Weak};

use crate::accounts::block_on;
use crate::{MainWindow, ProjectRow};

/// `ResourceAPI::SearchPageSize`
const PAGE: usize = 25;

#[derive(Default)]
struct State {
    /// Increased whenever the dialog opens: late answers for an earlier one are dropped.
    session: u64,
    kind: Option<Kind>,
    instance: String,
    query: String,
    projects: Vec<Project>,
    selected: Option<usize>,
    versions: Vec<Version>,
}

type Shared = Arc<Mutex<State>>;

/// Runs `work` on its own thread, then `done` in the event loop.
fn run<T: Send + 'static, F: Future<Output = anyhow::Result<T>>>(
    ui: &MainWindow,
    state: &Shared,
    data: &Path,
    work: impl FnOnce(Catalog) -> F + Send + 'static,
    done: impl FnOnce(&MainWindow, &mut State, T) + Send + 'static,
) {
    let (session, kind, instance) = {
        let s = state.lock().unwrap();
        let Some(kind) = s.kind else { return };
        (s.session, kind, s.instance.clone())
    };
    ui.set_download_busy(true);
    ui.set_download_message("".into());
    let (weak, state, data): (Weak<MainWindow>, Shared, PathBuf) = (ui.as_weak(), state.clone(), data.to_owned());
    std::thread::spawn(move || {
        let result = block_on(async { work(Catalog::open(Some(&data), &instance, kind)?).await });
        let _ = weak.upgrade_in_event_loop(move |ui| {
            // Even a failed installation may have added files.
            ui.invoke_mods_refresh();
            ui.invoke_resource_packs_refresh();
            let mut s = state.lock().unwrap();
            if let Err(e) = &result
                && (s.session != session || !ui.get_show_download())
            {
                ui.set_status_text(format!("{e:#}").into());
            }
            if s.session != session {
                return;
            }
            ui.set_download_busy(false);
            match result {
                Ok(v) => done(&ui, &mut s, v),
                Err(e) => ui.set_download_message(format!("{e:#}").into()),
            }
        });
    });
}

fn show(ui: &MainWindow, s: &State, page: usize) {
    let rows: Vec<ProjectRow> = s
        .projects
        .iter()
        .map(|p| ProjectRow {
            name: p.name.as_str().into(),
            details: format!("{} · {} downloads", p.author, p.downloads).into(),
            description: p.description.as_str().into(),
        })
        .collect();
    ui.set_download_projects(ModelRc::new(VecModel::from(rows)));
    ui.set_download_can_load_more(page == PAGE);
    if s.projects.is_empty() {
        ui.set_download_message("Nothing found for this instance's version and loader".into());
    }
}

fn select(ui: &MainWindow, s: &mut State, selected: Option<usize>, versions: Vec<Version>) {
    let names: Vec<SharedString> = versions
        .iter()
        .map(|v| if v.release_type == "Release" { v.number.as_str().into() } else { format!("{} [{}]", v.number, v.release_type).into() })
        .collect();
    s.selected = selected;
    s.versions = versions;
    ui.set_download_selected(selected.map_or(-1, |i| i as i32));
    ui.set_download_versions(ModelRc::new(VecModel::from(names)));
    // The ComboBox keeps its index when the model changes: back to the newest.
    ui.set_download_version(0);
}

fn search(ui: &MainWindow, state: &Shared, data: &Path, query: String) {
    let q = query.clone();
    run(ui, state, data, move |c| async move { c.search(&q, 0).await }, move |ui, s, found| {
        s.query = query;
        let page = found.len();
        s.projects = found;
        select(ui, s, None, Vec::new());
        show(ui, s, page);
    });
}

pub fn setup(ui: &MainWindow, data: &Path, selected_instance: impl Fn() -> Option<(String, String)> + 'static) {
    let state = Shared::default();

    let (weak, shared, dir) = (ui.as_weak(), state.clone(), data.to_owned());
    ui.on_open_download(move |mods| {
        let (Some(ui), Some((instance, name))) = (weak.upgrade(), selected_instance()) else { return };
        ui.set_download_title(format!("Download {} for {name}", if mods { "mods" } else { "resource packs" }).into());
        {
            let mut s = shared.lock().unwrap();
            let session = s.session + 1;
            *s = State { session, kind: Some(if mods { Kind::Mod } else { Kind::ResourcePack }), instance, ..State::default() };
            select(&ui, &mut s, None, Vec::new());
        }
        ui.set_download_projects(ModelRc::default());
        ui.set_download_can_load_more(false);
        ui.set_show_download(true);
        search(&ui, &shared, &dir, String::new());
    });

    let (weak, shared, dir) = (ui.as_weak(), state.clone(), data.to_owned());
    ui.on_download_search(move |query| {
        if let Some(ui) = weak.upgrade() {
            search(&ui, &shared, &dir, query.trim().to_owned());
        }
    });

    let (weak, shared, dir) = (ui.as_weak(), state.clone(), data.to_owned());
    ui.on_download_load_more(move || {
        let Some(ui) = weak.upgrade() else { return };
        let (query, offset) = {
            let s = shared.lock().unwrap();
            (s.query.clone(), s.projects.len())
        };
        run(&ui, &shared, &dir, move |c| async move { c.search(&query, offset).await }, |ui, s, found| {
            let page = found.len();
            s.projects.extend(found);
            show(ui, s, page);
        });
    });

    let (weak, shared, dir) = (ui.as_weak(), state.clone(), data.to_owned());
    ui.on_download_pick(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let index = i as usize;
        let Some(id) = shared.lock().unwrap().projects.get(index).map(|p| p.id.clone()) else { return };
        run(&ui, &shared, &dir, move |c| async move { c.versions(&id).await }, move |ui, s, versions| {
            if versions.is_empty() {
                ui.set_download_message("No version fits this instance".into());
            }
            select(ui, s, Some(index), versions);
        });
    });

    let (weak, shared, dir) = (ui.as_weak(), state, data.to_owned());
    ui.on_download_install(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let chosen = {
            let s = shared.lock().unwrap();
            s.selected.and_then(|p| s.projects.get(p)).cloned().zip(s.versions.get(i as usize).cloned())
        };
        let Some((project, version)) = chosen else { return };
        run(&ui, &shared, &dir, move |c| async move { c.install(project, version).await }, |ui, _, names| {
            let text = SharedString::from(format!("Installed {}", names.join(", ")));
            ui.set_status_text(text.clone());
            ui.set_download_message(text);
        });
    });
}
