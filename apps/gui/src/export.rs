//! Exporting the selected instance, over `bora_engine::export`.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use bora_engine::export::{self, FlameOptions, PackOptions};
use slint::ComponentHandle;

use crate::accounts::block_on;
use crate::downloads::Selected;
use crate::{ExportState, MainWindow};

const MODRINTH: i32 = 1;
const CURSEFORGE: i32 = 2;

/// The new extension for the path, when it still has the other one.
fn with_extension(path: &str, modrinth: bool) -> String {
    let (old, new) = if modrinth { (".zip", ".mrpack") } else { (".mrpack", ".zip") };
    match path.strip_suffix(old) {
        Some(stem) => format!("{stem}{new}"),
        None => path.to_owned(),
    }
}

pub fn setup(ui: &MainWindow, data: &Path, selected: impl Fn() -> Option<Selected> + 'static) {
    // The instance the dialog is about.
    let current: Rc<RefCell<String>> = Rc::default();
    let state = ui.global::<ExportState>();

    let (weak, shared, dir) = (ui.as_weak(), current.clone(), data.to_owned());
    state.on_open(move || {
        let (Some(ui), Some(instance)) = (weak.upgrade(), selected()) else { return };
        let (options, name) = match export::pack_defaults(Some(&dir), &instance.id) {
            Ok(found) => found,
            Err(e) => return ui.set_status_text(format!("{e:#}").into()),
        };
        let state = ui.global::<ExportState>();
        state.set_title(format!("Export {}", instance.name).into());
        state.set_message("".into());
        state.set_busy(false);
        state.set_format(0);
        state.set_instance_name(name.as_str().into());
        state.set_name(options.name.into());
        state.set_version(options.version.into());
        state.set_summary(options.summary.into());
        state.set_optional_files(options.optional_files);
        if let Ok(flame) = export::flame_defaults(Some(&dir), &instance.id) {
            state.set_author(flame.author.into());
            state.set_recommend_ram(flame.recommend_ram);
            state.set_recommended_ram(flame.recommended_ram.to_string().into());
        }
        state.set_path(export::suggested_file(&name, false).to_string_lossy().as_ref().into());
        state.set_show(true);
        *shared.borrow_mut() = instance.id;
    });

    let weak = ui.as_weak();
    state.on_format_changed(move || {
        let Some(ui) = weak.upgrade() else { return };
        let state = ui.global::<ExportState>();
        state.set_path(with_extension(&state.get_path(), state.get_format() == MODRINTH).into());
    });

    let weak = ui.as_weak();
    state.on_browse(move || {
        let weak = weak.clone();
        let _ = slint::spawn_local(async move {
            let Some(ui) = weak.upgrade() else { return };
            let state = ui.global::<ExportState>();
            let path = PathBuf::from(state.get_path().as_str());
            let mut dialog = rfd::AsyncFileDialog::new().set_title(state.get_title().as_str());
            dialog = match state.get_format() {
                MODRINTH => dialog.add_filter("Modrinth pack", &["mrpack", "zip"]),
                CURSEFORGE => dialog.add_filter("CurseForge pack", &["zip"]),
                _ => dialog.add_filter("Zip", &["zip"]),
            };
            if let Some(parent) = path.parent().filter(|p| p.is_dir()) {
                dialog = dialog.set_directory(parent);
            }
            if let Some(name) = path.file_name() {
                dialog = dialog.set_file_name(name.to_string_lossy());
            }
            drop(ui);
            let picked = dialog.save_file().await;
            if let (Some(file), Some(ui)) = (picked, weak.upgrade()) {
                ui.global::<ExportState>().set_path(file.path().to_string_lossy().as_ref().into());
            }
        });
    });

    let (weak, dir) = (ui.as_weak(), data.to_owned());
    state.on_accept(move || {
        let Some(ui) = weak.upgrade() else { return };
        let state = ui.global::<ExportState>();
        let id = current.borrow().clone();
        let output = PathBuf::from(state.get_path().trim());
        let format = state.get_format();
        let flame = FlameOptions {
            author: state.get_author().to_string(),
            recommend_ram: state.get_recommend_ram(),
            recommended_ram: state.get_recommended_ram().trim().parse().unwrap_or(0),
        };
        let options = PackOptions {
            name: state.get_name().trim().to_owned(),
            version: state.get_version().trim().to_owned(),
            summary: state.get_summary().to_string(),
            optional_files: state.get_optional_files(),
        };
        state.set_busy(true);
        state.set_message("Exporting…".into());
        let (tx, rx) = tokio::sync::oneshot::channel();
        let (progress_ui, dir) = (ui.as_weak(), dir.clone());
        std::thread::spawn(move || {
            let mut report = |done: usize, total: usize| {
                if done.is_multiple_of(50) || done == total {
                    let _ = progress_ui.upgrade_in_event_loop(move |ui| ui.global::<ExportState>().set_message(format!("Exporting… {done} of {total} files").into()));
                }
            };
            let result = match format {
                MODRINTH => block_on(export::modrinth_pack(Some(&dir), &id, &options, &output, &mut report)),
                CURSEFORGE => block_on(export::curseforge_pack(Some(&dir), &id, &options, &flame, &output, &mut report)),
                _ => export::instance_zip(Some(&dir), &id, &output, &mut report).map(|()| output),
            };
            let _ = tx.send(result);
        });
        let weak = ui.as_weak();
        let _ = slint::spawn_local(async move {
            let (result, Some(ui)) = (rx.await, weak.upgrade()) else { return };
            let state = ui.global::<ExportState>();
            state.set_busy(false);
            match result.unwrap_or_else(|_| Err(anyhow::anyhow!("the export stopped unexpectedly"))) {
                Ok(written) => {
                    state.set_show(false);
                    ui.set_status_text(format!("Exported to {}", written.display()).into());
                }
                Err(e) => state.set_message(format!("{e:#}").into()),
            }
        });
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn extension_follows_the_format() {
        assert_eq!(super::with_extension("/h/A.zip", true), "/h/A.mrpack");
        assert_eq!(super::with_extension("/h/A.mrpack", false), "/h/A.zip");
        assert_eq!(super::with_extension("/h/A.mrpack", true), "/h/A.mrpack");
        assert_eq!(super::with_extension("/h/A", true), "/h/A");
    }
}
