//! Desktop app (Slint, D-004): instances list, launch, live console.
//!
//! Thin front-end over `rl-engine`: the UI never duplicates business logic
//! (`ARCHITECTURE.md` §5) — it renders `rl-api` types and forwards commands.
//! Console lines arrive as parsed `rl-api::LogLine`s (the engine runs the
//! log4j/guess-level parsing; the GUI only colours them).

#![allow(missing_docs)]
slint::include_modules!();

mod accounts;
mod downloads;
mod create;
mod java;
mod manage;
mod screenshots;
mod servers;
mod settings;
mod worlds;
mod list;

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use slint::{ComponentHandle, Model, SharedString, VecModel};

use list::{build_rows, rebuild_rows, rows_of, Row};

/// Prism's default `ConsoleMaxLines`.
const CAP: usize = 100_000;

#[derive(Clone)]
enum PumpMsg {
    Row(ConsoleRow),
    Done { id: String, result: Result<i32, String> },
}

/// Default data-dir resolution for the GUI (`--dir` arg or portable/env).
fn data_dir_from_args() -> anyhow::Result<PathBuf> {
    let args: Vec<String> = std::env::args().collect();
    let dir_arg = args.iter().position(|a| a == "-d" || a == "--dir").and_then(|i| args.get(i + 1)).cloned();
    let exe_dir = std::env::current_exe()?.parent().map(Path::to_owned).unwrap_or_default();
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
    let env = |k: &str| std::env::var(k).ok();
    let resolved = rl_paths::resolve(&rl_paths::Inputs {
        os: rl_paths::Os::current(),
        app_name: "RustLauncher",
        dir_arg: dir_arg.as_deref().map(Path::new),
        root_path: &exe_dir,
        cwd: &std::env::current_dir()?,
        env: &env,
        exists: &|p: &Path| p.exists(),
        home: &home,
    });
    let data = resolved.path.canonicalize().unwrap_or(resolved.path);
    std::fs::create_dir_all(&data)?;
    Ok(data)
}

/// One instance as the UI shows it.
#[derive(Clone)]
struct Entry {
    id: String,
    selected: bool,
    label: String,
    status: Status,
}

#[derive(Clone, Copy, PartialEq)]
enum Status {
    Idle,
    Running,
    Crashed,
}

impl Status {
    fn text(self) -> &'static str {
        match self {
            Status::Idle => "Idle",
            Status::Running => "Running",
            Status::Crashed => "Crashed",
        }
    }
}

fn main() -> anyhow::Result<()> {
    let ui = MainWindow::new()?;
    let console: Rc<VecModel<ConsoleRow>> = Rc::new(VecModel::default());
    let console_view: Rc<VecModel<ConsoleRow>> = Rc::new(VecModel::default());
    ui.set_console(console.clone().into());
    ui.set_console_view(console_view.clone().into());
    let details: Rc<VecModel<DetailRow>> = Rc::new(VecModel::default());
    ui.set_details(details.clone().into());
    let mods: Rc<VecModel<crate::ModRow>> = Rc::new(VecModel::default());
    ui.set_mods(mods.clone().into());
    let resource_packs: Rc<VecModel<crate::PackRow>> = Rc::new(VecModel::default());
    ui.set_resource_packs(resource_packs.clone().into());
    let packs_dir: Rc<RefCell<Option<PathBuf>>> = Rc::new(RefCell::new(None));
    // mods folder of the selected instance (built lazily on selection)
    let mods_dir: Rc<RefCell<Option<PathBuf>>> = Rc::new(RefCell::new(None));

    let data = data_dir_from_args()?;
    let entries: Rc<RefCell<Vec<Entry>>> = Rc::new(RefCell::new(Vec::new()));
    let rows: Rc<RefCell<Vec<Row>>> = Rc::new(RefCell::new(Vec::new()));
    let collapsed: Rc<RefCell<HashSet<String>>> = Rc::new(RefCell::new(HashSet::new()));
    let groups_cache: Rc<RefCell<rl_instance::groups::GroupList>> = Rc::new(RefCell::new(Default::default()));

    // ---- console pump: drains lines pushed from the launch thread ----
    let (line_tx, line_rx) = std::sync::mpsc::channel::<PumpMsg>();
    let search: Rc<RefCell<String>> = Rc::new(RefCell::new(String::new()));
    {
        let console = console.clone();
        let console_view = console_view.clone();
        let weak = ui.as_weak();
        let entries = entries.clone();
        let rows = rows.clone();
        let search = search.clone();
        let _pump = slint::Timer::default();
        _pump.start(slint::TimerMode::Repeated, Duration::from_millis(50), move || {
            let mut done: Option<(String, Result<i32, String>)> = None;
            while let Ok(msg) = line_rx.try_recv() {
                match msg {
                    PumpMsg::Row(row) => {
                        console.push(row.clone());
                        let needle = search.borrow().clone();
                        if needle.is_empty() || row.text.contains(needle.as_str()) {
                            console_view.push(row);
                        }
                        // Prism's ConsoleMaxLines: trim from the front when
                        // the console grows past the cap.
                        let excess = console.row_count().saturating_sub(CAP);
                        if excess > 0 {
                            for _ in 0..excess {
                                console.remove(0);
                            }
                            for _ in 0..excess.min(console_view.row_count()) {
                                console_view.remove(0);
                            }
                            if let Some(ui) = weak.upgrade() {
                                ui.set_console_capped(true);
                            }
                        }
                    }
                    PumpMsg::Done { id, result } => done = Some((id, result)),
                }
            }
            if let (Some((id, result)), Some(ui)) = (done, weak.upgrade()) {
                ui.set_busy(false);
                {
                    let mut list = entries.borrow_mut();
                    if let Some(e) = list.iter_mut().find(|e| e.id == id) {
                        e.status = if result.is_ok() { Status::Idle } else { Status::Crashed };
                    }
                    rebuild_rows(&mut rows.borrow_mut(), &list);
                    ui.set_row_count(rows.borrow().len() as i32);
                    ui.set_instances(Rc::new(rows_of(&rows.borrow())).into());
                }
                ui.set_status_text(SharedString::from(match result {
                    Ok(code) => format!("Instance {id} exited with code {code}"),
                    Err(e) => format!("Instance {id}: {e}"),
                }));
                // The game may have changed them.
                ui.invoke_world_action(WorldAction::Refresh);
                ui.invoke_server_action(ServerAction::Refresh);
                ui.invoke_screenshot_action(ScreenshotAction::Refresh);
            }
        });
        std::mem::forget(_pump); // keep pumping for the whole run
    }

    // ---- (re)build the grouped list ----
    let rebuild = {
        let weak = ui.as_weak();
        let entries = entries.clone();
        let rows = rows.clone();
        let collapsed = collapsed.clone();
        let groups_cache = groups_cache.clone();
        let data = data.clone();
        move || {
            let mut list = discover(&data);
            for old in entries.borrow().iter() {
                if let Some(e) = list.iter_mut().find(|e| e.id == old.id) {
                    (e.selected, e.status) = (old.selected, old.status);
                }
            }
            *entries.borrow_mut() = list;
            let groups = rl_instance::groups::GroupList::load(&data, &data.join("instances"))
                .map(|(g, _)| g)
                .unwrap_or_default();
            *groups_cache.borrow_mut() = groups;
            *rows.borrow_mut() = build_rows(&entries.borrow(), &groups_cache.borrow(), &collapsed.borrow());
            if let Some(ui) = weak.upgrade() {
                ui.set_row_count(rows.borrow().len() as i32);
                ui.set_instances(Rc::new(rows_of(&rows.borrow())).into());
                ui.set_data_dir(SharedString::from(data.display().to_string()));
            }
        }
    };
    rebuild();
    accounts::setup(&ui, &data);
    let selected = {
        let entries = entries.clone();
        move || entries.borrow().iter().find(|e| e.selected).map(|e| downloads::Selected { id: e.id.clone(), name: e.label.clone(), running: e.status == Status::Running })
    };
    create::setup(&ui, &data, selected.clone());
    settings::setup(&ui, &data, selected.clone());
    java::setup(&ui, &data, selected.clone());
    worlds::setup(&ui, &data, selected.clone());
    servers::setup(&ui, &data, selected.clone());
    screenshots::setup(&ui, &data, selected.clone());
    downloads::setup(&ui, &data, selected.clone());

    // refresh the rows from the cached entries/groups (collapse toggles)
    let refresh_view = {
        let weak = ui.as_weak();
        let entries = entries.clone();
        let rows = rows.clone();
        let collapsed = collapsed.clone();
        let groups_cache = groups_cache.clone();
        move || {
            *rows.borrow_mut() = build_rows(&entries.borrow(), &groups_cache.borrow(), &collapsed.borrow());
            if let Some(ui) = weak.upgrade() {
                ui.set_row_count(rows.borrow().len() as i32);
                ui.set_instances(Rc::new(rows_of(&rows.borrow())).into());
            }
        }
    };

    // ---- selection ----
    // Shows this instance, or none.
    let select: manage::Select = {
        let weak = ui.as_weak();
        let rows = rows.clone();
        let entries = entries.clone();
        let details = details.clone();
        let mods = mods.clone();
        let mods_dir = mods_dir.clone();
        let resource_packs = resource_packs.clone();
        let packs_dir = packs_dir.clone();
        let data = data.clone();
        Rc::new(move |picked| {
            for e in entries.borrow_mut().iter_mut() {
                e.selected = Some(e.id.as_str()) == picked;
            }
            rebuild_rows(&mut rows.borrow_mut(), &entries.borrow());
            let new_rows = rows_of(&rows.borrow());
            let Some(ui) = weak.upgrade() else { return };
            ui.set_instances(Rc::new(new_rows).into());
            let game_root = picked.map(|id| rl_engine::game_root(&data.join("instances").join(id)));
            *mods_dir.borrow_mut() = game_root.as_ref().map(|r| r.join("mods"));
            *packs_dir.borrow_mut() = game_root.map(|r| r.join("resourcepacks"));
            if let Some(id) = picked {
                show_details(&ui, &details, &data, id);
                refresh_mods(&ui, &mods, &mods_dir);
                refresh_resource_packs(&ui, &resource_packs, &packs_dir);
            } else {
                details.set_vec(Vec::new());
                mods.set_vec(Vec::new());
                resource_packs.set_vec(Vec::new());
                ui.set_is_modpack(false);
                ui.set_has_mods(false);
                ui.set_has_resource_packs(false);
                ui.set_details_title("".into());
                ui.set_mods_title("Mods".into());
                ui.set_resource_packs_title("Resource Packs".into());
            }
            ui.invoke_world_action(WorldAction::Refresh);
            ui.invoke_server_action(ServerAction::Refresh);
            ui.invoke_screenshot_action(ScreenshotAction::Refresh);
        })
    };
    {
        let rows = rows.clone();
        let select = select.clone();
        ui.on_select(move |i| {
            let picked = rows.borrow().get(i as usize).and_then(|row| row.entry.as_ref().map(|e| e.id.clone()));
            if let Some(id) = picked {
                select(Some(&id));
            }
        });
    }
    {
        let rebuild = rebuild.clone();
        let select = select.clone();
        manage::setup(&ui, &data, selected, Rc::new(move |id| {
            rebuild();
            select(id);
        }));
    }

    // ---- refresh ----
    {
        let rebuild = rebuild.clone();
        let weak = ui.as_weak();
        let (entries, details, data) = (entries.clone(), details.clone(), data.clone());
        ui.on_refresh(move || {
            rebuild();
            if let Some(ui) = weak.upgrade() {
                let picked = entries.borrow().iter().find(|e| e.selected).map(|e| e.id.clone());
                match picked {
                    Some(id) => show_details(&ui, &details, &data, &id),
                    None => select(None),
                }
                ui.set_status_text(SharedString::from("Instance list refreshed"));
            }
        });
    }

    // ---- group collapse (header click) ----
    {
        let collapsed = collapsed.clone();
        let refresh_view = refresh_view.clone();
        let weak = ui.as_weak();
        ui.on_toggle_group(move |group| {
            let group = group.to_string();
            {
                let mut set = collapsed.borrow_mut();
                if set.contains(&group) { set.remove(&group); } else { set.insert(group.clone()); }
            }
            refresh_view();
            if let Some(ui) = weak.upgrade() {
                let state = if collapsed.borrow().contains(&group) { "collapsed" } else { "expanded" };
                ui.set_status_text(SharedString::from(format!("Group {group} {state}")));
            }
        });
    }

    // ---- mods tab ----
    {
        let mods_for_toggle = mods.clone();
        let mods_dir_for_toggle = mods_dir.clone();
        let weak = ui.as_weak();
        ui.on_toggle_mod(move |i| {
            // Model indices track the folder's sort order; toggle by position.
            let mods = mods_for_toggle.clone();
            let mods_dir = mods_dir_for_toggle.clone();
            let Some(dir) = mods_dir.borrow().clone() else { return };
            let mut folder = rl_resources::modfolder::ResourceFolder::new(&dir);
            if !folder.enable(i as usize, rl_resources::modfolder::EnableAction::Toggle) {
                if let Some(ui) = weak.upgrade() {
                    ui.set_status_text(SharedString::from("Could not toggle the mod"));
                }
                return;
            }
            if let Some(ui) = weak.upgrade() {
                refresh_mods(&ui, &mods, &mods_dir);
                ui.set_status_text(SharedString::from("Mod toggled"));
            }
        });
        let mods2 = mods.clone();
        let mods_dir2 = mods_dir.clone();
        let weak2 = ui.as_weak();
        ui.on_mods_refresh(move || {
            if let Some(ui) = weak2.upgrade() {
                refresh_mods(&ui, &mods2, &mods_dir2);
            }
        });
        let packs2 = resource_packs.clone();
        let packs2_dir = packs_dir.clone();
        let weak_p = ui.as_weak();
        ui.on_resource_packs_refresh(move || {
            if let Some(ui) = weak_p.upgrade() {
                refresh_resource_packs(&ui, &packs2, &packs2_dir);
            }
        });
    }

    // ---- console search ----
    {
        let console = console.clone();
        let console_view = console_view.clone();
        let search = search.clone();
        let weak = ui.as_weak();
        ui.on_console_search_edited(move |text| {
            let needle = text.to_string();
            *search.borrow_mut() = needle.clone();
            let all: Vec<ConsoleRow> = (0..console.row_count()).filter_map(|i| console.row_data(i)).collect();
            let matches: Vec<ConsoleRow> =
                all.into_iter().filter(|r| needle.is_empty() || r.text.contains(needle.as_str())).collect();
            let shown = matches.len();
            console_view.set_vec(matches);
            if let Some(ui) = weak.upgrade() {
                ui.set_console_filtered_info(SharedString::from(format!("{} / {} lines", shown, console.row_count())));
            }
        });
    }

    // ---- launch ----
    {
        let ui_handle = ui.clone_strong();
        let entries = entries.clone();
        let rows = rows.clone();
        ui.on_launch_selected(move || {
            let join = ui_handle.get_join_server();
            ui_handle.set_join_server("".into());
            let id = entries.borrow().iter().find(|e| e.selected).map(|e| e.id.clone());
            let Some(id) = id else {
                ui_handle.set_status_text(SharedString::from("No instance selected"));
                return;
            };
            ui_handle.set_busy(true);
            ui_handle.set_status_text(SharedString::from(format!("Launching {id}…")));
            {
                let mut list = entries.borrow_mut();
                if let Some(e) = list.iter_mut().find(|e| e.id == id) {
                    e.status = Status::Running;
                }
                rebuild_rows(&mut rows.borrow_mut(), &list);
            }
            ui_handle.set_instances(Rc::new(rows_of(&rows.borrow())).into());

            let player = accounts::player(&ui_handle);
            let mut opts = rl_engine::LaunchOptions {
                dir: Some(data.clone()),
                instance: id.clone(),
                player,
                net_offline: ui_handle.get_work_offline(),
                jars: None,
                join_server: (!join.is_empty()).then(|| join.into()),
            };
            let line_tx = line_tx.clone();
            let done_tx = line_tx.clone();
            std::thread::spawn(move || {
                let sink: std::sync::Arc<dyn rl_engine::EventSink> = std::sync::Arc::new(ChannelSink { tx: line_tx });
                let errors = sink.clone();
                let result = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
                    rl_engine::account::remember(opts.dir.as_deref(), &opts.player).await?;
                    // The chosen account is the default now; an instance may override it.
                    if matches!(opts.player, rl_engine::Player::Account(_)) || rl_engine::settings::account(opts.dir.as_deref(), &opts.instance)?.is_some() {
                        opts.player = rl_engine::Player::Account(None);
                    }
                    rl_engine::launch(opts, sink).await
                });
                let result = result.map_err(|e| format!("{e:#}"));
                if let Err(e) = &result {
                    errors.game_line(&id, rl_api::LogLine { text: format!("[launcher] error: {e}"), level: rl_api::MessageLevel::Error });
                }
                // The pump timer (event loop) applies the state on Done.
                let _ = done_tx.send(PumpMsg::Done { id, result });
            });
        });
    }

    ui.run()?;
    Ok(())
}

/// The mods tab: list the instance's `minecraft/mods` through the real
/// `ResourceFolder` model (classification, `.disabled` state, parsed
/// details from M18's zip scanner).
fn refresh_mods(ui: &MainWindow, mods: &Rc<VecModel<crate::ModRow>>, mods_dir: &Rc<RefCell<Option<PathBuf>>>) {
    let Some(dir) = mods_dir.borrow().clone() else { return };
    let rows = mod_rows(&dir);
    ui.set_has_mods(!rows.is_empty());
    ui.set_mods_title(SharedString::from(format!("Mods ({})", rows.len())));
    mods.set_vec(rows);
}

/// The mod rows as the GUI shows them: (name, kind, enabled, version, id).
/// Exposed pure for tests; `refresh_mods` renders them.
fn mod_rows(dir: &Path) -> Vec<crate::ModRow> {
    let folder = rl_resources::modfolder::ResourceFolder::new(dir);
    folder
        .resources()
        .iter()
        .map(|r| crate::ModRow {
            name: SharedString::from(r.file_name.as_str()),
            kind: SharedString::from(match r.kind {
                rl_resources::modfolder::ResourceKind::Folder => "folder",
                rl_resources::modfolder::ResourceKind::SingleFile => "file",
                rl_resources::modfolder::ResourceKind::ZipFile => "zip",
                rl_resources::modfolder::ResourceKind::LiteMod => "litemod",
                rl_resources::modfolder::ResourceKind::Unknown => "?",
            }),
            enabled: r.enabled,
            version: SharedString::from(r.details.as_ref().map(|d| d.version.clone()).unwrap_or_default()),
            id: SharedString::from(r.details.as_ref().map(|d| d.mod_id.clone()).unwrap_or_default()),
        })
        .collect()
}


/// The resource-packs tab: list the instance's `minecraft/resourcepacks`
/// through `rl_resources::resourcepack` (pack.mcmeta description/format).
fn refresh_resource_packs(ui: &MainWindow, packs: &Rc<VecModel<crate::PackRow>>, packs_dir: &Rc<RefCell<Option<PathBuf>>>) {
    let Some(dir) = packs_dir.borrow().clone() else { return };
    let rows: Vec<crate::PackRow> = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| !e.file_name().to_string_lossy().starts_with('.')) // `.index`
                .map(|e| e.path())
                .filter(|p| p.is_dir() || p.extension().is_some_and(|x| x == "zip"))
                .map(|p| {
                    let pack = rl_resources::resourcepack::process(&p);
                    crate::PackRow {
                        name: SharedString::from(pack.name.as_str()),
                        description: SharedString::from(pack.description.as_str()),
                        pack_format: pack.pack_format.unwrap_or(0) as i32,
                        has_shaders: pack.has_shaders,
                    }
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    ui.set_has_resource_packs(!rows.is_empty());
    ui.set_resource_packs_title(SharedString::from(format!("Resource Packs ({})", rows.len())));
    packs.set_vec(rows);
}

/// Instance details tab (`Query::InstanceDetails`): settings + components.
fn show_details(ui: &MainWindow, details: &Rc<VecModel<DetailRow>>, data: &Path, id: &str) {
    use rl_config::{DynamicDefaults, Flavor, GlobalSettings, InstanceSettings, SettingsFile};
    details.set_vec(Vec::new());
    ui.set_is_modpack(false);
    let Some(inst_dir) = data.join("instances").join(id).canonicalize().ok() else { return };

    ui.set_is_modpack(matches!(rl_instance::managed::read(&inst_dir), Ok(Some(p)) if p.kind == "modrinth"));

    let rows: Vec<DetailRow> = (|| -> Option<Vec<DetailRow>> {
        let global = GlobalSettings::new(
            SettingsFile::load(&data.join("prismlauncher.cfg"), Flavor::native()).ok()?,
            DynamicDefaults {
                console_font: "Monospace".into(),
                console_font_size: 11,
                max_mem_alloc: 4096,
                downloads_dir: String::new(),
                auto_java: false,
                jvisualvm_path: String::new(),
            },
        );
        let inst = InstanceSettings::new(SettingsFile::load(&inst_dir.join("instance.cfg"), Flavor::native()).ok()?);
        let mut out = vec![DetailRow { key: SharedString::from("id"), value: SharedString::from(id) }];
        // components from mmc-pack.json
        let pack: serde_json::Value = serde_json::from_slice(&std::fs::read(inst_dir.join("mmc-pack.json")).ok()?).ok()?;
        let mut comps = Vec::new();
        if let Some(arr) = pack.get("components").and_then(|v| v.as_array()) {
            for c in arr {
                let uid = c.get("uid").and_then(|v| v.as_str()).unwrap_or("?");
                let version = c.get("version").and_then(|v| v.as_str()).unwrap_or("?");
                comps.push(format!("{uid}@{version}"));
            }
        }
        out.push(DetailRow { key: SharedString::from("components"), value: SharedString::from(comps.join(", ")) });
        // the settings a user cares about (name, memory, java)
        for key in ["name", "MinMemAlloc", "MaxMemAlloc", "JavaPath", "JavaVersion", "lastLaunchTime", "totalTimePlayed"] {
            if let Ok(v) = inst.get(key, &global) {
                out.push(DetailRow { key: SharedString::from(key), value: SharedString::from(v.to_qstring()) });
            }
        }
        Some(out)
    })()
    .unwrap_or_default();
    details.set_vec(rows);
    ui.set_details_title(SharedString::from(format!("Instance {id}")));
}

/// The GUI's `EventSink`: console lines go through a channel into the event loop.
struct ChannelSink {
    tx: std::sync::mpsc::Sender<PumpMsg>,
}

impl ChannelSink {
    /// Every row is one line high.
    fn rows(&self, text: &str, level: i32) {
        for text in text.split('\n') {
            let _ = self.tx.send(PumpMsg::Row(ConsoleRow { text: text.into(), level }));
        }
    }
}

impl rl_engine::EventSink for ChannelSink {
    fn launcher_line(&self, text: String) {
        self.rows(&format!("[launcher] {text}"), 0);
    }
    fn game_line(&self, _instance: &str, line: rl_api::LogLine) {
        self.rows(&line.text, api_level_index(line.level));
    }
    fn crashed(&self, _instance: &str) {}
}

fn api_level_index(l: rl_api::MessageLevel) -> i32 {
    use rl_api::MessageLevel::*;
    match l {
        Unknown | StdOut | StdErr | Launcher => 0,
        Trace | Debug => 1,
        Info => 2,
        Message => 3,
        Warning => 4,
        Error => 5,
        Fatal => 6,
    }
}

/// Read every instance under the data dir (discovery + `name` from
/// `instance.cfg`; fresh launches have not happened in this process).
fn discover(data: &Path) -> Vec<Entry> {
    use rl_config::{DynamicDefaults, Flavor, GlobalSettings, InstanceSettings, SettingsFile};
    let global_file = match SettingsFile::load(&data.join("prismlauncher.cfg"), Flavor::native()) {
        Ok(f) => f,
        Err(_) => return Vec::new(),
    };
    let global = GlobalSettings::new(
        global_file,
        DynamicDefaults {
            console_font: "Monospace".into(),
            console_font_size: 11,
            max_mem_alloc: 4096,
            downloads_dir: String::new(),
            auto_java: false,
            jvisualvm_path: String::new(),
        },
    );
    let instance_dir = data.join("instances");
    let mut out = Vec::new();
    for d in rl_instance::discovery::discover(&[instance_dir]) {
        let cfg = d.path.join("instance.cfg");
        let Ok(inst) = SettingsFile::load(&cfg, Flavor::native()).map(InstanceSettings::new) else { continue };
        let name = inst.get("name", &global).map(|v| v.to_qstring()).unwrap_or_else(|_| d.id.clone());
        out.push(Entry { id: d.id, selected: false, label: name, status: Status::Idle });
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mod_rows_from_the_real_jars() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/mod-metadata");
        if !dir.join("fabric-api.jar").exists() {
            eprintln!("jars absent (tests/fixtures/mod-metadata/download.sh); skipping");
            return;
        }
        let rows = mod_rows(&dir);
        // 3 real jars + fabric.mod.json (loose file) + the extracted metadata files
        let api = rows.iter().find(|r| r.id == "fabric-api").unwrap();
        assert_eq!(api.name, "fabric-api.jar");
        assert_eq!(api.version, "0.166.2+26.3");
        assert!(api.enabled);
        let qsl = rows.iter().find(|r| r.id == "quilted_fabric_api").unwrap();
        assert_eq!(qsl.kind, "zip");
        let cloth = rows.iter().find(|r| r.id == "cloth_config").unwrap();
        assert_eq!(cloth.version, "11.1.136");
        // the loose fabric.mod.json is a plain file with no parsed details
        let loose = rows.iter().find(|r| r.name == "fabric.mod.json").unwrap();
        assert_eq!(loose.kind, "file");
        assert!(loose.id.is_empty());
    }
}
