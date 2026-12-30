//! Desktop app (Slint, D-004): instances list, launch, live console.
//!
//! Thin front-end over `bora-engine`: the UI never duplicates business logic
//! (`ARCHITECTURE.md` §5) — it renders `bora-api` types and forwards commands.
//! Console lines arrive as parsed `bora-api::LogLine`s (the engine runs the
//! log4j/guess-level parsing; the GUI only colours them).

#![allow(missing_docs)]
// a window, no console (Prism: add_executable(… WIN32 …))
#![cfg_attr(windows, windows_subsystem = "windows")]
slint::include_modules!();

mod accounts;
mod appearance;
mod blocked;
mod components;
mod console;
mod downloads;
mod drop;
mod create;
mod export;
mod forward;
mod ftb;
mod i18n;
mod icons;
mod java;
mod lifecycle;
mod manage;
mod menus;
mod migrate;
mod mods;
mod notes;
mod other_logs;
mod packs;
mod paste;
mod screenshots;
mod servers;
mod settings;
mod technic;
mod tools;
mod updater;
mod urls;
mod atlauncher;
mod shortcut;
mod setup_wizard;
mod startup;
mod worlds;
mod list;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use slint::{ComponentHandle, Model, SharedString, VecModel};

use list::{build_rows, rebuild_rows, Row};

enum PumpMsg {
    Row { id: String, row: ConsoleRow },
    Done { id: String, result: Result<i32, String> },
    /// The launch task failed (`LaunchTask::emitFailed`).
    Crashed(String),
    /// A message box of the launch.
    Ask(bora_engine::Question, tokio::sync::oneshot::Sender<bora_engine::Answer>),
    AskText(bora_engine::TextQuestion, tokio::sync::oneshot::Sender<Option<String>>),
    /// CloseAfterLaunch: hide the main window, show it again.
    Close,
    Show,
    /// QuitAfterGameStop
    Quit,
}

/// Default data-dir resolution for the GUI (`--dir` arg or portable/env).
fn data_dir_from_args() -> anyhow::Result<PathBuf> {
    let args: Vec<String> = std::env::args().collect();
    let dir_arg = args.iter().position(|a| a == "-d" || a == "--dir").and_then(|i| args.get(i + 1)).cloned();
    let exe_dir = std::env::current_exe()?.parent().map(Path::to_owned).unwrap_or_default();
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
    let env = |k: &str| std::env::var(k).ok();
    let read = |p: &Path| std::fs::read_to_string(p).ok();
    let resolved = bora_paths::follow_location(
        bora_paths::resolve(&bora_paths::Inputs {
            os: bora_paths::Os::current(),
            app_name: "Bora",
            dir_arg: dir_arg.as_deref().map(Path::new),
            root_path: &exe_dir,
            cwd: &std::env::current_dir()?,
            env: &env,
            exists: &|p: &Path| p.exists(),
            home: &home,
        }),
        &read,
    );
    let data = bora_paths::canonical(&resolved.path).unwrap_or(resolved.path);
    std::fs::create_dir_all(&data)?;
    Ok(data)
}

/// One instance as the UI shows it.
#[derive(Clone)]
struct Entry {
    id: String,
    selected: bool,
    label: String,
    icon_key: String,
    status: Status,
}

/// The "Instance" tab (`current-tab`).
const INSTANCE_TAB: i32 = 6;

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
    // PLAT-04: a second start forwards its command to the first and exits
    let peer = {
        let args: Vec<String> = std::env::args().collect();
        let launch = startup::parse(&args).map_err(anyhow::Error::msg)?;
        forward::claim(&data_dir_from_args()?, launch.as_ref(), &startup::imports(&args))
    };
    let ui = MainWindow::new()?;
    let details: Rc<VecModel<DetailRow>> = Rc::new(VecModel::default());
    ui.set_details(details.clone().into());

    let entries: Rc<RefCell<Vec<Entry>>> = Rc::new(RefCell::new(Vec::new()));
    let rows: Rc<RefCell<Vec<Row>>> = Rc::new(RefCell::new(Vec::new()));
    let groups_cache: Rc<RefCell<bora_instance::groups::GroupList>> = Rc::new(RefCell::new(Default::default()));

    // ---- console pump: drains lines pushed from the launch thread ----
    let (line_tx, line_rx) = std::sync::mpsc::channel::<PumpMsg>();
    let startup = startup::parse(&std::env::args().collect::<Vec<_>>()).map_err(anyhow::Error::msg)?;
    let data = data_dir_from_args()?;
    // createSetupWizard decides before the translations index can set Language.
    let wizard = setup_wizard::plan(&data);
    // Application.cpp: the launcher's log, before anything else is done.
    bora_engine::applog::init(&data)?;
    bora_engine::applog::info(&format!("Bora {}", env!("CARGO_PKG_VERSION")));
    bora_engine::applog::info(&format!("Data dir: {}", data.display()));
    bora_engine::applog::info("<> Paths set.");
    let icons: icons::Shared = Rc::new(RefCell::new(icons::Icons::load(&data)));
    let console = console::setup(&ui, &data);
    let life = {
        let entries = entries.clone();
        let selected = move || entries.borrow().iter().find(|e| e.selected).map(|e| downloads::Selected { id: e.id.clone(), name: e.label.clone(), running: e.status == Status::Running });
        lifecycle::setup(&ui, &data, Rc::new(selected))
    };
    lifecycle::refresh(&ui, &life, None);
    {
        let console = console.clone();
        let weak = ui.as_weak();
        let entries = entries.clone();
        let rows = rows.clone();
        let icons = icons.clone();
        let life = life.clone();
        let _pump = slint::Timer::default();
        _pump.start(slint::TimerMode::Repeated, Duration::from_millis(50), move || {
            let Some(ui) = weak.upgrade() else { return };
            let mut done = Vec::new();
            let mut lines: Vec<(String, ConsoleRow)> = Vec::new();
            while let Ok(msg) = line_rx.try_recv() {
                match msg {
                    PumpMsg::Row { id, row } => lines.push((id, row)),
                    PumpMsg::Done { id, result } => done.push((id, result)),
                    PumpMsg::Crashed(id) => lifecycle::crashed(&life, &id),
                    PumpMsg::Ask(question, reply) => lifecycle::ask_for_launch(&ui, &life, question, reply),
                    PumpMsg::AskText(question, reply) => accounts::ask_text(&ui, question, reply),
                    PumpMsg::Close => lifecycle::close_windows(&ui, &life),
                    PumpMsg::Show => lifecycle::show_window(&ui, &life),
                    PumpMsg::Quit => lifecycle::quit(),
                }
            }
            for group in lines.chunk_by(|a, b| a.0 == b.0) {
                console::push(&console, &group[0].0, group.iter().map(|(_, row)| row.clone()));
            }
            for (id, result) in done {
                let crashed = lifecycle::has_crashed(&life, &id);
                lifecycle::finished(&life, &id);
                console::finished(&ui, &console, &id, result.is_ok());
                match &result {
                    Ok(code) => bora_engine::applog::info(&format!("Instance {id} exited with code {code}")),
                    Err(e) => bora_engine::applog::warning(&format!("Instance {id}: {e}")),
                }
                {
                    let mut list = entries.borrow_mut();
                    if let Some(e) = list.iter_mut().find(|e| e.id == id) {
                        e.status = if crashed { Status::Crashed } else { Status::Idle };
                    }
                    rebuild_rows(&mut rows.borrow_mut(), &list);
                    ui.set_row_count(rows.borrow().len() as i32);
                    list::show(&ui, &rows.borrow(), &mut icons.borrow_mut());
                    let picked = list.iter().find(|e| e.selected).map(|e| e.id.clone());
                    lifecycle::refresh(&ui, &life, picked.as_deref());
                }
                ui.set_status_text(SharedString::from(match result {
                    Ok(code) => format!("Instance {id} exited with code {code}"),
                    Err(e) => format!("Instance {id}: {e}"),
                }));
                // The game may have changed them.
                ui.invoke_world_action(WorldAction::Refresh);
                ui.invoke_server_action(ServerAction::Refresh);
                ui.invoke_mod_action(ModAction::Refresh);
                ui.invoke_pack_action(PackAction::Refresh);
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
        let groups_cache = groups_cache.clone();
        let data = data.clone();
        let icons = icons.clone();
        move || {
            let mut list = discover(&data);
            for old in entries.borrow().iter() {
                if let Some(e) = list.iter_mut().find(|e| e.id == old.id) {
                    (e.selected, e.status) = (old.selected, old.status);
                }
            }
            *entries.borrow_mut() = list;
            let groups = bora_instance::groups::GroupList::load(&data, &data.join("instances"))
                .map(|(g, _)| g)
                .unwrap_or_default();
            *groups_cache.borrow_mut() = groups;
            let Some(ui) = weak.upgrade() else { return };
            *rows.borrow_mut() = build_rows(&entries.borrow(), &groups_cache.borrow(), &ui.get_instance_filter());
            ui.set_row_count(rows.borrow().len() as i32);
            list::show(&ui, &rows.borrow(), &mut icons.borrow_mut());
            ui.set_data_dir(SharedString::from(data.display().to_string()));
        }
    };
    rebuild();
    appearance::setup(&ui, &data);
    appearance::watch_system(&ui);
    drop::setup(&ui);
    accounts::setup(&ui, &data);
    let selected = {
        let entries = entries.clone();
        move || entries.borrow().iter().find(|e| e.selected).map(|e| downloads::Selected { id: e.id.clone(), name: e.label.clone(), running: e.status == Status::Running })
    };
    create::setup(&ui, &data, selected.clone());
    settings::setup(&ui, &data, selected.clone());
    java::setup(&ui, &data, selected.clone());
    components::setup(&ui, &data, selected.clone());
    other_logs::setup(&ui, &data, selected.clone());
    paste::setup(&ui);
    worlds::setup(&ui, &data, selected.clone());
    servers::setup(&ui, &data, selected.clone());
    screenshots::setup(&ui, &data, selected.clone());
    mods::setup(&ui, &data, selected.clone());
    export::setup(&ui, &data, selected.clone());
    let packs = packs::setup(&ui, &data, selected.clone());
    downloads::setup(&ui, &data, packs, selected.clone());
    migrate::setup(&ui, &data);
    technic::setup(&ui, &data);
    atlauncher::setup(&ui, &data);
    ftb::setup(&ui, &data);

    // refresh the rows from the cached entries/groups (collapse toggles)
    let refresh_view = {
        let weak = ui.as_weak();
        let entries = entries.clone();
        let rows = rows.clone();
        let groups_cache = groups_cache.clone();
        let icons = icons.clone();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            *rows.borrow_mut() = build_rows(&entries.borrow(), &groups_cache.borrow(), &ui.get_instance_filter());
            ui.set_row_count(rows.borrow().len() as i32);
            list::show(&ui, &rows.borrow(), &mut icons.borrow_mut());
        }
    };

    // ---- selection ----
    // Shows this instance, or none.
    let notes = notes::setup(&ui, &data);
    let select: manage::Select = {
        let weak = ui.as_weak();
        let rows = rows.clone();
        let entries = entries.clone();
        let details = details.clone();
        let data = data.clone();
        let icons = icons.clone();
        let (console, life) = (console.clone(), life.clone());
        Rc::new(move |picked| {
            // Only instances that exist can be selected.
            let picked = picked.filter(|id| entries.borrow().iter().any(|e| e.id == *id));
            for e in entries.borrow_mut().iter_mut() {
                e.selected = Some(e.id.as_str()) == picked;
            }
            rebuild_rows(&mut rows.borrow_mut(), &entries.borrow());
            let Some(ui) = weak.upgrade() else { return };
            list::show(&ui, &rows.borrow(), &mut icons.borrow_mut());
            // MainWindow::instanceChanged: remembered for the next start ("" = none).
            if let Err(e) = bora_engine::instances::set_selected(Some(&data), picked.unwrap_or_default()) {
                ui.set_status_text(format!("{e:#}").into());
            }
            notes.show(&ui, picked);
            console::show(&ui, &console, picked);
            lifecycle::refresh(&ui, &life, picked);
            if let Some(id) = picked {
                show_details(&ui, &details, &data, id);
                let key = entries.borrow().iter().find(|e| e.id == id).map(|e| e.icon_key.clone()).unwrap_or_default();
                ui.set_details_icon(icons.borrow_mut().image(&key));
            } else {
                details.set_vec(Vec::new());
                ui.set_is_modpack(false);
                ui.set_details_title("".into());
            }
            ui.invoke_mod_action(ModAction::Refresh);
            ui.invoke_world_action(WorldAction::Refresh);
            ui.invoke_server_action(ServerAction::Refresh);
            ui.invoke_pack_action(PackAction::Refresh);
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
    shortcut::setup(&ui, &data, selected.clone(), icons.clone());
    let kill: menus::Kill = {
        let (weak, life, picked) = (ui.as_weak(), life.clone(), selected.clone());
        Rc::new(move || {
            if let (Some(ui), Some(instance)) = (weak.upgrade(), picked()) {
                lifecycle::kill(&ui, &life, &instance.id);
            }
        })
    };
    menus::setup(&ui, &data, selected.clone(), kill, Rc::new(rebuild.clone()));
    i18n::setup(&ui, &data);
    tools::setup(&ui, &data);
    updater::setup(&ui, &data);
    {
        let rebuild = rebuild.clone();
        let select = select.clone();
        let changed: manage::Select = Rc::new(move |id| {
            rebuild();
            select(id);
        });
        manage::setup(&ui, &data, selected, changed.clone());
        let entries = entries.clone();
        let current: icons::Current = Rc::new(move || entries.borrow().iter().find(|e| e.selected).map(|e| (e.id.clone(), e.label.clone(), e.icon_key.clone())));
        icons::setup(&ui, &data, icons.clone(), current, changed);
    }

    // ---- the selection of the last run (MainWindow: setSelectedInstanceById) ----
    if let Ok(view) = bora_engine::instances::view(Some(&data))
        && !view.selected.is_empty()
        && entries.borrow().iter().any(|e| e.id == view.selected)
    {
        select(Some(&view.selected));
    }

    // for --launch, at the end
    let (startup_select, startup_data) = (select.clone(), data.clone());

    // ---- search box ----
    ui.on_filter_instances(refresh_view.clone());

    // ---- keyboard: up/down ----
    {
        let (rows, select) = (rows.clone(), select.clone());
        ui.on_move_selection(move |step| {
            let ids: Vec<String> = rows.borrow().iter().filter_map(|r| r.entry.as_ref().map(|e| e.id.clone())).collect();
            let current = rows.borrow().iter().filter_map(|r| r.entry.as_ref()).position(|e| e.selected);
            let next = match current {
                Some(i) => i.saturating_add_signed(step as isize).min(ids.len().saturating_sub(1)),
                None => 0,
            };
            if let Some(id) = ids.get(next) {
                select(Some(id));
            }
        });
    }

    // ---- double-click / Enter (MainWindow::instanceActivated) ----
    {
        let (weak, rows, select, data) = (ui.as_weak(), rows.clone(), select.clone(), data.clone());
        ui.on_activate(move |i| {
            let Some(ui) = weak.upgrade() else { return };
            if i >= 0 {
                let picked = rows.borrow().get(i as usize).and_then(|r| r.entry.as_ref().map(|e| e.id.clone()));
                let Some(id) = picked else { return };
                select(Some(&id));
            }
            if ui.get_details_title().is_empty() {
                return;
            }
            // EditInstanceOnDoubleClick: the instance window; here, its tab (D-033).
            if bora_engine::instances::view(Some(&data)).is_ok_and(|v| v.edit_on_double_click) {
                ui.set_current_tab(INSTANCE_TAB);
            } else if ui.get_player_index() >= ui.get_accounts().row_count() as i32 && ui.get_offline_name().trim().is_empty() {
                ui.set_status_text("Enter a player name to play offline".into());
            } else if !ui.get_busy() {
                ui.invoke_launch_selected();
            }
        });
    }

    // ---- refresh ----
    {
        let rebuild = rebuild.clone();
        let weak = ui.as_weak();
        let (entries, details, data, icons) = (entries.clone(), details.clone(), data.clone(), icons.clone());
        ui.on_refresh(move || {
            // IconsDir may have changed, or its files.
            icons.borrow_mut().reload(&data);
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

    // ---- group collapse (header click): InstanceList::on_GroupStateChanged ----
    {
        let refresh_view = refresh_view.clone();
        let (weak, groups_cache, data) = (ui.as_weak(), groups_cache.clone(), data.clone());
        ui.on_toggle_group(move |group| {
            let group = group.to_string();
            let collapsed = {
                let mut groups = groups_cache.borrow_mut();
                let hidden = match groups.groups.get_mut(&group) {
                    Some(g) => &mut g.hidden,
                    None => &mut groups.ungrouped_hidden,
                };
                *hidden = !*hidden;
                *hidden
            };
            refresh_view();
            let Some(ui) = weak.upgrade() else { return };
            if let Err(e) = bora_engine::groups::set_collapsed(Some(&data), &group, collapsed) {
                return ui.set_status_text(format!("{e:#}").into());
            }
            let name = if group.is_empty() { "Ungrouped" } else { &group };
            ui.set_status_text(SharedString::from(format!("Group {name} {}", if collapsed { "collapsed" } else { "expanded" })));
        });
    }

    // ---- launch ----
    let forward_life = life.clone();
    {
        let ui_handle = ui.clone_strong();
        let entries = entries.clone();
        let rows = rows.clone();
        let icons = icons.clone();
        ui.on_launch_selected(move || {
            let join = ui_handle.get_join_server();
            ui_handle.set_join_server("".into());
            let world = ui_handle.get_join_world();
            ui_handle.set_join_world("".into());
            let id = entries.borrow().iter().find(|e| e.selected).map(|e| e.id.clone());
            let Some(id) = id else {
                ui_handle.set_status_text(SharedString::from("No instance selected"));
                return;
            };
            // Application::launch: a running instance shows its console.
            let Some(kill) = lifecycle::launched(&life, &id) else {
                ui_handle.set_current_tab(0);
                return;
            };
            bora_engine::applog::info(&format!("Launching instance {id}"));
            console::start(&ui_handle, &console, &id);
            ui_handle.set_status_text(SharedString::from(format!("Launching {id}…")));
            {
                let mut list = entries.borrow_mut();
                if let Some(e) = list.iter_mut().find(|e| e.id == id) {
                    e.status = Status::Running;
                }
                rebuild_rows(&mut rows.borrow_mut(), &list);
            }
            list::show(&ui_handle, &rows.borrow(), &mut icons.borrow_mut());
            lifecycle::refresh(&ui_handle, &life, Some(&id));

            let player = accounts::player(&ui_handle);
            let mut opts = bora_engine::LaunchOptions {
                dir: Some(data.clone()),
                instance: id.clone(),
                player,
                net_offline: ui_handle.get_work_offline(),
                jars: None,
                join_server: (!join.is_empty()).then(|| join.into()),
                join_world: (!world.is_empty()).then(|| world.into()),
                kill: Some(kill),
            };
            let line_tx = line_tx.clone();
            let done_tx = line_tx.clone();
            let sink_id = id.clone();
            std::thread::spawn(move || {
                let sink: std::sync::Arc<dyn bora_engine::EventSink> = std::sync::Arc::new(ChannelSink { tx: std::sync::Mutex::new(line_tx), id: sink_id });
                let errors = sink.clone();
                let result = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
                    bora_engine::account::remember(opts.dir.as_deref(), &opts.player).await?;
                    // The chosen account is the default now; an instance may override it.
                    if matches!(opts.player, bora_engine::Player::Account(_))
                        || (opts.player != bora_engine::Player::Demo && bora_engine::settings::account(opts.dir.as_deref(), &opts.instance)?.is_some())
                    {
                        opts.player = bora_engine::Player::Account(None);
                    }
                    bora_engine::launch(opts, sink).await
                });
                let result = result.map_err(|e| format!("{e:#}"));
                if let Err(e) = &result {
                    errors.game_line(&id, bora_api::LogLine { text: format!("[launcher] error: {e}"), level: bora_api::MessageLevel::Error });
                }
                // The pump timer (event loop) applies the state on Done.
                let _ = done_tx.send(PumpMsg::Done { id, result });
            });
        });
    }

    // ---- messages from later starts (PLAT-04) ----
    if let Some(server) = peer {
        forward::serve(server, &ui, &startup_data, forward_life.clone(), startup_select.clone());
    }

    // ---- the setup wizard, then --import and --launch: Application::performMainStartupAction ----
    let imports = startup::imports(&std::env::args().collect::<Vec<_>>());
    let (weak, startup_life) = (ui.as_weak(), forward_life);
    setup_wizard::setup(&ui, &startup_data.clone(), wizard, move || {
        let Some(ui) = weak.upgrade() else { return };
        forward::startup_imports(&ui, &startup_life, &imports);
        if let Some(launch) = &startup {
            startup::launch(&ui, &startup_data, launch, &*startup_select);
        }
    });

    // The window may be hidden and shown again (CloseAfterLaunch); the
    // launcher quits when it is closed with nothing running (lifecycle.rs).
    ui.show()?;
    slint::run_event_loop_until_quit()?;
    bora_engine::applog::info("Bora quit.");
    Ok(())
}

fn show_details(ui: &MainWindow, details: &Rc<VecModel<DetailRow>>, data: &Path, id: &str) {
    use bora_config::{DynamicDefaults, Flavor, GlobalSettings, InstanceSettings, SettingsFile};
    details.set_vec(Vec::new());
    ui.set_is_modpack(false);
    let Some(inst_dir) = bora_paths::canonical(&data.join("instances").join(id)).ok() else { return };

    ui.set_is_modpack(matches!(bora_instance::managed::read(&inst_dir), Ok(Some(p)) if p.kind == "modrinth" || (p.kind == "flame" && !p.id.is_empty())));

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

/// The GUI's `EventSink` for one launch: lines and events go through a
/// channel into the event loop.
struct ChannelSink {
    tx: std::sync::Mutex<std::sync::mpsc::Sender<PumpMsg>>,
    id: String,
}

impl ChannelSink {
    fn send(&self, msg: PumpMsg) {
        let _ = self.tx.lock().unwrap_or_else(|e| e.into_inner()).send(msg);
    }

    /// Every row is one line high.
    fn rows(&self, text: &str, level: i32) {
        for text in text.split('\n') {
            self.send(PumpMsg::Row { id: self.id.clone(), row: ConsoleRow { text: text.into(), level } });
        }
    }
}

impl bora_engine::EventSink for ChannelSink {
    fn launcher_line(&self, text: String) {
        self.rows(&format!("[launcher] {text}"), 0);
    }
    fn game_line(&self, _instance: &str, line: bora_api::LogLine) {
        self.rows(&line.text, api_level_index(line.level));
    }
    fn crashed(&self, instance: &str) {
        self.send(PumpMsg::Crashed(instance.to_owned()));
    }
    fn ask(&self, question: bora_engine::Question) -> tokio::sync::oneshot::Receiver<bora_engine::Answer> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.send(PumpMsg::Ask(question, tx));
        rx
    }
    fn ask_text(&self, question: bora_engine::TextQuestion) -> tokio::sync::oneshot::Receiver<Option<String>> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.send(PumpMsg::AskText(question, tx));
        rx
    }
    fn close_windows(&self, _instance: &str) {
        self.send(PumpMsg::Close);
    }
    fn show_main_window(&self, _instance: &str) {
        self.send(PumpMsg::Show);
    }
    fn quit(&self, _instance: &str) {
        self.send(PumpMsg::Quit);
    }
}

pub(crate) fn api_level_index(l: bora_api::MessageLevel) -> i32 {
    use bora_api::MessageLevel::*;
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

/// Every instance, sorted by `InstSortMode` (`bora_engine::instances::list`).
fn discover(data: &Path) -> Vec<Entry> {
    bora_engine::instances::list(Some(data))
        .unwrap_or_default()
        .into_iter()
        .map(|l| Entry { id: l.id, selected: false, label: l.name, icon_key: l.icon_key, status: Status::Idle })
        .collect()
}
