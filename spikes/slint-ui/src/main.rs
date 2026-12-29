//! S-UI-1 spike: Slint. Runs the four scenarios from `docs/S-UI-1.md` with a
//! scripted lifecycle, logging `PHASE`/`STAT` lines for the metrics harness.

#![allow(missing_docs)]
slint::include_modules!();

use slint::{Color, Image, Model, SharedString, VecModel};
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Fixtures dir (`spikes/common`), overridable for container runs.
fn fixtures() -> std::path::PathBuf {
    std::env::var("SPIKE_FIXTURES").map(std::path::PathBuf::from).unwrap_or_else(|_| {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../common")
    })
}

fn rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .unwrap_or_default()
        .lines()
        .find(|l| l.starts_with("VmRSS:"))
        .and_then(|l| l.split_whitespace().nth(1).and_then(|v| v.parse().ok()))
        .unwrap_or(0)
}

fn pct(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() { return 0.0 }
    let idx = ((p * sorted.len() as f64).ceil() as usize).clamp(1, sorted.len());
    sorted[idx - 1]
}

// ---------------------------------------------------------------------------
// fake data
// ---------------------------------------------------------------------------

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

const GROUPS: [&str; 12] = [
    "Vanilla", "Fabric", "Forge", "Quilt", "NeoForge", "Legacy", "Modded", "Test", "Servers", "1.8", "1.12", "Latest",
];

/// (is-header, label, group) for every *visible* row.
type InstEntry = (bool, String, i32);

fn instance_entries() -> Vec<InstEntry> {
    let mut out = Vec::new();
    for (g, name) in GROUPS.iter().enumerate() {
        out.push((true, format!("Group {name} ({g})"), g as i32));
        let count = 83 + (g % 2) as usize; // 83-84 per group = 1002 headers+instances ≈ 1000
        for i in 0..count {
            out.push((false, format!("Instance {i:03} of {name}"), g as i32));
        }
    }
    out
}

fn rebuild_instances(entries: &[InstEntry], collapsed: &HashSet<i32>) -> Vec<InstanceRow> {
    let mut rows = Vec::new();
    for (is_header, label, g) in entries {
        if !is_header && collapsed.contains(g) {
            continue;
        }
        let icon = Image::load_from_path(&fixtures().join(format!("icons/icon{}.png", g))).unwrap_or_default();
        rows.push(InstanceRow {
            label: SharedString::from(label.as_str()),
            icon,
            is_group: *is_header,
            group: *g,
        });
    }
    rows
}

fn build_mods() -> Vec<ModRow> {
    let mut rng = Rng(0x5EED_0002);
    let loaders = ["fabric", "forge", "quilt", "neoforge"];
    (0..5000)
        .map(|i| ModRow {
            name: SharedString::from(format!("Mod {i:04} ({})", loaders[i % loaders.len()])),
            version: SharedString::from(format!("1.{}.{}", i % 13, i % 8)),
            size: SharedString::from(format_size((rng.next() % 90_000 + 3) * 1024)),
            enabled: i % 3 != 0,
        })
        .collect()
}

fn format_size(bytes: u64) -> String {
    if bytes > 1024 * 1024 { format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0)) } else { format!("{:.1} KB", bytes as f64 / 1024.0) }
}

// ---------------------------------------------------------------------------
// console lines
// ---------------------------------------------------------------------------

struct Line {
    text: String,
    /// 0 Launcher 1 Debug 2 Info 3 Message 4 Warning 5 Error 6 Fatal
    level: u8,
}

fn level_of(text: &str, previous: u8) -> u8 {
    use bora_launch::logparse::{guess_level, MessageLevel};
    let prev = level_from_u8(previous);
    match guess_level(text, prev) {
        MessageLevel::Launcher => 0,
        MessageLevel::Debug | MessageLevel::Trace => 1,
        MessageLevel::Info => 2,
        MessageLevel::Message => 3,
        MessageLevel::Warning => 4,
        MessageLevel::Error => 5,
        MessageLevel::Fatal => 6,
        _ => 3,
    }
}

fn level_from_u8(l: u8) -> bora_launch::logparse::MessageLevel {
    use bora_launch::logparse::MessageLevel;
    match l {
        0 => MessageLevel::Launcher,
        1 => MessageLevel::Debug,
        2 => MessageLevel::Info,
        3 => MessageLevel::Message,
        4 => MessageLevel::Warning,
        5 => MessageLevel::Error,
        6 => MessageLevel::Fatal,
        _ => MessageLevel::Unknown,
    }
}

fn console_row(l: &Line) -> ConsoleRow {
    let (r, g, b) = match l.level {
        0 => (0x8a, 0xb4, 0xf8),
        1 => (0x6b, 0x72, 0x80),
        2 => (0xd8, 0xdc, 0xe4),
        3 => (0xd8, 0xdc, 0xe4),
        4 => (0xf0, 0xc6, 0x74),
        5 => (0xcc, 0x66, 0x66),
        6 => (0xff, 0x55, 0x55),
        _ => (0xd8, 0xdc, 0xe4),
    };
    ConsoleRow {
        text: SharedString::from(l.text.as_str()),
        color: slint::Brush::SolidColor(Color::from_rgb_u8(r, g, b)),
    }
}

fn make_stream_lines(seed: u64, count: usize) -> Vec<Line> {
    let mut rng = Rng(seed);
    let mut out = Vec::with_capacity(count);
    let mut prev = 3u8;
    for i in 0..count {
        let s = rng.next();
        let text = match s % 10 {
            0..=4 => format!("[12:00:{m:02}.{ms:03}] [Server thread/INFO]: Preparing spawn area: {i} percent", m = i % 60, ms = s % 1000, i = i),
            5 => format!("[12:00:{:02}] [main/WARN]: Unrecognized user type: offline #{n}", m = i % 60, n = i % 97),
            6 => "java.lang.IllegalStateException: expected BEGIN_OBJECT but was STRING".into(),
            7 => format!("\tat com.example.Mod{a}(Mod{a}.java:{b})", a = s % 200, b = s % 90 + 1),
            8 => format!("[INFO] [Minecraft/Client]: Loaded {r} recipes", r = s % 500),
            _ => format!("Rendering chunk {}/{} in region {}", s % 32 + 1, 32, i % 4096),
        };
        let level = level_of(&text, prev);
        prev = level;
        out.push(Line { text, level });
    }
    out
}

// ---------------------------------------------------------------------------
// changelog parsing (markdown -> blocks; html -> blocks)
// ---------------------------------------------------------------------------

fn parse_markdown(md: &str) -> Vec<DocBlock> {
    use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
    let mut blocks = Vec::new();
    let mut buf = String::new();
    let mut heading = false;
    let mut code = false;
    let mut list_item = false;
    let mut flush = |buf: &mut String, blocks: &mut Vec<DocBlock>, heading: bool, list: bool, code: bool| {
        if !buf.is_empty() {
            let _ = list;
            blocks.push(DocBlock {
                text: SharedString::from(buf.trim()),
                heading,
                code,
            });
            buf.clear();
        }
    };
    for ev in Parser::new_ext(md, Options::empty()) {
        match ev {
            Event::Start(Tag::Heading { .. }) => {
                flush(&mut buf, &mut blocks, false, false, false);
                heading = true;
            }
            Event::End(TagEnd::Heading(_)) => {
                flush(&mut buf, &mut blocks, heading, false, false);
                heading = false;
            }
            Event::Start(Tag::List(_)) => {}
            Event::End(TagEnd::List(_)) => {}
            Event::Start(Tag::Item) => {
                flush(&mut buf, &mut blocks, heading, list_item, code);
                list_item = true;
                buf.push_str("  • ");
            }
            Event::End(TagEnd::Item) => {
                list_item = false;
            }
            Event::Start(Tag::CodeBlock(_)) => {
                flush(&mut buf, &mut blocks, heading, list_item, code);
                code = true;
            }
            Event::End(TagEnd::CodeBlock) => {
                flush(&mut buf, &mut blocks, heading, list_item, code);
                code = false;
            }
            Event::Start(Tag::Paragraph) => {
                flush(&mut buf, &mut blocks, heading, list_item, code);
            }
            Event::End(TagEnd::Paragraph) => {
                flush(&mut buf, &mut blocks, heading, list_item, code);
            }
            Event::Text(t) | Event::Code(t) => buf.push_str(&t),
            Event::SoftBreak | Event::HardBreak => buf.push(' '),
            _ => {}
        }
    }
    flush(&mut buf, &mut blocks, heading, list_item, code);
    blocks
}

fn parse_html(html: &str) -> Vec<DocBlock> {
    // A minimal tag/entity stripper: headings and paragraphs become blocks,
    // <strong>/<em> flatten into the surrounding text (fidelity recorded in
    // the spike results).
    let mut blocks = Vec::new();
    let mut text = String::new();
    let mut heading = false;
    let bytes: Vec<char> = html.chars().collect();
    let mut i = 0;
    let mut flush = |text: &mut String, blocks: &mut Vec<DocBlock>, heading: bool| {
        if !text.trim().is_empty() {
            blocks.push(DocBlock { text: SharedString::from(text.trim()), heading, code: false });
            text.clear();
        }
    };
    while i < bytes.len() {
        if bytes[i] == '<' {
            if let Some(end) = bytes[i..].iter().position(|&c| c == '>') {
                let tag: String = bytes[i + 1..i + end].iter().collect();
                let tag = tag.trim().to_lowercase();
                if tag.starts_with("h1") || (tag.starts_with('h') && tag.len() >= 2 && tag.as_bytes()[1].is_ascii_digit()) {
                    flush(&mut text, &mut blocks, true);
                    heading = true;
                } else if tag.starts_with("/h") {
                    flush(&mut text, &mut blocks, heading);
                    heading = false;
                } else if tag == "p" || tag == "ul" || tag == "ol" {
                    flush(&mut text, &mut blocks, heading);
                } else if tag == "/p" || tag == "li" || tag == "br" || tag == "/ul" || tag == "/ol" {
                    text.push(' ');
                }
                i += end + 1;
                continue;
            }
        }
        if bytes[i] == '&' {
            if let Some(end) = bytes[i..].iter().position(|&c| c == ';') {
                let name: String = bytes[i + 1..i + end].iter().collect();
                let c = match name.as_str() {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" | "nbsp" => Some(' '),
                    _ => None,
                };
                if let Some(c) = c {
                    text.push(c);
                    i += end + 1;
                    continue;
                }
            }
        }
        text.push(bytes[i]);
        i += 1;
    }
    flush(&mut text, &mut blocks, heading);
    blocks
}

// ---------------------------------------------------------------------------
// lifecycle
// ---------------------------------------------------------------------------

#[derive(Debug)]
enum Cmd {
    SetMods(Vec<ModRow>),
    Search(String),
    SetDocs { md: Vec<DocBlock>, html: Vec<DocBlock> },
    Quit,
}

fn main() {
    let boot = SystemTime::now();
    println!("PHASE boot");
    let ui = MainWindow::new().unwrap();

    // ---- instances (visible immediately) ----
    let entries: Rc<RefCell<Vec<InstEntry>>> = Rc::new(RefCell::new(instance_entries()));
    let collapsed: Rc<RefCell<HashSet<i32>>> = Rc::new(RefCell::new(HashSet::new()));
    let rows = rebuild_instances(&entries.borrow(), &collapsed.borrow());
    let inst_model: Rc<VecModel<InstanceRow>> = Rc::new(VecModel::from(rows));
    ui.set_instances(inst_model.clone().into());
    let mut first_instance = 0;
    for (i, e) in entries.borrow().iter().enumerate() {
        if !e.0 { first_instance = i; break; }
    }
    ui.set_selected(first_instance as i32);
    ui.set_row_count(inst_model.row_count() as i32);
    println!("PHASE instances_loaded");

    // ---- mods (loaded in the mods phase, from the director) ----
    let full_mods: Rc<RefCell<Vec<ModRow>>> = Rc::new(RefCell::new(Vec::new()));
    let mods_state: Rc<RefCell<(String, i32)>> = Rc::new(RefCell::new((String::new(), 0)));

    // ---- console ----
    let console_model: Rc<VecModel<ConsoleRow>> = Rc::new(VecModel::default());
    ui.set_console(console_model.clone().into());
    let console_source: Arc<Mutex<Vec<Line>>> = Arc::new(Mutex::new(Vec::new()));

    // callbacks (main thread, non-Send captures are fine)
    {
        let weak = ui.as_weak();
        let inst_model = inst_model.clone();
        let entries = entries.clone();
        let collapsed = collapsed.clone();
        ui.on_toggle_group(move |g| {
            let mut set = collapsed.borrow_mut();
            if set.contains(&g) { set.remove(&g); } else { set.insert(g); }
            let rows = rebuild_instances(&entries.borrow(), &set);
            inst_model.set_vec(rows);
            if let Some(ui) = weak.upgrade() { ui.set_row_count(inst_model.row_count() as i32); }
        });
    }
    {
        let weak = ui.as_weak();
        let full_mods = full_mods.clone();
        let mods_state = mods_state.clone();
        ui.on_toggle_mod(move |i| {
            let mut full = full_mods.borrow_mut();
            if let Some(m) = full.get_mut(i as usize) { m.enabled = !m.enabled; }
            let (filter, sort) = mods_state.borrow().clone();
            let mut view: Vec<ModRow> =
                full.iter().filter(|m| filter.is_empty() || m.name.contains(filter.as_str())).cloned().collect();
            sort_mods(&mut view, sort);
            if let Some(ui) = weak.upgrade() { ui.set_mods(Rc::new(VecModel::from(view)).into()); }
        });
    }
    {
        let weak = ui.as_weak();
        let full_mods = full_mods.clone();
        let mods_state = mods_state.clone();
        ui.on_set_sort(move |col| {
            let (filter, _) = mods_state.borrow().clone();
            mods_state.borrow_mut().1 = col;
            let mut view: Vec<ModRow> =
                full_mods.borrow().iter().filter(|m| filter.is_empty() || m.name.contains(filter.as_str())).cloned().collect();
            sort_mods(&mut view, col);
            if let Some(ui) = weak.upgrade() {
                ui.set_sort_col(col);
                ui.set_mods(Rc::new(VecModel::from(view)).into());
            }
        });
    }
    {
        let weak = ui.as_weak();
        let full_mods = full_mods.clone();
        let mods_state = mods_state.clone();
        ui.on_mods_filter_edited(move |text| {
            let filter = text.to_string();
            let (_, sort) = mods_state.borrow().clone();
            mods_state.borrow_mut().0 = filter.clone();
            let mut view: Vec<ModRow> =
                full_mods.borrow().iter().filter(|m| filter.is_empty() || m.name.contains(filter.as_str())).cloned().collect();
            sort_mods(&mut view, sort);
            if let Some(ui) = weak.upgrade() { ui.set_mods(Rc::new(VecModel::from(view)).into()); }
        });
    }
    {
        let console_source = console_source.clone();
        let weak = ui.as_weak();
        let console_model = console_model.clone();
        ui.on_console_search_edited(move |needle| {
            let t = Instant::now();
            let needle = needle.to_string();
            let src = console_source.lock().unwrap();
            let rows: Vec<ConsoleRow> =
                src.iter().filter(|l| needle.is_empty() || l.text.contains(&needle)).map(console_row).collect();
            let n = rows.len();
            console_model.set_vec(rows);
            if let Some(ui) = weak.upgrade() { ui.set_console_count(n as i32); }
            println!("STAT search_ms {:.1}", t.elapsed().as_secs_f64() * 1000.0);
            println!("PHASE search_done");
        });
    }

    // ---- instrumentation: frame timer doubles as the main-thread executor ----
    let (tx_lines, rx_lines) = mpsc::channel::<Vec<Line>>();
    let (tx_cmd, rx_cmd) = mpsc::channel::<Cmd>();
    let frame_times: Arc<Mutex<Vec<f64>>> = Arc::new(Mutex::new(Vec::new()));
    let streaming = Arc::new(AtomicBool::new(false));
    let streamed_lines = Arc::new(AtomicU64::new(0));
    let mut last_tick: Option<Instant> = None;
    {
        let console_source = console_source.clone();
        let console_model = console_model.clone();
        let frame_times = frame_times.clone();
        let streaming = streaming.clone();
        let streamed_lines = streamed_lines.clone();
        let weak = ui.as_weak();
        let _frame_timer = slint::Timer::default();
        _frame_timer.start(slint::TimerMode::Repeated, Duration::from_millis(1), move || {
            if streaming.load(Ordering::Relaxed) {
                if let Some(t) = last_tick {
                    frame_times.lock().unwrap().push(t.elapsed().as_secs_f64() * 1000.0);
                }
            }
            last_tick = Some(Instant::now());
            while let Ok(batch) = rx_lines.try_recv() {
                for l in &batch {
                    console_source.lock().unwrap().push(Line { text: l.text.clone(), level: l.level });
                    console_model.push(console_row(l));
                }
                streamed_lines.fetch_add(batch.len() as u64, Ordering::Relaxed);
                if let Some(ui) = weak.upgrade() { ui.set_console_count(console_model.row_count() as i32); }
            }
            while let Ok(cmd) = rx_cmd.try_recv() {
                match cmd {
                    Cmd::SetMods(mods) => {
                        *full_mods.borrow_mut() = mods;
                        let (filter, sort) = mods_state.borrow().clone();
                        let mut view: Vec<ModRow> =
                            full_mods.borrow().iter().filter(|m| filter.is_empty() || m.name.contains(filter.as_str())).cloned().collect();
                        sort_mods(&mut view, sort);
                        if let Some(ui) = weak.upgrade() { ui.set_mods(Rc::new(VecModel::from(view)).into()); }
                        println!("PHASE mods_loaded");
                    }
                    Cmd::Search(needle) => {
                        println!("PHASE search_start");
                        let t = Instant::now();
                        let src = console_source.lock().unwrap();
                        let rows: Vec<ConsoleRow> =
                            src.iter().filter(|l| l.text.contains(needle.as_str())).map(console_row).collect();
                        let n = rows.len();
                        console_model.set_vec(rows);
                        if let Some(ui) = weak.upgrade() { ui.set_console_count(n as i32); }
                        println!("STAT search_ms {:.1}", t.elapsed().as_secs_f64() * 1000.0);
                        println!("STAT search_matches {n}");
                        println!("PHASE search_done");
                    }
                    Cmd::SetDocs { md, html } => {
                        if let Some(ui) = weak.upgrade() {
                            ui.set_md_doc(Rc::new(VecModel::from(md)).into());
                            ui.set_html_doc(Rc::new(VecModel::from(html)).into());
                        }
                        println!("PHASE changelog_loaded");
                    }
                    Cmd::Quit => {
                        println!("PHASE exit");
                        slint::quit_event_loop().unwrap();
                    }
                }
            }
        });
        // keep the timer alive for the whole run: it is the executor
        std::mem::forget(_frame_timer);
    }

    // ---- first frame ----
    let boot2 = boot;
    slint::Timer::single_shot(Duration::ZERO, move || {
        println!("STAT first_frame_ms {:.0}", boot2.elapsed().unwrap_or_default().as_secs_f64() * 1000.0);
    });

    ui.show().unwrap();

    // ---- director thread: drives the phases ----
    let _director = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(3));
        println!("PHASE idle");
        println!("STAT idle_rss_kb {}", rss_kb());

        let mods = build_mods();
        let _ = tx_cmd.send(Cmd::SetMods(mods));
        std::thread::sleep(Duration::from_secs(1));
        println!("STAT mods_rss_kb {}", rss_kb());

        println!("PHASE stream_start");
        streaming.store(true, Ordering::Relaxed);
        let mut seed = 0x5EED_0007u64;
        for _ in 0..400 {
            // 400 x 50 ms x 250 lines = 100k lines in 20 s (5000 lines/s)
            let batch = make_stream_lines(seed, 250);
            seed = seed.wrapping_add(0x9E37);
            if tx_lines.send(batch).is_err() { break; }
            std::thread::sleep(Duration::from_millis(50));
        }
        streaming.store(false, Ordering::Relaxed);
        println!("PHASE stream_done");
        println!("STAT stream_lines {}", streamed_lines.load(Ordering::Relaxed));
        let mut ft = frame_times.lock().unwrap().clone();
        ft.sort_by(|a, b| a.partial_cmp(b).unwrap());
        println!("STAT stream_frame_p50_ms {:.2}", pct(&ft, 0.50));
        println!("STAT stream_frame_p95_ms {:.2}", pct(&ft, 0.95));
        println!("STAT stream_frame_p99_ms {:.2}", pct(&ft, 0.99));
        println!("STAT stream_rss_kb {}", rss_kb());

        let _ = tx_cmd.send(Cmd::Search("e".to_string()));
        std::thread::sleep(Duration::from_millis(800));

        std::thread::sleep(Duration::from_secs(2));
        println!("STAT final_rss_kb {}", rss_kb());

        let md = std::fs::read_to_string(fixtures().join("changelog-modrinth.md")).unwrap_or_default();
        let html = std::fs::read_to_string(fixtures().join("changelog-curseforge.html")).unwrap_or_default();
        let _ = tx_cmd.send(Cmd::SetDocs { md: parse_markdown(&md), html: parse_html(&html) });
        std::thread::sleep(Duration::from_millis(800));
        let _ = tx_cmd.send(Cmd::Quit);
    });

    ui.run().unwrap();
    println!("STAT last_rss_kb {}", rss_kb());
}

fn sort_mods(view: &mut [ModRow], col: i32) {
    match col {
        0 => view.sort_by(|a, b| a.name.cmp(&b.name)),
        1 => view.sort_by(|a, b| a.version.cmp(&b.version)),
        _ => view.sort_by(|a, b| a.size.cmp(&b.size)),
    }
}