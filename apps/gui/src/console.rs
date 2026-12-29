//! The console tab: port of `launch/LogModel.cpp` (line buffer, overflow),
//! `ui/pages/instance/LogPage.cpp` (keep updating, copy, clear, find) and
//! `ui/widgets/LogView.cpp` (find next/previous), plus the console settings
//! of `LaunchController.cpp`/`Application.cpp` (`ShowConsole`,
//! `ShowConsoleOnError`, `AutoCloseConsole`). The console is a tab here, not a
//! window (D-032).

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use slint::{ComponentHandle, VecModel};

use crate::{ConsoleAction, ConsoleRow, MainWindow};

/// `MessageLevel::Launcher` and `MessageLevel::Fatal` as the GUI numbers them
/// (`api_level_index` in main.rs).
const LAUNCHER: i32 = 0;
const FATAL: i32 = 6;
const ERROR: i32 = 5;

/// What `LogModel::append` did to the lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// The line was added at the end.
    Pushed,
    /// The first line was dropped and the line added at the end.
    Rotated,
    /// Nothing changed (suspended, or stopped on overflow).
    Dropped,
}

/// Port of `launch/LogModel.cpp`; a `VecDeque` stands for its ring buffer.
#[derive(Debug, Clone)]
pub struct LogModel {
    lines: VecDeque<(i32, String)>,
    max_lines: usize,
    stop_on_overflow: bool,
    overflow_message: String,
    suspended: bool,
}

impl LogModel {
    /// `LaunchTask::getLogModel`: the limits and the overflow message.
    pub fn new(max_lines: usize, stop_on_overflow: bool) -> Self {
        let max_lines = max_lines.max(1);
        let overflow_message = format!(
            "Stopped watching the game log because the log length surpassed {max_lines} lines.\n\
             You may have to fix your mods because the game is still logging to files and \
             likely wasting harddrive space at an alarming rate!"
        );
        LogModel { lines: VecDeque::new(), max_lines, stop_on_overflow, overflow_message, suspended: false }
    }

    pub fn append(&mut self, level: i32, line: String) -> Change {
        if self.suspended {
            return Change::Dropped;
        }
        let (mut level, mut line, mut change) = (level, line, Change::Pushed);
        if self.lines.len() == self.max_lines {
            if self.stop_on_overflow {
                // nothing more to do, the buffer is full
                return Change::Dropped;
            }
            self.lines.pop_front();
            change = Change::Rotated;
        } else if self.lines.len() == self.max_lines - 1 && self.stop_on_overflow {
            (level, line) = (FATAL, self.overflow_message.clone());
        }
        self.lines.push_back((level, line));
        change
    }

    /// `LogModel::setOverflowMessage`
    pub fn set_overflow_message(&mut self, message: String) {
        self.overflow_message = message;
    }

    /// `LogModel::isOverFlow`
    pub fn is_over_flow(&self) -> bool {
        self.lines.len() >= self.max_lines && self.stop_on_overflow
    }

    pub fn suspend(&mut self, suspend: bool) {
        self.suspended = suspend;
    }

    pub fn clear(&mut self) {
        self.lines.clear();
    }

    /// Every line followed by `\n`.
    pub fn to_plain_text(&self) -> String {
        self.lines.iter().map(|(_, l)| format!("{l}\n")).collect()
    }

    pub fn lines(&self) -> impl ExactSizeIterator<Item = &(i32, String)> {
        self.lines.iter()
    }
}

/// A text cursor of the console: the selection `start..end` (in characters)
/// of line `row`; `row == lines` is the empty block after the last line.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Cursor {
    pub row: usize,
    pub start: usize,
    pub end: usize,
}

/// `Qt::CaseInsensitive`, one character at a time.
fn fold(text: &str) -> Vec<char> {
    text.chars().map(|c| c.to_lowercase().next().unwrap_or(c)).collect()
}

fn find_from(lines: &[Vec<char>], what: &[char], from: Cursor, reverse: bool) -> Option<Cursor> {
    let at = |row: usize, i: usize| lines[row][i..].starts_with(what).then_some(Cursor { row, start: i, end: i + what.len() });
    // The last place a match can start in a line.
    let last = |row: usize| lines[row].len().checked_sub(what.len());
    if reverse {
        // QTextDocument::find backward: a match that starts before the selection.
        for row in (0..lines.len().min(from.row + 1)).rev() {
            let Some(mut limit) = last(row) else { continue };
            if row == from.row {
                let Some(before) = from.start.checked_sub(1) else { continue };
                limit = limit.min(before);
            }
            if let Some(found) = (0..=limit).rev().find_map(|i| at(row, i)) {
                return Some(found);
            }
        }
    } else {
        // forward: a match that starts at or after the selection's end.
        for row in from.row..lines.len() {
            let first = if row == from.row { from.end } else { 0 };
            let Some(limit) = last(row) else { continue };
            if let Some(found) = (first..=limit).find_map(|i| at(row, i)) {
                return Some(found);
            }
        }
    }
    None
}

/// `LogView::findNext`: the next (or previous) match after the cursor, once
/// around the text. `None` = not found, the cursor stays.
pub fn find_next<'a>(lines: impl Iterator<Item = &'a str>, cursor: Cursor, what: &str, reverse: bool) -> Option<Cursor> {
    if what.is_empty() {
        return None;
    }
    let lines: Vec<Vec<char>> = lines.map(fold).collect();
    let what = fold(what);
    if let Some(found) = find_from(&lines, &what, cursor, reverse) {
        return Some(found);
    }
    let restart = if reverse {
        // cursor.atEnd(): nothing more to search
        if cursor.row >= lines.len() {
            return None;
        }
        Cursor { row: lines.len(), start: 0, end: 0 }
    } else {
        if cursor.row == 0 && cursor.end == 0 {
            return None;
        }
        Cursor::default()
    };
    find_from(&lines, &what, restart, reverse)
}

/// The log of one instance's last launch (`LaunchTask::getLogModel`).
struct Log {
    model: LogModel,
    settings: bora_engine::settings::Console,
    /// The tab shown when the game was launched, for `AutoCloseConsole`.
    tab_before: Option<i32>,
}

/// The console tab: the log of the selected instance. Every instance that
/// was launched keeps its own (Prism: one console per instance window, D-046b).
pub struct State {
    logs: HashMap<String, Log>,
    /// The instance whose log is shown.
    shown: Option<String>,
    cursor: Cursor,
    view: Rc<VecModel<ConsoleRow>>,
    data: PathBuf,
    /// The X11 clipboard only serves its text while this lives.
    clipboard: Option<copypasta::ClipboardContext>,
}

pub type Shared = Rc<RefCell<State>>;

/// `QFont(family, pointSize)`: Slint sizes fonts in logical pixels (96 per inch).
fn points(size: i64) -> f32 {
    size as f32 * 96.0 / 72.0
}

fn show_settings(ui: &MainWindow, settings: &bora_engine::settings::Console) {
    ui.set_console_font_family(settings.font.as_str().into());
    ui.set_console_font_size(points(settings.font_size));
}

impl State {
    fn model(&mut self) -> Option<&mut LogModel> {
        let id = self.shown.as_ref()?;
        self.logs.get_mut(id).map(|l| &mut l.model)
    }

    /// A line of the shown log.
    fn append(&mut self, level: i32, text: String) {
        let Some(id) = self.shown.clone() else { return };
        self.append_to(&id, level, text);
    }

    fn append_to(&mut self, id: &str, level: i32, text: String) {
        let shown = self.shown.as_deref() == Some(id);
        let Some(log) = self.logs.get_mut(id) else { return };
        let model = &mut log.model;
        let row = ConsoleRow { text: text.as_str().into(), level };
        match model.append(level, text) {
            Change::Dropped => return,
            Change::Pushed => {}
            Change::Rotated if shown => {
                self.view.remove(0);
                self.cursor = match self.cursor.row {
                    0 => Cursor::default(),
                    row => Cursor { row: row - 1, ..self.cursor },
                };
            }
            Change::Rotated => {}
        }
        if !shown {
            return;
        }
        // The overflow line replaces the one given.
        let last = model.lines().last().cloned();
        self.view.push(last.map_or(row, |(level, text)| ConsoleRow { text: text.into(), level }));
    }

    fn found_row(&self) -> i32 {
        if self.cursor.start == self.cursor.end { -1 } else { self.cursor.row as i32 }
    }
}

/// `RFC 2822` as `QDateTime::toString(Qt::RFC2822Date)` writes it.
fn now() -> String {
    jiff::Timestamp::now().to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%d %b %Y %H:%M:%S %z").to_string()
}

pub fn setup(ui: &MainWindow, data: &Path) -> Shared {
    let view = Rc::new(VecModel::<ConsoleRow>::default());
    ui.set_console(view.clone().into());
    let state = Rc::new(RefCell::new(State { logs: HashMap::new(), shown: None, cursor: Cursor::default(), view, data: data.to_owned(), clipboard: None }));
    // AppearanceWidget: the font is a launcher setting.
    if let Ok(settings) = bora_engine::settings::console(Some(data), None) {
        show_settings(ui, &settings);
    }

    let (weak, shared) = (ui.as_weak(), state.clone());
    ui.on_console_action(move |action| {
        let Some(ui) = weak.upgrade() else { return };
        let mut state = shared.borrow_mut();
        let state = &mut *state;
        match action {
            ConsoleAction::KeepUpdating => {
                if let Some(model) = state.model() {
                    model.suspend(!ui.get_console_keep_updating());
                }
            }
            ConsoleAction::Upload => {
                // `LogPage::on_btnPaste_clicked`: the upload is noted in the log, then the log is uploaded.
                let Some(id) = state.shown.clone().filter(|id| state.logs.contains_key(id)) else { return };
                state.append(LAUNCHER, format!("Log upload triggered at: {}", now()));
                let text = state.model().map(|m| m.to_plain_text()).unwrap_or_default();
                let shared = shared.clone();
                let data = state.data.clone();
                // The answer may come at once; the state is borrowed until this returns.
                let weak = ui.as_weak();
                slint::Timer::single_shot(std::time::Duration::ZERO, move || {
                    let Some(ui) = weak.upgrade() else { return };
                    crate::paste::upload(&ui, &data, "Minecraft Log", text, move |_, outcome| {
                        let mut state = shared.borrow_mut();
                        match outcome {
                            crate::paste::Outcome::Uploaded(link) => state.append_to(&id, LAUNCHER, format!("Log uploaded to: {link}")),
                            crate::paste::Outcome::Failed(e) => state.append_to(&id, ERROR, format!("Log upload failed: {e}")),
                            crate::paste::Outcome::Canceled => state.append_to(&id, ERROR, "Log upload canceled".into()),
                        }
                    });
                });
            }
            ConsoleAction::Copy => {
                if state.model().is_none() {
                    return;
                }
                state.append(LAUNCHER, format!("Clipboard copy at: {}", now()));
                let text = state.model().map(|m| m.to_plain_text()).unwrap_or_default();
                if state.clipboard.is_none() {
                    state.clipboard = copypasta::ClipboardContext::new().ok();
                }
                use copypasta::ClipboardProvider;
                let copied = state.clipboard.as_mut().map(|c| c.set_contents(text).map_err(|e| e.to_string()));
                ui.set_status_text(match copied {
                    Some(Ok(())) => "Log copied to the clipboard".into(),
                    Some(Err(e)) => format!("Could not copy the log: {e}").into(),
                    None => "There is no clipboard".into(),
                });
            }
            ConsoleAction::Clear => {
                if let Some(model) = state.model() {
                    model.clear();
                    state.view.set_vec(Vec::new());
                    state.cursor = Cursor::default();
                }
            }
            ConsoleAction::Find | ConsoleAction::FindPrevious => {
                let Some(model) = state.shown.as_ref().and_then(|id| state.logs.get(id)).map(|l| &l.model) else { return };
                let what = ui.get_console_search().to_string();
                let reverse = action == ConsoleAction::FindPrevious;
                let Some(found) = find_next(model.lines().map(|(_, l)| l.as_str()), state.cursor, &what, reverse) else { return };
                state.cursor = found;
                ui.invoke_console_show_row(found.row as i32);
            }
        }
        ui.set_console_found(state.found_row());
    });
    state
}

/// A launch starts: a new launch task has a new log (`LaunchTask::getLogModel`),
/// which takes the page's "Keep updating" (`LogPage::UIToModelState`).
pub fn start(ui: &MainWindow, state: &Shared, instance: &str) {
    {
        let mut state = state.borrow_mut();
        let settings = bora_engine::settings::console(Some(&state.data), Some(instance)).ok();
        let defaults = || bora_engine::settings::Console {
            max_lines: 100_000,
            overflow_stop: true,
            show: false,
            show_on_error: true,
            auto_close: false,
            font: "Monospace".into(),
            font_size: 11,
        };
        let settings = settings.unwrap_or_else(defaults);
        let mut model = LogModel::new(settings.max_lines, settings.overflow_stop);
        model.suspend(!ui.get_console_keep_updating());
        // LaunchController::launchInstance: ShowConsole opens the console.
        let tab = ui.get_current_tab();
        let tab_before = (tab != 0).then_some(tab);
        if settings.show {
            ui.set_current_tab(0);
        }
        state.logs.insert(instance.to_owned(), Log { model, settings, tab_before });
    }
    show(ui, state, Some(instance));
}

/// The selected instance changed: its log is shown (none if it was not launched).
pub fn show(ui: &MainWindow, state: &Shared, instance: Option<&str>) {
    let mut state = state.borrow_mut();
    let state = &mut *state;
    state.shown = instance.map(str::to_owned);
    state.cursor = Cursor::default();
    let log = instance.and_then(|id| state.logs.get(id));
    let rows: Vec<ConsoleRow> = log.map(|l| l.model.lines().map(|(level, text)| ConsoleRow { text: text.as_str().into(), level: *level }).collect()).unwrap_or_default();
    state.view.set_vec(rows);
    ui.set_console_found(-1);
    ui.set_console_has_log(log.is_some());
    if let Some(log) = log {
        show_settings(ui, &log.settings);
    }
}

/// Lines from the launch of `instance`.
pub fn push(state: &Shared, instance: &str, rows: impl IntoIterator<Item = ConsoleRow>) {
    let mut state = state.borrow_mut();
    for row in rows {
        state.append_to(instance, row.level, row.text.into());
    }
}

/// The launch ended: `LaunchController::onFailed` shows the console
/// (`ShowConsoleOnError`), `Application::controllerFinished` closes it after a
/// success (`AutoCloseConsole`) — here, back to the tab shown at launch. Only
/// for the instance whose log is shown.
pub fn finished(ui: &MainWindow, state: &Shared, instance: &str, succeeded: bool) {
    let state = state.borrow();
    if state.shown.as_deref() != Some(instance) {
        return;
    }
    let Some(log) = state.logs.get(instance) else { return };
    if !succeeded && log.settings.show_on_error {
        ui.set_current_tab(0);
    } else if succeeded
        && log.settings.auto_close
        && ui.get_current_tab() == 0
        && let Some(tab) = log.tab_before
    {
        ui.set_current_tab(tab);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(m: &LogModel) -> Vec<(i32, &str)> {
        m.lines().map(|(l, t)| (*l, t.as_str())).collect()
    }

    // LogModel::append with ConsoleOverflowStop: the last free line becomes the
    // Fatal overflow message, then nothing more is kept.
    #[test]
    fn overflow_stops() {
        let mut m = LogModel::new(3, true);
        assert_eq!(m.append(2, "a".into()), Change::Pushed);
        assert_eq!(m.append(2, "b".into()), Change::Pushed);
        assert_eq!(m.append(5, "c".into()), Change::Pushed);
        assert_eq!(m.append(2, "d".into()), Change::Dropped);
        let lines = texts(&m);
        assert_eq!(&lines[..2], [(2, "a"), (2, "b")]);
        assert_eq!(lines[2].0, FATAL);
        assert!(lines[2].1.starts_with("Stopped watching the game log because the log length surpassed 3 lines.\nYou may"));
        assert_eq!(m.to_plain_text().lines().count(), 4);
    }

    // Without ConsoleOverflowStop the oldest lines are thrown away.
    #[test]
    fn overflow_rotates() {
        let mut m = LogModel::new(2, false);
        for t in ["a", "b"] {
            assert_eq!(m.append(2, t.into()), Change::Pushed);
        }
        assert_eq!(m.append(2, "c".into()), Change::Rotated);
        assert_eq!(texts(&m), [(2, "b"), (2, "c")]);
        assert_eq!(m.to_plain_text(), "b\nc\n");
    }

    // LogModel::suspend ("Keep updating" off) drops lines; clear empties.
    #[test]
    fn suspend_and_clear() {
        let mut m = LogModel::new(10, true);
        m.append(2, "a".into());
        m.suspend(true);
        assert_eq!(m.append(2, "b".into()), Change::Dropped);
        m.suspend(false);
        m.append(2, "c".into());
        assert_eq!(m.to_plain_text(), "a\nc\n");
        m.clear();
        assert_eq!(m.to_plain_text(), "");
    }

    // LogView::findNext: case-insensitive, from the cursor, once around.
    #[test]
    fn find_wraps_around() {
        let lines = ["Hello world", "nothing", "WORLD again world"];
        let find = |c: Cursor, what: &str, rev: bool| find_next(lines.iter().copied(), c, what, rev);
        let c = |row, start, end| Cursor { row, start, end };
        let first = find(Cursor::default(), "world", false).unwrap();
        assert_eq!(first, c(0, 6, 11));
        assert_eq!(find(first, "world", false), Some(c(2, 0, 5)));
        assert_eq!(find(c(2, 0, 5), "world", false), Some(c(2, 12, 17)));
        // past the last match: around to the first
        assert_eq!(find(c(2, 12, 17), "world", false), Some(first));
        // backward: before the selection, then around from the end
        assert_eq!(find(c(2, 12, 17), "world", true), Some(c(2, 0, 5)));
        assert_eq!(find(first, "world", true), Some(c(2, 12, 17)));
        assert_eq!(find(Cursor::default(), "world", true), Some(c(2, 12, 17)));
        // at the start, nothing found = no second round
        assert_eq!(find(Cursor::default(), "absent", false), None);
        assert_eq!(find(first, "", false), None);
    }
}
