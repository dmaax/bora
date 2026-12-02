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

use slint::{ComponentHandle, SharedString, VecModel};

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

fn rows_of(list: &[Entry]) -> VecModel<InstanceRow> {
    VecModel::from(
        list.iter()
            .map(|e| InstanceRow {
                label: SharedString::from(e.label.as_str()),
                group: SharedString::from(""),
                status: SharedString::from(e.status.text()),
                selected: e.selected,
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
    ui.set_console(console.clone().into());

    let data = data_dir_from_args()?;
    let entries: Rc<RefCell<Vec<Entry>>> = Rc::new(RefCell::new(Vec::new()));
    let set_list = {
        let weak = ui.as_weak();
        let entries = entries.clone();
        let data = data.clone();
        move |list: Vec<Entry>| {
            *entries.borrow_mut() = list;
            if let Some(ui) = weak.upgrade() {
                ui.set_row_count(entries.borrow().len() as i32);
                ui.set_instances(Rc::new(rows_of(&entries.borrow())).into());
                ui.set_data_dir(SharedString::from(data.display().to_string()));
            }
        }
    };
    set_list(discover(&data));

    // ---- selection ----
    {
        let weak = ui.as_weak();
        let entries = entries.clone();
        ui.on_select(move |i| {
            let mut list = entries.borrow_mut();
            for (j, e) in list.iter_mut().enumerate() {
                e.selected = j == i as usize;
            }
            let rows = rows_of(&list);
            drop(list);
            if let Some(ui) = weak.upgrade() {
                ui.set_instances(Rc::new(rows).into());
            }
        });
    }

    // ---- refresh ----
    {
        let set_list = set_list.clone();
        let data = data.clone();
        ui.on_refresh(move || set_list(discover(&data)));
    }

    // ---- console pump: drains lines pushed from the launch thread ----
    let (line_tx, line_rx) = std::sync::mpsc::channel::<PumpMsg>();
    {
        let console = console.clone();
        let weak = ui.as_weak();
        let entries = entries.clone();
        // A repeating timer owned by the event loop: drains the launch
        // thread's channel into the console model.
        let _pump = slint::Timer::default();
        _pump.start(slint::TimerMode::Repeated, Duration::from_millis(50), move || {
            let mut done: Option<(String, bool, i32)> = None;
            while let Ok(msg) = line_rx.try_recv() {
                match msg {
                    PumpMsg::Row(row) => console.push(row),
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
                }
                ui.set_status_text(SharedString::from(format!("Instance {id} exited with code {code}")));
                ui.set_instances(Rc::new(rows_of(&entries.borrow())).into());
            }
        });
        std::mem::forget(_pump); // keep pumping for the whole run
    }

    // ---- launch ----
    {
        let ui_handle = ui.clone_strong();
        let entries = entries.clone();
        ui.on_launch_selected(move || {
            let id = entries.borrow().iter().find(|e| e.selected).map(|e| e.id.clone());
            let Some(id) = id else {
                ui_handle.set_status_text(SharedString::from("No instance selected"));
                return;
            };
            ui_handle.set_busy(true);
            ui_handle.set_status_text(SharedString::from(format!("Launching {id}…")));
            if let Some(e) = entries.borrow_mut().iter_mut().find(|e| e.id == id) {
                e.status = Status::Running;
            }
            ui_handle.set_instances(Rc::new(rows_of(&entries.borrow())).into());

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
                let code = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(
                    rl_engine::launch(opts, sink),
                );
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

/// Thread-safe sink: engine lines go through a channel into the event loop.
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