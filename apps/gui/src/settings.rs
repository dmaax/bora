//! The "Settings…" dialog of an instance, over `rl_engine::settings`.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use rl_engine::settings::{self, Kind, Row};
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::downloads::Selected;
use crate::{MainWindow, SettingKind, SettingRow};

fn shown(rows: &[Row]) -> Vec<SettingRow> {
    let mut group = 0;
    let row = |(i, row): (usize, &Row)| {
        let kind = match row.kind {
            Kind::Group => {
                group = i as i32;
                SettingKind::Group
            }
            Kind::Check => SettingKind::Check,
            Kind::Text => SettingKind::Text,
            Kind::Number(_) => SettingKind::Number,
            Kind::Variables => SettingKind::Lines,
            Kind::Account => SettingKind::Account,
        };
        SettingRow { kind, label: row.label.into(), text: row.text.as_str().into(), checked: row.checked, group, fixed: row.id.is_empty() }
    };
    rows.iter().enumerate().map(row).collect()
}

pub fn setup(ui: &MainWindow, data: &Path, selected: impl Fn() -> Option<Selected> + 'static) {
    // The instance being edited.
    let state: Rc<RefCell<(String, Vec<Row>)>> = Rc::default();

    let (weak, shared, dir) = (ui.as_weak(), state.clone(), data.to_owned());
    ui.on_open_settings(move || {
        let (Some(ui), Some(instance)) = (weak.upgrade(), selected()) else { return };
        // The launch writes the same file.
        if instance.running {
            ui.set_status_text("Close the game before changing its settings".into());
            return;
        }
        match settings::load(Some(&dir), &instance.id) {
            Ok(mut rows) => {
                // The selector shows the first account until another is chosen.
                let first = ui.get_accounts().row_data(0).unwrap_or_default();
                for row in rows.iter_mut().filter(|r| r.kind == Kind::Account && r.text.is_empty()) {
                    row.text = first.as_str().into();
                }
                ui.set_settings_title(format!("Settings of {}", instance.name).into());
                ui.set_settings_rows(ModelRc::new(VecModel::from(shown(&rows))));
                ui.set_settings_message("".into());
                ui.set_show_settings(true);
                *shared.borrow_mut() = (instance.id, rows);
            }
            Err(e) => ui.set_status_text(format!("{e:#}").into()),
        }
    });

    let (weak, dir) = (ui.as_weak(), data.to_owned());
    ui.on_save_settings(move || {
        let Some(ui) = weak.upgrade() else { return };
        let (id, rows) = &mut *state.borrow_mut();
        for (row, edited) in rows.iter_mut().zip(ui.get_settings_rows().iter()) {
            row.text = edited.text.into();
            row.checked = edited.checked;
        }
        match settings::save(Some(&dir), id, rows) {
            Ok(()) => {
                ui.set_show_settings(false);
                ui.invoke_refresh();
                ui.set_status_text("Settings saved".into());
            }
            Err(e) => ui.set_settings_message(format!("Not saved: {e:#}").into()),
        }
    });
}
