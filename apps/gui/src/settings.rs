//! The "Settings…" dialog of an instance or of the launcher, over `bora_engine::settings`.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use bora_engine::settings::{self, Kind, Row};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::downloads::Selected;
use crate::{MainWindow, SettingKind, SettingRow};

fn shown(rows: &[Row], accounts: &[SharedString]) -> Vec<SettingRow> {
    let mut group = 0;
    let row = |(i, row): (usize, &Row)| {
        let kind = match row.kind {
            Kind::Group => {
                group = i as i32;
                SettingKind::Group
            }
            Kind::Check => SettingKind::Check,
            Kind::Text | Kind::Url => SettingKind::Text,
            Kind::Secret => SettingKind::Secret,
            Kind::Number(_) => SettingKind::Number,
            Kind::Variables => SettingKind::Lines,
            Kind::Account | Kind::Choice(_) => SettingKind::Choice,
        };
        let options: Vec<SharedString> = match row.kind {
            Kind::Account => accounts.to_vec(),
            Kind::Choice(options) => options.iter().map(|o| o.1.into()).collect(),
            _ => Vec::new(),
        };
        let option = options.iter().position(|o| *o == row.text).unwrap_or(0) as i32;
        SettingRow { kind, options: ModelRc::new(VecModel::from(options)), option, label: row.label.into(), text: row.text.as_str().into(), checked: row.checked, group, fixed: row.id.is_empty() }
    };
    rows.iter().enumerate().map(row).collect()
}

fn show_notice(ui: &MainWindow, rows: &[Row]) {
    let notice = settings::memory_notice(rows);
    ui.set_settings_notice(notice.map(|n| n.0).unwrap_or_default().into());
    ui.set_settings_notice_red(notice.is_some_and(|n| n.1));
}

pub fn setup(ui: &MainWindow, data: &Path, selected: impl Fn() -> Option<Selected> + 'static) {
    // The instance being edited (`None` = the launcher).
    let state: Rc<RefCell<(Option<String>, Vec<Row>)>> = Rc::default();

    let (weak, shared, dir) = (ui.as_weak(), state.clone(), data.to_owned());
    ui.on_open_settings(move |of_instance| {
        let Some(ui) = weak.upgrade() else { return };
        let instance = if of_instance { selected() } else { None };
        if of_instance && instance.is_none() {
            return;
        }
        // The launch writes the same file.
        if instance.as_ref().map_or(ui.get_busy(), |i| i.running) {
            ui.set_status_text("Close the game before changing the settings".into());
            return;
        }
        let (id, title, hint) = match instance {
            Some(i) => (Some(i.id), format!("Settings of {}", i.name), "Groups that are not checked use the launcher's settings."),
            None => (None, "Launcher settings".to_owned(), "Instances can override some of these settings."),
        };
        match settings::load(Some(&dir), id.as_deref()) {
            Ok(mut rows) => {
                // The selector shows the first account until another is chosen.
                let accounts: Vec<SharedString> = ui.get_accounts().iter().collect();
                let first = accounts.first().cloned().unwrap_or_default();
                for row in rows.iter_mut().filter(|r| r.kind == Kind::Account && r.text.is_empty()) {
                    row.text = first.as_str().into();
                }
                ui.set_settings_launcher(id.is_none());
                ui.set_settings_title(title.into());
                ui.set_settings_hint(hint.into());
                ui.set_settings_rows(ModelRc::new(VecModel::from(shown(&rows, &accounts))));
                ui.set_settings_message("".into());
                show_notice(&ui, &rows);
                ui.set_show_settings(true);
                *shared.borrow_mut() = (id, rows);
            }
            Err(e) => ui.set_status_text(format!("{e:#}").into()),
        }
    });

    // JavaSettingsWidget: the thresholds follow the spin boxes.
    let (weak, shared) = (ui.as_weak(), state.clone());
    ui.on_settings_edited(move || {
        let Some(ui) = weak.upgrade() else { return };
        let mut rows = shared.borrow().1.clone();
        for (row, edited) in rows.iter_mut().zip(ui.get_settings_rows().iter()) {
            row.text = edited.text.into();
        }
        show_notice(&ui, &rows);
    });

    let (weak, dir) = (ui.as_weak(), data.to_owned());
    ui.on_save_settings(move || {
        let Some(ui) = weak.upgrade() else { return };
        let (id, rows) = &mut *state.borrow_mut();
        for (row, edited) in rows.iter_mut().zip(ui.get_settings_rows().iter()) {
            row.text = edited.text.into();
            row.checked = edited.checked;
        }
        match settings::save(Some(&dir), id.as_deref(), rows) {
            Ok(()) => {
                ui.set_show_settings(false);
                crate::appearance::settings_saved(&ui);
                ui.invoke_refresh();
                ui.set_status_text("Settings saved".into());
            }
            Err(e) => ui.set_settings_message(format!("Not saved: {e:#}").into()),
        }
    });
}
