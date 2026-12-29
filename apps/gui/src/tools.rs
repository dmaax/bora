//! The Tools page of the launcher settings (`ui/pages/global/ExternalToolsPage.cpp`)
//! over `bora_engine::tools`: the text editor, the two profilers' paths with
//! their checks, and the world tools.

use std::path::{Path, PathBuf};

use bora_engine::tools::{self, Tools};
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::i18n::tr;
use crate::{MainWindow, ToolField, ToolsState, WorldToolRow};

fn say(ui: &MainWindow, text: String, error: bool) {
    let state = ui.global::<ToolsState>();
    state.set_message(text.into());
    state.set_message_is_error(error);
}

/// The result of a check, as the page's message boxes say it.
fn check_message(field: ToolField, path: &str, data: &Path) -> (String, bool) {
    let (result, name) = match field {
        ToolField::Jprofiler => (tools::check_jprofiler(path, data), "JProfiler"),
        ToolField::Jvisualvm => (tools::check_jvisualvm(path, data), "VisualVM"),
        ToolField::JsonEditor => (tools::check_json_editor(path, data), ""),
    };
    match (result, field) {
        (Ok(()), ToolField::JsonEditor) => (String::new(), false),
        (Ok(()), _) => (tr("ExternalToolsPage", &format!("{name} setup seems to be OK")), false),
        (Err(e), ToolField::JsonEditor) => (tr("ExternalToolsPage", e), true),
        // The checks' errors are `QObject::tr`.
        (Err(e), _) => (tr("ExternalToolsPage", &format!("Error while checking {name} install:\n{{}}")).replace("{0}", &tr("QObject", e)), true),
    }
}

fn rows(state: &ToolsState) -> Vec<WorldToolRow> {
    state.get_world_tools().iter().collect()
}

/// The saved world tools' names, for the worlds page.
fn publish_names(ui: &MainWindow, data: &Path) {
    let names: Vec<slint::SharedString> = tools::world_tool_names(Some(data)).unwrap_or_default().into_iter().map(|(name, _)| name.into()).collect();
    ui.global::<ToolsState>().set_world_tool_names(ModelRc::new(VecModel::from(names)));
}

pub fn setup(ui: &MainWindow, data: &Path) {
    let state = ui.global::<ToolsState>();
    publish_names(ui, data);

    let (weak, dir) = (ui.as_weak(), data.to_owned());
    state.on_open(move || {
        let Some(ui) = weak.upgrade() else { return };
        match tools::load(Some(&dir)) {
            Ok(t) => {
                let state = ui.global::<ToolsState>();
                state.set_jprofiler(t.jprofiler.into());
                state.set_jvisualvm(t.jvisualvm.into());
                state.set_json_editor(t.json_editor.into());
                let rows: Vec<WorldToolRow> = t.world_tools.into_iter().map(|(name, command)| WorldToolRow { name: name.into(), command: command.into() }).collect();
                state.set_world_tools(ModelRc::new(VecModel::from(rows)));
                state.set_current_tool(-1);
                say(&ui, String::new(), false);
                state.set_shown(true);
            }
            Err(e) => ui.set_status_text(format!("{e:#}").into()),
        }
    });

    let (weak, dir) = (ui.as_weak(), data.to_owned());
    state.on_check(move |field| {
        let Some(ui) = weak.upgrade() else { return };
        let state = ui.global::<ToolsState>();
        let path = if field == ToolField::Jprofiler { state.get_jprofiler() } else { state.get_jvisualvm() };
        let (text, error) = check_message(field, &path, &dir);
        say(&ui, text, error);
    });

    let (weak, dir) = (ui.as_weak(), data.to_owned());
    state.on_browse(move |field| {
        let (weak, dir) = (weak.clone(), dir.clone());
        let _ = slint::spawn_local(async move {
            let Some(ui) = weak.upgrade() else { return };
            let state = ui.global::<ToolsState>();
            let current = match field {
                ToolField::Jprofiler => state.get_jprofiler(),
                ToolField::Jvisualvm => state.get_jvisualvm(),
                ToolField::JsonEditor => state.get_json_editor(),
            };
            let start = if current.is_empty() && field == ToolField::JsonEditor && cfg!(target_os = "linux") { PathBuf::from("/usr/bin") } else { dir.join(current.as_str()) };
            let dialog = rfd::AsyncFileDialog::new().set_directory(if start.is_dir() { start.clone() } else { start.parent().map(Path::to_owned).unwrap_or_default() });
            let picked = match field {
                ToolField::Jprofiler => dialog.set_title(tr("ExternalToolsPage", "JProfiler Folder")).pick_folder().await,
                ToolField::Jvisualvm => dialog.set_title(tr("ExternalToolsPage", "VisualVM Executable")).pick_file().await,
                ToolField::JsonEditor => dialog.set_title(tr("ExternalToolsPage", "Text Editor")).pick_file().await,
            };
            let Some(picked) = picked else { return };
            let path = tools::normalize(&picked.path().to_string_lossy(), &dir);
            let (text, error) = check_message(field, &path, &dir);
            // Prism asks again after an error; here the path is left as it was.
            if error {
                say(&ui, text, true);
                return;
            }
            say(&ui, String::new(), false);
            match field {
                ToolField::Jprofiler => state.set_jprofiler(path.into()),
                ToolField::Jvisualvm => state.set_jvisualvm(path.into()),
                ToolField::JsonEditor => state.set_json_editor(path.into()),
            }
        });
    });

    let weak = ui.as_weak();
    state.on_browse_world_tool(move |i| {
        let weak = weak.clone();
        let _ = slint::spawn_local(async move {
            let picked = rfd::AsyncFileDialog::new().set_title(tr("ExternalToolsPage", "Select Executable")).pick_file().await;
            let (Some(picked), Some(ui)) = (picked, weak.upgrade()) else { return };
            let state = ui.global::<ToolsState>();
            let path = picked.path().to_owned();
            if tools::check_json_editor(&path.to_string_lossy(), Path::new("/")).is_err() {
                say(&ui, tr("ExternalToolsPage", "The selected file is not executable"), true);
                return;
            }
            let model = state.get_world_tools();
            let Some(mut row) = model.row_data(i as usize) else { return };
            row.command = tools::world_tool_for(&path.to_string_lossy()).into();
            if row.name.trim().is_empty() {
                // QFileInfo::baseName
                let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                row.name = file.split('.').next().unwrap_or_default().into();
            }
            model.set_row_data(i as usize, row);
        });
    });

    let weak = ui.as_weak();
    state.on_add_world_tool(move || {
        let Some(ui) = weak.upgrade() else { return };
        let state = ui.global::<ToolsState>();
        let mut list = rows(&state);
        list.push(WorldToolRow::default());
        state.set_current_tool(list.len() as i32 - 1);
        state.set_world_tools(ModelRc::new(VecModel::from(list)));
    });

    let weak = ui.as_weak();
    state.on_remove_world_tool(move || {
        let Some(ui) = weak.upgrade() else { return };
        let state = ui.global::<ToolsState>();
        let mut list = rows(&state);
        let i = state.get_current_tool();
        if i >= 0 && (i as usize) < list.len() {
            list.remove(i as usize);
        }
        state.set_current_tool(-1);
        state.set_world_tools(ModelRc::new(VecModel::from(list)));
    });

    let (weak, dir) = (ui.as_weak(), data.to_owned());
    state.on_save(move || {
        let Some(ui) = weak.upgrade() else { return };
        let state = ui.global::<ToolsState>();
        let values = Tools {
            jprofiler: state.get_jprofiler().into(),
            jvisualvm: state.get_jvisualvm().into(),
            json_editor: state.get_json_editor().into(),
            world_tools: rows(&state).into_iter().map(|r| (r.name.into(), r.command.into())).collect(),
        };
        match tools::save(Some(&dir), &values) {
            Ok(()) => {
                state.set_shown(false);
                publish_names(&ui, &dir);
            }
            Err(e) => say(&ui, format!("Not saved: {e:#}"), true),
        }
    });
}
