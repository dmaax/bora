//! The "Other logs" tab: port of `ui/pages/instance/OtherLogsPage.cpp` over
//! `bora_engine::logs`, shown with the console's `LogModel` and level colours.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use bora_engine::logs::{self, Outcome};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::console::{Cursor, LogModel, find_next};
use crate::downloads::Selected;
use crate::{ConsoleRow, MainWindow, OtherLogsAction, OtherLogsState};

#[derive(Default)]
struct State {
    instance: String,
    files: Vec<String>,
    /// `m_currentFile`
    current: Option<String>,
    model: Option<LogModel>,
    cursor: Cursor,
    /// Delete one file (`Some`) or all of them (`None`), once confirmed.
    asked: Option<Option<String>>,
    loaded: i32,
    /// The X11 clipboard only serves its text while this lives.
    clipboard: Option<copypasta::ClipboardContext>,
}

type Shared = Rc<RefCell<State>>;

fn show(ui: &MainWindow, state: &State) {
    let g = ui.global::<OtherLogsState>();
    let rows: Vec<ConsoleRow> = state.model.iter().flat_map(|m| m.lines()).map(|(level, text)| ConsoleRow { text: text.as_str().into(), level: *level }).collect();
    g.set_lines(ModelRc::new(VecModel::from(rows)));
    g.set_has_file(state.current.is_some());
    g.set_found(if state.cursor.start == state.cursor.end { -1 } else { state.cursor.row as i32 });
}

/// `OtherLogsPage::reload`
fn load(ui: &MainWindow, data: &Path, state: &mut State) {
    let g = ui.global::<OtherLogsState>();
    g.set_message("".into());
    state.cursor = Cursor::default();
    let Some(name) = state.current.clone() else {
        state.model = None;
        return show(ui, state);
    };
    // The log model of the page: the instance's console limits.
    let settings = bora_engine::settings::console(Some(data), Some(&state.instance)).ok();
    let (max_lines, stop) = settings.as_ref().map_or((100_000, true), |s| (s.max_lines, s.overflow_stop));
    if let Some(s) = &settings {
        g.set_font_family(s.font.as_str().into());
        g.set_font_size(s.font_size as f32 * 96.0 / 72.0);
    }
    let mut model = LogModel::new(max_lines, stop);
    model.set_overflow_message(format!("Cannot display this log since the log length surpassed {max_lines} lines."));
    let result = logs::read(Some(data), &state.instance, &name, |level, line| {
        model.append(crate::api_level_index(level), line);
        model.is_over_flow()
    });
    match result {
        Ok(Outcome::Done) => {}
        Ok(Outcome::Message(text)) => {
            // `setPlainText`: the text replaces the log.
            model.clear();
            model.append(0, text);
        }
        Err(e) => {
            g.set_message(format!("{e:#}").into());
            state.current = None;
            model.clear();
        }
    }
    state.model = Some(model);
    state.loaded += 1;
    g.set_loaded(state.loaded);
    show(ui, state);
}

/// `OtherLogsPage::populateSelectLogBox`: the file shown stays shown (not
/// read again); otherwise the first one is.
fn refresh(ui: &MainWindow, data: &Path, state: &mut State, instance: Option<Selected>) {
    let g = ui.global::<OtherLogsState>();
    let id = instance.map(|i| i.id).unwrap_or_default();
    if id != state.instance {
        *state = State { instance: id.clone(), clipboard: state.clipboard.take(), ..Default::default() };
        g.set_question("".into());
    }
    let files = if id.is_empty() { Ok(Vec::new()) } else { logs::paths(Some(data), &id) };
    let files = files.unwrap_or_else(|e| {
        g.set_message(format!("{e:#}").into());
        Vec::new()
    });
    g.set_files(ModelRc::new(VecModel::from(files.iter().map(|f| f.as_str().into()).collect::<Vec<_>>())));
    state.files = files;
    if let Some(index) = state.current.as_ref().and_then(|c| state.files.iter().position(|f| f == c)) {
        g.set_file(index as i32);
        return show(ui, state);
    }
    let first = state.files.first().cloned();
    g.set_file(if first.is_some() { 0 } else { -1 });
    state.current = first;
    load(ui, data, state);
}

pub fn setup(ui: &MainWindow, data: &Path, selected: impl Fn() -> Option<Selected> + 'static) {
    let state = Shared::default();
    let (weak, shared, dir): (_, _, PathBuf) = (ui.as_weak(), state, data.to_owned());
    ui.global::<OtherLogsState>().on_action(move |action| {
        let Some(ui) = weak.upgrade() else { return };
        let g = ui.global::<OtherLogsState>();
        let mut state = shared.borrow_mut();
        let state = &mut *state;
        match action {
            OtherLogsAction::Refresh => refresh(&ui, &dir, state, selected()),
            OtherLogsAction::Select => {
                state.current = usize::try_from(g.get_file()).ok().and_then(|i| state.files.get(i)).cloned();
                load(&ui, &dir, state);
            }
            OtherLogsAction::Reload => load(&ui, &dir, state),
            OtherLogsAction::Upload => {
                // `OtherLogsPage::on_btnPaste_clicked`: the file's name, or the page's.
                let Some(model) = &state.model else { return };
                let name = state.current.clone().unwrap_or_else(|| "Other logs".into());
                crate::paste::upload(&ui, &dir, &name, model.to_plain_text(), |ui, outcome| {
                    if let crate::paste::Outcome::Failed(e) = outcome {
                        ui.set_status_text(format!("Log upload failed: {e}").into());
                    }
                });
            }
            OtherLogsAction::Copy => {
                let text = state.model.as_ref().map(LogModel::to_plain_text).unwrap_or_default();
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
            OtherLogsAction::Delete => {
                let Some(name) = state.current.clone() else { return };
                g.set_question(format!("You are about to delete \"{name}\". This may be permanent and it will be gone from the logs folder. Are you sure?").into());
                state.asked = Some(Some(name));
            }
            OtherLogsAction::DeleteAll => {
                if state.files.is_empty() {
                    return;
                }
                let question = if state.files.len() > 5 {
                    "Are you sure you want to delete all log files?".to_owned()
                } else {
                    format!("Are you sure you want to delete all these files?\n{}", state.files.join("\n"))
                };
                g.set_question(question.into());
                state.asked = Some(None);
            }
            OtherLogsAction::Confirm => {
                g.set_question("".into());
                let Some(asked) = state.asked.take() else { return };
                let failed = match asked {
                    Some(name) => logs::delete(Some(&dir), &state.instance, &name).err().map(|e| format!("{e:#}")),
                    None => match logs::delete_all(Some(&dir), &state.instance) {
                        Ok(failed) if failed.is_empty() => None,
                        Ok(failed) if failed.len() > 5 => Some("Couldn't delete some files!".into()),
                        Ok(failed) => Some(format!("Couldn't delete some files:\n{}", failed.join("\n"))),
                        Err(e) => Some(format!("{e:#}")),
                    },
                };
                // The folder watcher of Prism lists the files again.
                refresh(&ui, &dir, state, selected());
                if let Some(failed) = failed {
                    g.set_message(failed.into());
                }
            }
            OtherLogsAction::Cancel => {
                g.set_question("".into());
                state.asked = None;
            }
            OtherLogsAction::Find | OtherLogsAction::FindPrevious => {
                let Some(model) = &state.model else { return };
                let what = g.get_search().to_string();
                if let Some(found) = find_next(model.lines().map(|(_, l)| l.as_str()), state.cursor, &what, action == OtherLogsAction::FindPrevious) {
                    state.cursor = found;
                    g.set_found(found.row as i32);
                }
            }
        }
    });
}
