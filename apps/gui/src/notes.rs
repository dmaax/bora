//! The Notes tab (`ui/pages/instance/NotesPage.cpp`), over `bora_engine::instances`.
//!
//! Prism applies the page when the instance window closes; here the notes
//! are saved with "Save", or when another instance is shown.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use slint::ComponentHandle;

use crate::{MainWindow, NotesState};

#[derive(Clone)]
pub struct Notes {
    dir: PathBuf,
    /// The instance shown.
    instance: Rc<RefCell<Option<String>>>,
}

impl Notes {
    fn save(&self, ui: &MainWindow) {
        let state = ui.global::<NotesState>();
        let Some(id) = self.instance.borrow().clone() else { return };
        if !state.get_modified() {
            return;
        }
        match bora_engine::instances::set_notes(Some(&self.dir), &id, &state.get_text()) {
            Ok(()) => {
                state.set_modified(false);
                ui.set_status_text("Notes saved".into());
            }
            Err(e) => ui.set_status_text(format!("Notes not saved: {e:#}").into()),
        }
    }

    fn load(&self, ui: &MainWindow) {
        let state = ui.global::<NotesState>();
        let id = self.instance.borrow().clone();
        let text = id.as_deref().map(|id| bora_engine::instances::notes(Some(&self.dir), id).unwrap_or_default()).unwrap_or_default();
        state.set_text(text.into());
        state.set_modified(false);
        state.set_has_instance(id.is_some());
    }

    /// Shows the notes of `id`; changed notes of the instance shown before are saved.
    pub fn show(&self, ui: &MainWindow, id: Option<&str>) {
        if self.instance.borrow().as_deref() == id && ui.global::<NotesState>().get_modified() {
            return;
        }
        self.save(ui);
        *self.instance.borrow_mut() = id.map(str::to_owned);
        self.load(ui);
    }
}

pub fn setup(ui: &MainWindow, data: &Path) -> Notes {
    let notes = Notes { dir: data.to_owned(), instance: Rc::default() };
    let state = ui.global::<NotesState>();
    let (weak, n) = (ui.as_weak(), notes.clone());
    state.on_save(move || {
        if let Some(ui) = weak.upgrade() {
            n.save(&ui);
        }
    });
    let (weak, n) = (ui.as_weak(), notes.clone());
    state.on_revert(move || {
        if let Some(ui) = weak.upgrade() {
            n.load(&ui);
        }
    });
    notes
}
