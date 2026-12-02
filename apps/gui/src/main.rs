//! Desktop app (Slint, D-004): instances list, launch, live console.
//!
//! Thin front-end over `rl-engine`: the UI never duplicates business logic
//! (`ARCHITECTURE.md` §5) — it renders `rl-api` types and forwards commands.
//! Console lines arrive as parsed `rl-api::LogLine`s (the engine runs the
//! log4j/guess-level parsing; the GUI only colours them).

#![allow(missing_docs)]
slint::include_modules!();

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use slint::{ComponentHandle, Model, SharedString, VecModel};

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

/// A row in the instance list: either a group header (the group name in
/// `group`) or an instance (`group == ""`).
#[derive(Clone)]
struct Row {
    /// Group name for header rows; empty for instance rows.
    group: String,
    entry: Option<Entry>,
}

fn rows_of(rows: &[Row]) -> VecModel<InstanceRow> {
    VecModel::from(
        rows.iter()
            .map(|r| InstanceRow {
                label: SharedString::from(r.entry.as_ref().map(|e| e.label.as_str()).unwrap_or_default()),
                group: SharedString::from(r.group.as_str()),
                status: SharedString::from(r.entry.as_ref().map(|e| e.status.text()).unwrap_or_default()),
                selected: r.entry.as_ref().is_some_and(|e| e.selected),
            })
            .collect::<Vec<_>>(),
    )
}

#[derive(Clone)]
enum PumpMsg {
    Row(ConsoleRow),
    Done { id: String, ok: bool, code: i32 },
}

fn main() -> anyhow::Result<()> {
    let ui = MainWindow::new()?;
    let console: Rc<VecModel<ConsoleRow>> = Rc::new(VecModel::default());
    let console_view: Rc<VecModel<ConsoleRow>> = Rc::new(VecModel::default());
    ui.set_console(console.clone().into());
    ui.set_console_view(console_view.clone().into());
    let details: Rc<VecModel<DetailRow>> = Rc::new(VecModel::default());
    ui.set_details(details.clone().into());

    let data = data_dir_from_args()?;
    let entries: Rc<RefCell<Vec<Entry>>> = Rc::new(RefCell::new(Vec::new()));
    let rows: Rc<RefCell<Vec<Row>>> = Rc::new(RefCell::new(Vec::new()));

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
            let mut done: Option<(String, bool, i32)> = None;
            while let Ok(msg) = line_rx.try_recv() {
                match msg {
                    PumpMsg::Row(row) => {
                        console.push(row.clone());
                        let needle = search.borrow().clone();
                        if needle.is_empty() || row.text.contains(needle.as_str()) {
                            console_view.push(row);
                        }
                    }
                    PumpMsg::Done { id, ok, code } => done = Some((id, ok, code)),
                }
            }
            if let (Some((id, ok, code)), Some(ui)) = (done, weak.upgrade()) {
                ui.set_busy(false);
                {
                    let mut list = entries.borrow_mut();
                    if let Some(e) = list.iter_mut().find(|e| e.id == id) {
                        e.status = if ok { Status::Idle } else { Status::Crashed };
                    }
                    rebuild_rows(&rows, &list);
                    ui.set_row_count(rows.borrow().len() as i32);
                    ui.set_instances(Rc::new(rows_of(&rows.borrow())).into());
                }
                ui.set_status_text(SharedString::from(format!("Instance {id} exited with code {code}")));
            }
        });
        std::mem::forget(_pump); // keep pumping for the whole run
    }

    // ---- (re)build the grouped list ----
    let rebuild = {
        let ui = ui.as_weak();
        let entries = entries.clone();
        let rows = rows.clone();
        let data = data.clone();
        move || {
            let list = discover(&data);
            *entries.borrow_mut() = list;
            let groups = rl_instance::groups::GroupList::load(&data, &data.join("instances"))
                .map(|(g, _)| g)
                .unwrap_or_default();
            *rows.borrow_mut() = build_rows(&entries.borrow(), &groups);
            if let Some(ui) = ui.upgrade() {
                ui.set_row_count(rows.borrow().len() as i32);
                ui.set_instances(Rc::new(rows_of(&rows.borrow())).into());
                ui.set_data_dir(SharedString::from(data.display().to_string()));
            }
        }
    };
    rebuild();

    // ---- selection ----
    {
        let weak = ui.as_weak();
        let rows = rows.clone();
        let entries = entries.clone();
        let details = details.clone();
        let data = data.clone();
        ui.on_select(move |i| {
            let picked = {
                let list = rows.borrow();
                let Some(row) = list.get(i as usize) else { return };
                let Some(picked) = &row.entry else { return };
                picked.id.clone()
            };
            for e in entries.borrow_mut().iter_mut() {
                e.selected = e.id == picked;
            }
            rebuild_rows(&rows, &entries.borrow());
            let new_rows = rows_of(&rows.borrow());
            if let Some(ui) = weak.upgrade() {
                ui.set_instances(Rc::new(new_rows).into());
                show_details(&ui, &details, &data, &picked);
            }
        });
    }

    // ---- refresh ----
    {
        let rebuild = rebuild.clone();
        let weak = ui.as_weak();
        ui.on_refresh(move || {
            rebuild();
            if let Some(ui) = weak.upgrade() {
                ui.set_status_text(SharedString::from("Instance list refreshed"));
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
                ui.set_console_filtered_info(SharedString::from(format!(
                    "{} / {} lines",
                    shown,
                    console.row_count()
                )));
            }
        });
    }

    // ---- launch ----
    {
        let ui_handle = ui.clone_strong();
        let entries = entries.clone();
        let rows = rows.clone();
        ui.on_launch_selected(move || {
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
                rebuild_rows(&rows, &list);
            }
            ui_handle.set_instances(Rc::new(rows_of(&rows.borrow())).into());

            let opts = rl_engine::LaunchOptions {
                dir: None,
                instance: id.clone(),
                offline_name: "Steve".into(),
                net_offline: true,
                jars: None,
            };
            let line_tx = line_tx.clone();
            let done_tx = line_tx.clone();
            std::thread::spawn(move || {
                let sink: std::sync::Arc<dyn rl_engine::EventSink> = std::sync::Arc::new(ChannelSink { tx: line_tx });
                let code = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap()
                    .block_on(rl_engine::launch(opts, sink));
                let (ok, code) = match code {
                    Ok(c) => (true, c),
                    Err(_) => (false, 1),
                };
                // The pump timer (event loop) applies the state on Done.
                let _ = done_tx.send(PumpMsg::Done { id, ok, code });
            });
        });
    }

    ui.run()?;
    Ok(())
}

/// Instance details tab (`Query::InstanceDetails`): settings + components.
fn show_details(ui: &MainWindow, details: &Rc<VecModel<DetailRow>>, data: &Path, id: &str) {
    use rl_config::{DynamicDefaults, Flavor, GlobalSettings, InstanceSettings, SettingsFile};
    details.set_vec(Vec::new());
    let Some(inst_dir) = data.join("instances").join(id).canonicalize().ok() else { return };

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
        let mut out = vec![DetailRow {
            key: SharedString::from("id"),
            value: SharedString::from(id),
        }];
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

/// Header rows interleaved with instance rows, group order from
/// `instgroups.json`, ungrouped instances first (Prism's "ungrouped" section).
fn build_rows(entries: &[Entry], groups: &rl_instance::groups::GroupList) -> Vec<Row> {
    let mut out = Vec::new();
    let mut grouped: Vec<(String, Vec<Entry>)> = Vec::new();
    for e in entries {
        let g = groups.group_of(&e.id);
        if let Some(g) = g {
            if let Some(slot) = grouped.iter_mut().find(|(name, _)| name == g) {
                slot.1.push(e.clone());
            } else {
                grouped.push((g.to_owned(), vec![e.clone()]));
            }
        } else {
            // ungrouped instances go into the flat list on top
            out.push(Row { group: String::new(), entry: Some(e.clone()) });
        }
    }
    for (name, members) in grouped {
        out.push(Row { group: name.clone(), entry: None });
        out.extend(members.into_iter().map(|e| Row { group: String::new(), entry: Some(e) }));
    }
    out
}

/// Refresh selection flags in the interleaved rows.
fn rebuild_rows(rows: &Rc<RefCell<Vec<Row>>>, entries: &[Entry]) {
    let mut r = rows.borrow_mut();
    for row in r.iter_mut() {
        if let Some(e) = &mut row.entry {
            e.selected = entries.iter().find(|x| x.id == e.id).is_some_and(|x| x.selected);
            e.status = entries.iter().find(|x| x.id == e.id).map(|x| x.status).unwrap_or(e.status);
        }
    }
}

/// The GUI's `EventSink`: console lines go through a channel into the event loop.
struct ChannelSink {
    tx: std::sync::mpsc::Sender<PumpMsg>,
}

impl rl_engine::EventSink for ChannelSink {
    fn launcher_line(&self, text: String) {
        let _ = self.tx.send(PumpMsg::Row(ConsoleRow { text: SharedString::from(format!("[launcher] {text}")), level: 0 }));
    }
    fn game_line(&self, _instance: &str, line: rl_api::LogLine) {
        let _ = self.tx.send(PumpMsg::Row(ConsoleRow { text: SharedString::from(line.text), level: api_level_index(line.level) }));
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