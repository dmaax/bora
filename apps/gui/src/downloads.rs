//! The "Download…" and "Check for updates" dialogs: Modrinth and CurseForge,
//! over `bora_engine::resources`. CurseForge modpacks are resolved first;
//! their blocked files go through the blocked mods dialog
//! (`FlameCreationTask::idResolverSucceeded`), then they are installed.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use bora_engine::packs::Place;
use bora_engine::import::Request;
use bora_engine::blocked::HashType;
use bora_engine::flame::{Answers, Plan, Request as FlameRequest};
use bora_engine::resources::{Catalog, Created, Imported, Item, Kind, Project, Provider, Update, Version};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel, Weak};

use crate::accounts::block_on;
use crate::{MainWindow, PackAction, ProjectRow, UpdateRow, packs};

/// `ResourceAPI::SearchPageSize`
const PAGE: usize = 25;

#[derive(Default)]
struct State {
    /// Increased whenever the dialog opens: late answers for an earlier one are dropped.
    session: u64,
    place: Option<Place>,
    instance: String,
    query: String,
    projects: Vec<Project>,
    selected: Option<usize>,
    versions: Vec<Version>,
    /// Id of the installed modpack version.
    current: String,
    updates: Vec<Update>,
    provider: Provider,
}

impl State {
    fn kind(&self) -> Option<Kind> {
        self.place.as_ref().map(|p| p.kind)
    }
}

pub struct Selected {
    pub id: String,
    pub name: String,
    pub running: bool,
}

type Shared = Arc<Mutex<State>>;

/// Shows progress; callable from any thread.
type Report = Box<dyn Fn(String) + Send>;

/// Runs `work` on its own thread, then `done` in the event loop.
fn run<T: Send + 'static, F: Future<Output = anyhow::Result<T>>>(
    ui: &MainWindow,
    state: &Shared,
    data: &Path,
    work: impl FnOnce(Catalog, Report) -> F + Send + 'static,
    done: impl FnOnce(&MainWindow, &mut State, T) + Send + 'static,
) {
    let (session, place, instance, provider) = {
        let s = state.lock().unwrap();
        let Some(place) = s.place.clone() else { return };
        (s.session, place, s.instance.clone(), s.provider)
    };
    ui.set_download_busy(true);
    ui.set_download_message("".into());
    let (weak, state, data): (Weak<MainWindow>, Shared, PathBuf) = (ui.as_weak(), state.clone(), data.to_owned());
    let report: Report = Box::new({
        let (weak, state) = (weak.clone(), state.clone());
        move |text| {
            let state = state.clone();
            let _ = weak.upgrade_in_event_loop(move |ui| {
                ui.set_status_text(text.as_str().into());
                if state.lock().unwrap().session == session {
                    ui.set_download_message(text.into());
                }
            });
        }
    });
    let kind = place.kind;
    std::thread::spawn(move || {
        let result = block_on(async { work(Catalog::open_with(Some(&data), &instance, &place, provider)?, report).await });
        let _ = weak.upgrade_in_event_loop(move |ui| {
            // Even a failed installation may have added files.
            ui.invoke_mod_action(crate::ModAction::Refresh);
            ui.invoke_pack_action(PackAction::Refresh);
            if kind == Kind::Modpack {
                let status = ui.get_status_text();
                ui.invoke_refresh();
                ui.set_status_text(status);
            }
            let mut s = state.lock().unwrap();
            if let Err(e) = &result {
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
            details: if p.author.is_empty() { format!("{} downloads", p.downloads) } else { format!("{} · {} downloads", p.author, p.downloads) }.into(),
            description: p.description.split_whitespace().collect::<Vec<_>>().join(" ").into(),
        })
        .collect();
    ui.set_download_projects(ModelRc::new(VecModel::from(rows)));
    ui.set_download_can_load_more(page == PAGE);
    if s.projects.is_empty() {
        ui.set_download_message("Nothing found".into());
    }
}

fn select(ui: &MainWindow, s: &mut State, selected: Option<usize>, versions: Vec<Version>) {
    let names: Vec<SharedString> = versions
        .iter()
        .map(|v| {
            let name = if s.kind() == Some(Kind::Modpack) { &v.name } else { &v.number };
            let current = if v.id == s.current { " (current)" } else { "" };
            if v.release_type == "Release" { format!("{name}{current}").into() } else { format!("{name} [{}]{current}", v.release_type).into() }
        })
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
    run(ui, state, data, move |c, _| async move { c.search(&q, 0).await }, move |ui, s, found| {
        // ModrinthPage::triggerSearch: a "#id" search selects its one result
        let pick = query.starts_with('#') && found.len() == 1;
        s.query = query;
        let page = found.len();
        s.projects = found;
        select(ui, s, None, Vec::new());
        show(ui, s, page);
        if pick {
            let weak = ui.as_weak();
            // after the state lock of this callback is released
            slint::Timer::single_shot(std::time::Duration::ZERO, move || {
                if let Some(ui) = weak.upgrade() {
                    ui.invoke_download_pick(0);
                }
            });
        }
    });
}

thread_local! {
    /// The search the next "modpacks" dialog starts with.
    static MODPACK_TERM: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// `NewInstanceDialog` on the Modrinth page with `term` searched for (a
/// `modrinth://modpack/<id>` link: `#<id>`).
pub fn open_modpacks_with(ui: &MainWindow, term: &str) {
    MODPACK_TERM.set(term.to_owned());
    ui.invoke_open_modpacks();
}

/// Starts a new dialog for the instance.
fn begin(state: &Shared, place: Place, instance: String) {
    let mut s = state.lock().unwrap();
    let session = s.session + 1;
    *s = State { session, place: Some(place), instance, ..State::default() };
}

fn update_row(u: &Update) -> UpdateRow {
    let version = &u.item.version;
    let old = if u.old.is_empty() { "unknown" } else { &u.old };
    let kind = if version.release_type == "Release" { String::new() } else { format!(" [{}]", version.release_type) };
    UpdateRow {
        // As in Prism, disabled resources are not updated unless checked.
        checked: u.enabled,
        name: u.item.project.name.as_str().into(),
        versions: format!("{old} → {}{kind}", version.number).into(),
        changelog: version.changelog.as_str().into(),
    }
}

fn setup_updates(ui: &MainWindow, data: &Path, state: &Shared, packs: packs::Shared, selected_instance: impl Fn() -> Option<Selected> + 'static) {
    let (weak, shared, dir) = (ui.as_weak(), state.clone(), data.to_owned());
    ui.on_open_updates(move |mods| {
        let (Some(ui), Some(Selected { id, name, running })) = (weak.upgrade(), selected_instance()) else { return };
        let place = if mods { Kind::Mod.into() } else { packs::place(&packs) };
        ui.set_download_title(format!("Updates for {name} ({})", place.label()).into());
        begin(&shared, place, id);
        ui.set_update_rows(ModelRc::default());
        ui.set_show_updates(true);
        run(&ui, &shared, &dir, |c, _| async move { c.updates().await }, move |ui, s, check| {
            let mut message = Vec::new();
            if check.updates.is_empty() {
                message.push("No updates found.".to_owned());
            } else if running {
                message.push("The game is running: updating now may duplicate files or crash it.".to_owned());
            }
            let mut reasons: Vec<&str> = check.skipped.iter().map(|(_, reason)| *reason).collect();
            reasons.sort_unstable();
            reasons.dedup();
            for reason in reasons {
                let names: Vec<&str> = check.skipped.iter().filter(|(_, r)| *r == reason).map(|(name, _)| name.as_str()).collect();
                message.push(format!("Not checked, {reason}: {}.", names.join(", ")));
            }
            ui.set_download_message(message.join("\n").into());
            let rows: Vec<UpdateRow> = check.updates.iter().map(update_row).collect();
            ui.set_update_rows(ModelRc::new(VecModel::from(rows)));
            s.updates = check.updates;
        });
    });

    let (weak, shared, dir) = (ui.as_weak(), state.clone(), data.to_owned());
    ui.on_install_updates(move || {
        let Some(ui) = weak.upgrade() else { return };
        let rows = ui.get_update_rows();
        let items: Vec<Item> = shared.lock().unwrap().updates.iter().zip(rows.iter()).filter(|(_, row)| row.checked).map(|(u, _)| u.item.clone()).collect();
        if items.is_empty() {
            return;
        }
        run(&ui, &shared, &dir, move |c, _| async move { c.install(items).await }, |ui, s, names| {
            s.updates.clear();
            ui.set_update_rows(ModelRc::default());
            let text = SharedString::from(format!("Updated {}", names.join(", ")));
            ui.set_status_text(text.clone());
            ui.set_download_message(text);
        });
    });
}

fn show_empty(ui: &MainWindow, state: &Shared, place: Place, instance: String, updating: bool) {
    begin(state, place, instance);
    ui.set_download_provider(0);
    select(ui, &mut state.lock().unwrap(), None, Vec::new());
    ui.set_download_projects(ModelRc::default());
    ui.set_download_can_load_more(false);
    ui.set_download_updating(updating);
    ui.set_show_download(true);
}

/// Lists the versions of the modpack the instance comes from.
fn open_pack_update(ui: &MainWindow, state: &Shared, data: &Path, instance: Selected) {
    if instance.running {
        ui.set_status_text("Close the game before updating its modpack".into());
        return;
    }
    ui.set_download_title(format!("Update the modpack of {}", instance.name).into());
    show_empty(ui, state, Kind::Modpack.into(), instance.id, true);
    run(ui, state, data, |c, _| async move { c.managed_pack().await }, |ui, s, (project, versions, current)| {
        s.provider = project.provider;
        s.current = current;
        s.projects = vec![project];
        select(ui, s, Some(0), versions);
        show(ui, s, 0);
        ui.set_download_message(
            format!(
                "Your worlds and the mods you added are kept. The pack's settings replace yours; the replaced files are kept in the instance's {}/previous folder.",
                if s.provider == Provider::Flame { "flame" } else { "mrpack" }
            )
            .into(),
        );
    });
}

/// What to do with a resolved CurseForge pack.
enum Finish {
    Create(FlameRequest),
    Update,
}

/// `idResolverSucceeded` onwards: the blocked files (`BlockedModsDialog`,
/// sha1), then the instance is created or updated. Optional files are
/// installed disabled (D-049b). `import` = the import dialog asked.
fn flame_finish(ui: &MainWindow, state: &Shared, data: &Path, plan: Plan, finish: Finish, import: bool) {
    let blocked = plan.blocked_mods(&[]);
    let go = {
        let (weak, state, data) = (ui.as_weak(), state.clone(), data.to_owned());
        move |plan: Plan, blocked| {
            let Some(ui) = weak.upgrade() else { return };
            let answers = Answers { blocked, ..Answers::default() };
            let name = plan.manifest.name.clone();
            match finish {
                Finish::Create(request) => {
                    let work = move |c: Catalog, report: Report| async move {
                        report(format!("Installing {name}…"));
                        let pack = c.finish_flame(plan, &request, answers, &|done, total| report(format!("{name}: {done} of {total} files"))).await?;
                        let text = created(&pack);
                        report(text.clone());
                        Ok(text)
                    };
                    run(&ui, &state, &data, work, move |ui, _, text| {
                        if import {
                            ui.set_show_import(false);
                        }
                        ui.set_download_message(text.into());
                    });
                }
                Finish::Update => {
                    let version = plan.manifest.version.clone();
                    let work = move |c: Catalog, report: Report| async move {
                        report(format!("Updating {name}…"));
                        c.update_flame(plan, answers, &|done, total| report(format!("{name}: {done} of {total} files"))).await?;
                        let text = format!("Updated {name} to {version}");
                        report(text.clone());
                        Ok(text)
                    };
                    run(&ui, &state, &data, work, |ui, s, text| {
                        select(ui, s, Some(0), Vec::new());
                        ui.set_download_message(text.into());
                    });
                }
            }
        }
    };
    if blocked.is_empty() {
        // Called from `run`'s completion, which holds the state: start the
        // next step once that returned.
        slint::Timer::single_shot(std::time::Duration::ZERO, move || go(plan, Vec::new()));
        return;
    }
    ui.set_download_message("Waiting for the blocked files…".into());
    let text = "The following files are not available for download in third party launchers.\nYou will need to manually download them and add them to the instance.";
    let weak = ui.as_weak();
    crate::blocked::open(data, "Blocked mods found", text, blocked, HashType::Sha1, move |answer| match answer {
        Some(mods) => go(plan, mods),
        None => {
            if let Some(ui) = weak.upgrade() {
                ui.set_download_message("Cancelled.".into());
            }
        }
    });
}

fn created(pack: &Created) -> String {
    let note = match pack.optional {
        0 => String::new(),
        n => format!(" ({n} optional files are disabled)"),
    };
    format!("Created {}{note}", pack.name)
}

/// The files to agree to belong to one modpack file.
fn set_untrusted(ui: &MainWindow, files: Vec<String>) {
    let files: Vec<SharedString> = files.into_iter().map(Into::into).collect();
    ui.set_import_untrusted(ModelRc::new(VecModel::from(files)));
    ui.set_import_trusted(false);
}

fn setup_import(ui: &MainWindow, data: &Path, state: &Shared) {
    let (weak, shared) = (ui.as_weak(), state.clone());
    ui.on_open_import(move || {
        let Some(ui) = weak.upgrade() else { return };
        begin(&shared, Kind::Modpack.into(), String::new());
        ui.set_import_path("".into());
        ui.set_import_name("".into());
        ui.set_import_group("".into());
        set_untrusted(&ui, Vec::new());
        ui.set_download_busy(false);
        ui.set_download_message("".into());
        ui.set_show_import(true);
    });

    let weak = ui.as_weak();
    ui.on_import_path_edited(move || {
        if let Some(ui) = weak.upgrade() {
            set_untrusted(&ui, Vec::new());
            ui.set_download_message("".into());
        }
    });

    let weak = ui.as_weak();
    ui.on_import_browse(move || {
        let weak = weak.clone();
        let _ = slint::spawn_local(async move {
            let picked = rfd::AsyncFileDialog::new().set_title("Choose modpack").add_filter("Instance or modpack", &["zip", "mrpack"]).pick_file().await;
            if let (Some(file), Some(ui)) = (picked, weak.upgrade())
                && !ui.get_download_busy()
            {
                ui.set_import_path(file.path().to_string_lossy().as_ref().into());
                ui.invoke_import_path_edited();
            }
        });
    });

    let weak = ui.as_weak();
    ui.on_import_browse_folder(move || {
        let weak = weak.clone();
        let _ = slint::spawn_local(async move {
            let picked = rfd::AsyncFileDialog::new().set_title("Choose an instance folder").pick_folder().await;
            if let (Some(folder), Some(ui)) = (picked, weak.upgrade())
                && !ui.get_download_busy()
            {
                ui.set_import_path(folder.path().to_string_lossy().as_ref().into());
                ui.invoke_import_path_edited();
            }
        });
    });

    let (weak, shared, dir) = (ui.as_weak(), state.clone(), data.to_owned());
    ui.on_import_pack(move || {
        let Some(ui) = weak.upgrade() else { return };
        let request = Request {
            source: ui.get_import_path().trim().to_owned(),
            name: ui.get_import_name().into(),
            group: Some(ui.get_import_group().trim().to_owned()).filter(|g| !g.is_empty()),
            // Import can only be clicked once the user agreed to the list.
            approved: ui.get_import_untrusted().iter().map(Into::into).collect(),
        };
        // A CurseForge pack from a file is named after the file, as the others.
        let suggested = bora_engine::import::source(&request.source).map(|s| bora_engine::import::suggested_name(&s)).unwrap_or_default();
        let name = if request.name.trim().is_empty() { suggested } else { request.name.trim().to_owned() };
        let flame_request = FlameRequest { name, icon: String::new(), group: request.group.clone() };
        let work = move |c: Catalog, report: Report| async move {
            report("Importing…".into());
            let done = c
                .import(&request, &|done, total| report(if total == 0 { format!("Importing: {done} files") } else { format!("Importing: {done} of {total} files") }))
                .await?;
            report(match &done {
                Imported::Created(pack) => created(pack),
                Imported::Untrusted(_) => "The modpack was not imported yet: it needs your confirmation".into(),
                Imported::CurseForge(_) => "Resolved the CurseForge modpack".into(),
            });
            Ok(done)
        };
        let (shared2, dir2) = (shared.clone(), dir.clone());
        run(&ui, &shared, &dir, work, move |ui, _, done| match done {
            Imported::Created(_) => ui.set_show_import(false),
            Imported::Untrusted(files) => set_untrusted(ui, files),
            Imported::CurseForge(plan) => flame_finish(ui, &shared2, &dir2, *plan, Finish::Create(flame_request), true),
        });
    });
}

/// Opens the download dialog with the most relevant projects.
fn open(ui: &MainWindow, state: &Shared, data: &Path, place: Place, instance: String) {
    show_empty(ui, state, place, instance, false);
    search(ui, state, data, String::new());
}

pub fn setup(ui: &MainWindow, data: &Path, packs: packs::Shared, selected_instance: impl Fn() -> Option<Selected> + Clone + 'static) {
    let state = Shared::default();
    setup_updates(ui, data, &state, packs.clone(), selected_instance.clone());
    setup_import(ui, data, &state);

    let (weak, shared, dir) = (ui.as_weak(), state.clone(), data.to_owned());
    let selected = selected_instance.clone();
    ui.on_open_pack_update(move || {
        if let (Some(ui), Some(instance)) = (weak.upgrade(), selected()) {
            open_pack_update(&ui, &shared, &dir, instance);
        }
    });

    let (weak, shared, dir) = (ui.as_weak(), state.clone(), data.to_owned());
    ui.on_open_download(move |mods| {
        let (Some(ui), Some(Selected { id, name, .. })) = (weak.upgrade(), selected_instance()) else { return };
        let place = if mods { Kind::Mod.into() } else { packs::place(&packs) };
        ui.set_download_title(format!("Download for {name} ({})", place.label()).into());
        open(&ui, &shared, &dir, place, id);
    });

    let (weak, shared, dir) = (ui.as_weak(), state.clone(), data.to_owned());
    ui.on_open_modpacks(move || {
        let Some(ui) = weak.upgrade() else { return };
        ui.set_download_title("Create an instance from a modpack".into());
        let term = MODPACK_TERM.take();
        show_empty(&ui, &shared, Kind::Modpack.into(), String::new(), false);
        search(&ui, &shared, &dir, term);
    });

    let (weak, shared, dir) = (ui.as_weak(), state.clone(), data.to_owned());
    ui.on_download_provider_changed(move || {
        let Some(ui) = weak.upgrade() else { return };
        shared.lock().unwrap().provider = if ui.get_download_provider() == 1 { Provider::Flame } else { Provider::Modrinth };
        select(&ui, &mut shared.lock().unwrap(), None, Vec::new());
        ui.set_download_projects(ModelRc::default());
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
        run(&ui, &shared, &dir, move |c, _| async move { c.search(&query, offset).await }, |ui, s, found| {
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
        run(&ui, &shared, &dir, move |c, _| async move { c.versions(&id).await }, move |ui, s, versions| {
            if versions.is_empty() {
                ui.set_download_message("No version fits this instance".into());
            }
            select(ui, s, Some(index), versions);
        });
    });

    let (weak, shared, dir) = (ui.as_weak(), state, data.to_owned());
    ui.on_download_install(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let (kind, chosen) = {
            let s = shared.lock().unwrap();
            (s.kind(), s.selected.and_then(|p| s.projects.get(p)).cloned().zip(s.versions.get(i as usize).cloned()))
        };
        let Some((project, version)) = chosen else { return };
        if kind == Some(Kind::Modpack) && project.provider == Provider::Flame {
            let updating = ui.get_download_updating();
            let work = move |c: Catalog, report: Report| async move {
                report(format!("Downloading {}…", project.name));
                c.prepare_flame(&project, &version).await
            };
            let (shared2, dir2) = (shared.clone(), dir.clone());
            run(&ui, &shared, &dir, work, move |ui, _, plan| {
                let finish = if updating { Finish::Update } else { Finish::Create(FlameRequest::default()) };
                flame_finish(ui, &shared2, &dir2, plan, finish, false);
            });
            return;
        }
        if kind == Some(Kind::Modpack) && ui.get_download_updating() {
            let work = move |c: Catalog, report: Report| async move {
                report(format!("Downloading {}…", project.name));
                c.update_pack(&version, &|done, total| report(format!("{}: {done} of {total} files", project.name))).await?;
                let text = format!("Updated {} to {}", project.name, version.name);
                report(text.clone());
                Ok(text)
            };
            run(&ui, &shared, &dir, work, |ui, s, text| {
                // Reopen to update again.
                select(ui, s, Some(0), Vec::new());
                ui.set_download_message(text.into());
            });
            return;
        }
        if kind == Some(Kind::Modpack) {
            let work = move |c: Catalog, report: Report| async move {
                report(format!("Downloading {}…", project.name));
                let pack = c.install_pack(&project, &version, &|done, total| report(format!("{}: {done} of {total} files", project.name))).await?;
                let text = created(&pack);
                report(text.clone());
                Ok(text)
            };
            run(&ui, &shared, &dir, work, |ui, _, text| ui.set_download_message(text.into()));
            return;
        }
        run(&ui, &shared, &dir, move |c, _| async move { c.install(vec![Item { project, version }]).await }, |ui, _, names| {
            let text = SharedString::from(format!("Installed {}", names.join(", ")));
            ui.set_status_text(text.clone());
            ui.set_download_message(text);
        });
    });
}
