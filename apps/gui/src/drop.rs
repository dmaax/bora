//! Files dropped onto the main window (`InstanceView::dropEvent`,
//! `MainWindow::processURLs`): an instance or modpack opens the import dialog
//! with its path. winit reports dropped files and folders only (X11, Windows,
//! macOS; not Wayland), never URLs, and does not identify resources (D-041).
//! The window's winit event filter also passes on system theme changes.

use std::path::Path;

use slint::ComponentHandle;
use slint::winit_030::{EventResult, WinitWindowAccessor, winit};

use crate::MainWindow;

/// What a dropped path does.
#[derive(Debug, PartialEq, Eq)]
enum Dropped {
    /// The import dialog, with this path.
    Import,
    /// A message for the status bar.
    Refused(String),
}

/// `ResourceUtils::identify` would send mods to `ImportResourceDialog`, which
/// does not exist here; everything else is an instance or a modpack for
/// `addInstance`, as in Prism.
fn classify(path: &Path) -> Dropped {
    if !path.exists() {
        return Dropped::Refused(format!("Ignoring invalid path {}", path.display()));
    }
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    if path.is_file() && matches!(ext.as_deref(), Some("jar" | "litemod")) {
        return Dropped::Refused("Mods cannot be dropped onto the window yet; use the Mods tab.".into());
    }
    Dropped::Import
}

pub fn setup(ui: &MainWindow) {
    let weak = ui.as_weak();
    ui.window().on_winit_window_event(move |_, event| {
        match event {
            winit::event::WindowEvent::ThemeChanged(theme) => crate::appearance::set_system_dark(*theme == winit::window::Theme::Dark),
            winit::event::WindowEvent::DroppedFile(path) => {
                let (weak, path) = (weak.clone(), path.clone());
                // Outside winit's event handler, as Prism queues processURLs; a
                // posted event also wakes the loop to redraw.
                let _ = slint::invoke_from_event_loop(move || {
                    let Some(ui) = weak.upgrade() else { return };
                    match classify(&path) {
                        Dropped::Refused(message) => ui.set_status_text(message.into()),
                        // an import running keeps its dialog
                        Dropped::Import if ui.get_show_import() && ui.get_download_busy() => {}
                        Dropped::Import => {
                            if !ui.get_show_import() {
                                ui.invoke_open_import();
                            }
                            ui.set_import_path(path.to_string_lossy().as_ref().into());
                            ui.invoke_import_path_edited();
                        }
                    }
                });
            }
            _ => {}
        }
        EventResult::Propagate
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_drop_does() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["pack.zip", "pack.mrpack", "Mod.JAR", "notes.txt"] {
            std::fs::write(dir.path().join(name), b"x").unwrap();
        }
        assert_eq!(classify(&dir.path().join("pack.zip")), Dropped::Import);
        assert_eq!(classify(&dir.path().join("pack.mrpack")), Dropped::Import);
        assert_eq!(classify(dir.path()), Dropped::Import);
        // not a resource: Prism tries it as an instance too
        assert_eq!(classify(&dir.path().join("notes.txt")), Dropped::Import);
        assert!(matches!(classify(&dir.path().join("Mod.JAR")), Dropped::Refused(_)));
        assert!(matches!(classify(&dir.path().join("gone.zip")), Dropped::Refused(_)));
    }
}
