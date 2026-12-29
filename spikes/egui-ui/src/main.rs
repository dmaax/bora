//! S-UI-1 spike: egui (0.38). Runs the four scenarios from `docs/S-UI-1.md`
//! with a scripted lifecycle, logging `PHASE`/`STAT` lines for the metrics
//! harness — the same protocol as the Slint spike.
//!
//! Note for the spike record: egui 0.38 is a major API rewrite (panels moved
//! from `SidePanel::left` to `Panel::left`, widgets restructured around
//! "atoms"). That churn itself is a data point for D-004.

#![allow(missing_docs)]

use egui::Color32;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant, SystemTime};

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
    if sorted.is_empty() { return 0.0; }
    let idx = ((p * sorted.len() as f64).ceil() as usize).clamp(1, sorted.len());
    sorted[idx - 1]
}

// ---------------------------------------------------------------------------
// fake data (identical generator to the Slint spike)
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

#[derive(Clone)]
struct Inst {
    name: String,
    group: usize,
}

fn build_instances() -> Vec<Inst> {
    let mut out = Vec::new();
    for (g, name) in GROUPS.iter().enumerate() {
        for i in 0..83 + (g % 2) {
            out.push(Inst { name: format!("Instance {i:03} of {name}"), group: g });
        }
    }
    out
}

#[derive(Clone)]
struct Mod {
    name: String,
    version: String,
    size: String,
    size_key: u64,
    enabled: bool,
}

fn build_mods() -> Vec<Mod> {
    let mut rng = Rng(0x5EED_0002);
    let loaders = ["fabric", "forge", "quilt", "neoforge"];
    (0..5000)
        .map(|i| {
            let bytes = (rng.next() % 90_000 + 3) * 1024;
            Mod {
                name: format!("Mod {i:04} ({})", loaders[i % loaders.len()]),
                version: format!("1.{}.{}", i % 13, i % 8),
                size: format_size(bytes),
                size_key: bytes,
                enabled: i % 3 != 0,
            }
        })
        .collect()
}

fn format_size(bytes: u64) -> String {
    if bytes > 1024 * 1024 { format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0)) } else { format!("{:.1} KB", bytes as f64 / 1024.0) }
}

// ---------------------------------------------------------------------------
// console (identical generator + level mapping to the Slint spike)
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Line {
    text: String,
    /// 0 Launcher 1 Debug 2 Info 3 Message 4 Warning 5 Error 6 Fatal
    level: u8,
}

fn level_of(text: &str, previous: u8) -> u8 {
    use bora_launch::logparse::{guess_level, MessageLevel};
    let prev = match previous {
        0 => MessageLevel::Launcher,
        1 => MessageLevel::Debug,
        2 => MessageLevel::Info,
        3 => MessageLevel::Message,
        4 => MessageLevel::Warning,
        5 => MessageLevel::Error,
        6 => MessageLevel::Fatal,
        _ => MessageLevel::Unknown,
    };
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

fn level_color(l: u8) -> Color32 {
    match l {
        0 => Color32::from_rgb(0x8a, 0xb4, 0xf8),
        1 => Color32::from_rgb(0x6b, 0x72, 0x80),
        4 => Color32::from_rgb(0xf0, 0xc6, 0x74),
        5 => Color32::from_rgb(0xcc, 0x66, 0x66),
        6 => Color32::from_rgb(0xff, 0x55, 0x55),
        _ => Color32::from_rgb(0xd8, 0xdc, 0xe4),
    }
}

fn make_stream_lines(seed: u64, count: usize) -> Vec<Line> {
    let mut rng = Rng(seed);
    let mut out = Vec::with_capacity(count);
    let mut prev = 3u8;
    for i in 0..count {
        let s = rng.next();
        let text = match s % 10 {
            0..=4 => format!("[12:00:{m:02}.{ms:03}] [Server thread/INFO]: Preparing spawn area: {i} percent", m = i % 60, ms = s % 1000),
            5 => format!("[12:00:{m:02}] [main/WARN]: Unrecognized user type: offline #{n}", m = i % 60, n = i % 97),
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
// html → text (identical conversion to the Slint spike)
// ---------------------------------------------------------------------------

fn html2text(html: &str) -> String {
    let mut text = String::new();
    let chars: Vec<char> = html.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '<' {
            if let Some(end) = chars[i..].iter().position(|&c| c == '>') {
                let tag: String = chars[i + 1..i + end].iter().collect::<String>().trim().to_lowercase();
                if matches!(tag.as_str(), "/p" | "/li" | "/ul" | "/ol" | "/h3" | "/h4" | "br") {
                    text.push('\n');
                } else if tag == "li" {
                    text.push_str("\n  • ");
                }
                i += end + 1;
                continue;
            }
        }
        if chars[i] == '&' {
            if let Some(end) = chars[i..].iter().position(|&c| c == ';') {
                let name: String = chars[i + 1..i + end].iter().collect();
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
        text.push(chars[i]);
        i += 1;
    }
    text
}

// ---------------------------------------------------------------------------
// lifecycle (identical protocol to the Slint spike)
// ---------------------------------------------------------------------------

#[derive(PartialEq, Clone, Copy)]
enum Phase {
    Idle,
    ModsLoaded,
    Streaming,
    Settle,
    Changelog,
    Exit,
}

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Console,
    Mods,
    Changelog,
}

struct App {
    boot: SystemTime,
    phase: Phase,
    phase_started: Instant,
    first_frame_reported: bool,
    last_update: Option<Instant>,
    frame_times_ms: Vec<f64>,
    streaming: Arc<AtomicBool>,
    rx: mpsc::Receiver<Vec<Line>>,
    // scenario data
    tab: Tab,
    instances: Vec<Inst>,
    collapsed: std::collections::HashSet<usize>,
    selected: usize,
    mods_full: Vec<Mod>,
    mods_view: Vec<Mod>,
    mods_filter: String,
    sort_col: i32,
    console: Vec<Line>,
    console_view: Vec<Line>,
    console_search: String,
    icons: Vec<egui::TextureHandle>,
    md: String,
    html_text: String,
    md_cache: egui_commonmark::CommonMarkCache,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let (tx, rx) = mpsc::channel::<Vec<Line>>();
        let streaming = Arc::new(AtomicBool::new(false));
        // producer: 5000 lines/s (100 x 50 lines per second)
        std::thread::spawn(move || {
            let mut seed = 0x5EED_0007u64;
            let mut sent = 0u64;
            while sent < 100_000 {
                let batch = make_stream_lines(seed, 50);
                seed = seed.wrapping_add(0x9E37);
                if tx.send(batch).is_err() { break; }
                sent += 50;
                std::thread::sleep(Duration::from_millis(10));
            }
        });

        let ctx = &cc.egui_ctx;
        let mut icons = Vec::new();
        for g in 0..12 {
            let path = fixtures().join(format!("icons/icon{g}.png"));
            if let Ok(img) = image::open(&path) {
                let img = img.to_rgb8();
                let (w, h) = img.dimensions();
                let color = egui::ColorImage::from_rgb([w as usize, h as usize], &img);
                icons.push(ctx.load_texture(format!("icon{g}"), color, egui::TextureOptions::LINEAR));
            }
        }

        let instances = build_instances();
        let mods_full = build_mods();
        let mods_view = mods_full.clone();
        let md = std::fs::read_to_string(fixtures().join("changelog-modrinth.md")).unwrap_or_default();
        let html_text = html2text(&std::fs::read_to_string(fixtures().join("changelog-curseforge.html")).unwrap_or_default());
        App {
            boot: SystemTime::now(),
            phase: Phase::Idle,
            phase_started: Instant::now(),
            first_frame_reported: false,
            last_update: None,
            frame_times_ms: Vec::new(),
            streaming,
            rx,
            tab: Tab::Console,
            instances,
            collapsed: Default::default(),
            selected: 0,
            mods_full,
            mods_view,
            mods_filter: String::new(),
            sort_col: 0,
            console: Vec::new(),
            console_view: Vec::new(),
            console_search: String::new(),
            icons,
            md,
            html_text,
            md_cache: Default::default(),
        }
    }

    /// advance the scripted lifecycle; false = exit
    fn advance(&mut self) -> bool {
        match self.phase {
            Phase::Idle => {
                if self.phase_started.elapsed() >= Duration::from_secs(3) {
                    println!("PHASE idle");
                    println!("STAT idle_rss_kb {}", rss_kb());
                    self.phase = Phase::ModsLoaded;
                    self.phase_started = Instant::now();
                }
            }
            Phase::ModsLoaded => {
                if self.phase_started.elapsed() >= Duration::from_secs(1) {
                    println!("PHASE mods_loaded");
                    println!("STAT mods_rss_kb {}", rss_kb());
                    println!("PHASE stream_start");
                    self.streaming.store(true, Ordering::Relaxed);
                    self.phase = Phase::Streaming;
                    self.phase_started = Instant::now();
                }
            }
            Phase::Streaming => {
                if self.phase_started.elapsed() >= Duration::from_secs(21) || self.console.len() >= 100_000 {
                    self.streaming.store(false, Ordering::Relaxed);
                    println!("PHASE stream_done");
                    println!("STAT stream_lines {}", self.console.len());
                    let mut ft = self.frame_times_ms.clone();
                    ft.sort_by(|a, b| a.partial_cmp(b).unwrap());
                    println!("STAT stream_frame_p50_ms {:.2}", pct(&ft, 0.50));
                    println!("STAT stream_frame_p95_ms {:.2}", pct(&ft, 0.95));
                    println!("STAT stream_frame_p99_ms {:.2}", pct(&ft, 0.99));
                    println!("STAT stream_rss_kb {}", rss_kb());
                    // scripted search over the 100k lines
                    println!("PHASE search_start");
                    let t = Instant::now();
                    self.console_view = self.console.iter().filter(|l| l.text.contains('e')).cloned().collect();
                    println!("STAT search_ms {:.1}", t.elapsed().as_secs_f64() * 1000.0);
                    println!("STAT search_matches {}", self.console_view.len());
                    println!("PHASE search_done");
                    self.console_search = "e".into();
                    self.phase = Phase::Settle;
                    self.phase_started = Instant::now();
                }
            }
            Phase::Settle => {
                if self.phase_started.elapsed() >= Duration::from_secs(2) {
                    println!("STAT final_rss_kb {}", rss_kb());
                    self.phase = Phase::Changelog;
                    self.phase_started = Instant::now();
                }
            }
            Phase::Changelog => {
                if self.phase_started.elapsed() >= Duration::from_secs(2) {
                    println!("PHASE changelog_loaded");
                    println!("PHASE exit");
                    println!("STAT last_rss_kb {}", rss_kb());
                    self.phase = Phase::Exit;
                    return false;
                }
            }
            Phase::Exit => return false,
        }
        true
    }

    fn drain_console(&mut self) {
        while let Ok(batch) = self.rx.try_recv() {
            for l in batch {
                self.console.push(l);
            }
        }
        if self.console_search.is_empty() {
            self.console_view = self.console.clone();
        }
    }

    fn rebuild_mods_view(&mut self) {
        let f = self.mods_filter.clone();
        let mut view: Vec<Mod> = self.mods_full.iter().filter(|m| f.is_empty() || m.name.contains(&f)).cloned().collect();
        match self.sort_col {
            0 => view.sort_by(|a, b| a.name.cmp(&b.name)),
            1 => view.sort_by(|a, b| a.version.cmp(&b.version)),
            _ => view.sort_by(|a, b| a.size_key.cmp(&b.size_key)),
        }
        self.mods_view = view;
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let now = Instant::now();
        if !self.first_frame_reported {
            self.first_frame_reported = true;
            println!("PHASE boot");
            println!("PHASE instances_loaded");
            println!("STAT first_frame_ms {:.0}", self.boot.elapsed().unwrap_or_default().as_secs_f64() * 1000.0);
        }
        if let Some(last) = self.last_update {
            if self.streaming.load(Ordering::Relaxed) {
                self.frame_times_ms.push(last.elapsed().as_secs_f64() * 1000.0);
            }
        }
        self.last_update = Some(now);
        if self.streaming.load(Ordering::Relaxed) {
            self.drain_console();
        }
        if !self.advance() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        ctx.request_repaint();

        // left: instances
        egui::Panel::left("instances").show(ui, |ui| {
            self.instances_ui(ui);
        });
        // right: tabs
        ui.horizontal(|ui| {
            if ui.selectable_label(self.tab == Tab::Console, "Console").clicked() { self.tab = Tab::Console; }
            if ui.selectable_label(self.tab == Tab::Mods, "Mods").clicked() { self.tab = Tab::Mods; }
            if ui.selectable_label(self.tab == Tab::Changelog, "Changelog").clicked() { self.tab = Tab::Changelog; }
        });
        match self.tab {
            Tab::Console => self.console_ui(ui),
            Tab::Mods => self.mods_ui(ui),
            Tab::Changelog => self.changelog_ui(ui),
        }
    }
}

impl App {
    fn instances_ui(&mut self, ui: &mut egui::Ui) {
        if ui.ui_contains_pointer() {
            let down = ui.input(|i| i.key_pressed(egui::Key::ArrowDown));
            let up = ui.input(|i| i.key_pressed(egui::Key::ArrowUp));
            if down && self.selected + 1 < self.instances.len() { self.selected += 1; }
            if up && self.selected > 0 { self.selected -= 1; }
        }
        let rows: Vec<(usize, &Inst)> =
            self.instances.iter().enumerate().filter(|(_, i)| !self.collapsed.contains(&i.group)).collect();
        let row_h = 40.0;
        let group_h = 28.0;
        egui::ScrollArea::vertical().show_rows(ui, row_h, rows.len(), |ui, range| {
            let mut last_group = None;
            for (idx, (i, inst)) in rows[range].iter().enumerate() {
                let (i, inst) = (*i, *inst);
                if last_group != Some(inst.group) {
                    last_group = Some(inst.group);
                    let collapsed = self.collapsed.contains(&inst.group);
                    if ui
                        .add(egui::Button::new(format!(
                            "Group {} ({}) {}",
                            GROUPS[inst.group],
                            inst.group,
                            if collapsed { "[+]" } else { "[-]" }
                        )))
                        .clicked()
                    {
                        if self.collapsed.contains(&inst.group) { self.collapsed.remove(&inst.group); } else { self.collapsed.insert(inst.group); }
                    }
                    continue; // header consumes the row
                }
                let selected = self.selected == i;
                let icon = self.icons.get(inst.group);
                ui.allocate_ui(egui::vec2(ui.available_width(), row_h), |ui| {
                    let bg = if selected { Some(ui.visuals().selection.bg_fill) } else { None };
                    let frame = egui::Frame::new().fill(bg.unwrap_or_default()).inner_margin(2.0);
                    frame.show(ui, |ui| {
                        ui.set_min_width(ui.available_width() - 4.0);
                        ui.horizontal(|ui| {
                            if let Some(icon) = icon {
                                ui.image(egui::load::SizedTexture::new(icon.id(), [28.0, 28.0]));
                            }
                            let label = egui::RichText::new(&inst.name)
                                .color(if selected { egui::Color32::WHITE } else { egui::Color32::from_rgb(0xd8, 0xdc, 0xe4) });
                            if ui.selectable_label(selected, label).clicked() {
                                self.selected = i;
                            }
                        });
                    });
                });
            }
            let _ = group_h;
        });
    }

    fn console_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Search:");
            if ui.text_edit_singleline(&mut self.console_search).changed() {
                let t = Instant::now();
                let needle = self.console_search.clone();
                self.console_view = self.console.iter().filter(|l| l.text.contains(&needle)).cloned().collect();
                println!("STAT interactive_search_ms {:.1}", t.elapsed().as_secs_f64() * 1000.0);
            }
            ui.label(format!("{} / {} lines", self.console_view.len(), self.console.len()));
        });
        let lines = &self.console_view;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, 18.0, lines.len(), |ui, range| {
            for l in &lines[range] {
                ui.label(egui::RichText::new(&l.text).color(level_color(l.level)).monospace());
            }
        });
    }

    fn mods_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Filter:");
            if ui.text_edit_singleline(&mut self.mods_filter).changed() {
                self.rebuild_mods_view();
            }
            for (col, label) in ["Name", "Version", "Size"].iter().enumerate() {
                if ui.selectable_label(self.sort_col == col as i32, format!("{}{}", if self.sort_col == col as i32 { "* " } else { "" }, label)).clicked() {
                    self.sort_col = col as i32;
                    self.rebuild_mods_view();
                }
            }
        });
        let rows = self.mods_view.clone();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, 24.0, rows.len(), |ui, range| {
            for m in &rows[range] {
                ui.horizontal(|ui| {
                    if ui.checkbox(&mut { let mut e = m.enabled; e }, "").changed() {
                        // find and toggle the real row (clone-safe: rebuild)
                        if let Some(pos) = self.mods_full.iter().position(|x| x.name == m.name) {
                            self.mods_full[pos].enabled = !self.mods_full[pos].enabled;
                            self.rebuild_mods_view();
                        }
                    }
                    ui.label(&m.name);
                    ui.label(&m.version);
                    ui.label(&m.size);
                });
            }
        });
    }

    fn changelog_ui(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::CollapsingHeader::new("Modrinth (markdown)").default_open(true).show(ui, |ui| {
                egui_commonmark::CommonMarkViewer::new().show(ui, &mut self.md_cache, &self.md);
            });
            ui.separator();
            egui::CollapsingHeader::new("CurseForge (html, converted)").default_open(true).show(ui, |ui| {
                ui.label(egui::RichText::new(&self.html_text).monospace());
            });
        });
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1100.0, 700.0]).with_title(String::from("bora spike - egui")),
        ..Default::default()
    };
    eframe::run_native("bora-spike-egui", options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}