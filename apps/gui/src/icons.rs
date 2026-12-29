//! Instance icons in the list and the icon picker
//! (`ui/dialogs/IconPickerDialog.cpp`), over `bora_engine::icons`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use bora_instance::icons::{Category, IconList, SUFFIXES};
use slint::{ComponentHandle, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel};

use crate::{IconCell, IconLine, IconState, MainWindow};

/// Pixels the icons are drawn at (the picker's 48, `DecorSizeDelegate`).
const SIZE: u32 = 48;
/// Icons on one line of the picker.
const PER_LINE: usize = 6;

/// The icon list and the images drawn so far.
pub struct Icons {
    dir: PathBuf,
    pub list: IconList,
    images: HashMap<String, Image>,
}

pub type Shared = Rc<RefCell<Icons>>;

impl Icons {
    pub fn load(data: &Path) -> Icons {
        let dir = bora_engine::icons::dir(Some(data)).unwrap_or_else(|_| data.join("icons"));
        Icons { list: IconList::load(&dir), dir, images: HashMap::new() }
    }

    /// Reads the folder again (`IconList::directoryChanged`).
    pub fn reload(&mut self, data: &Path) {
        *self = Icons::load(data);
    }

    /// The image of a key; unknown keys are `grass` (`IconList::getIcon`).
    pub fn image(&mut self, key: &str) -> Image {
        let icon = self.list.get(key);
        let key = icon.key.clone();
        if let Some(image) = self.images.get(&key) {
            return image.clone();
        }
        let image = bora_engine::icons::render(&icon.source(), SIZE)
            .map(|rgba| Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(rgba.as_raw(), rgba.width(), rgba.height())))
            .unwrap_or_default();
        self.images.insert(key, image.clone());
        image
    }
}

/// The instance whose icon is picked: id, name and its `iconKey`.
pub type Current = Rc<dyn Fn() -> Option<(String, String, String)>>;

/// Shows the picker's icons for its category and search text.
fn fill(ui: &MainWindow, icons: &mut Icons) {
    let state = ui.global::<IconState>();
    let category = Category::ALL.get(state.get_category() as usize).copied().unwrap_or(Category::Any);
    let keys: Vec<(String, String)> = icons.list.picker(category, &state.get_query()).iter().map(|i| (i.key.clone(), i.name.clone())).collect();
    let cells: Vec<IconCell> = keys.into_iter().map(|(key, name)| IconCell { image: icons.image(&key), key: key.into(), name: name.into() }).collect();
    let lines: Vec<IconLine> = cells.chunks(PER_LINE).map(|c| IconLine { cells: ModelRc::new(VecModel::from(c.to_vec())) }).collect();
    state.set_lines(ModelRc::new(VecModel::from(lines)));
    state.set_can_remove(icons.list.file_exists(&state.get_selected()));
}

/// `changed` reloads the list and shows the instance again.
pub fn setup(ui: &MainWindow, data: &Path, icons: Shared, current: Current, changed: crate::manage::Select) {
    let state = ui.global::<IconState>();
    state.set_categories(ModelRc::new(VecModel::from(Category::ALL.iter().map(|c| SharedString::from(c.label())).collect::<Vec<_>>())));
    let instance: Rc<RefCell<String>> = Rc::default();

    let (weak, shared, dir, picked_for) = (ui.as_weak(), icons.clone(), data.to_owned(), instance.clone());
    state.on_open(move || {
        let (Some(ui), Some((id, name, key))) = (weak.upgrade(), current()) else { return };
        let mut icons = shared.borrow_mut();
        icons.reload(&dir);
        let state = ui.global::<IconState>();
        state.set_title(format!("Icon of {name}").into());
        state.set_message("".into());
        state.set_query("".into());
        state.set_category(0);
        // `execWithSelection`: `default` is shown as grass
        state.set_selected(icons.list.get(&key).key.as_str().into());
        fill(&ui, &mut icons);
        state.set_show(true);
        *picked_for.borrow_mut() = id;
    });

    let (weak, shared) = (ui.as_weak(), icons.clone());
    state.on_filter(move || {
        if let Some(ui) = weak.upgrade() {
            fill(&ui, &mut shared.borrow_mut());
        }
    });

    let (weak, shared) = (ui.as_weak(), icons.clone());
    state.on_pick(move |key| {
        if let Some(ui) = weak.upgrade() {
            ui.global::<IconState>().set_can_remove(shared.borrow().list.file_exists(&key));
        }
    });

    let (weak, shared, dir) = (ui.as_weak(), icons.clone(), data.to_owned());
    state.on_add(move || {
        let (weak, shared, dir) = (weak.clone(), shared.clone(), dir.clone());
        let _ = slint::spawn_local(async move {
            let picked = rfd::AsyncFileDialog::new().set_title("Select Icons").add_filter("Icons", &SUFFIXES).pick_files().await;
            let (Some(files), Some(ui)) = (picked, weak.upgrade()) else { return };
            let files: Vec<PathBuf> = files.iter().map(|f| f.path().to_owned()).collect();
            let state = ui.global::<IconState>();
            match bora_engine::icons::install(Some(&dir), &files) {
                Ok(first) => {
                    if let Some(key) = first {
                        state.set_selected(key.into());
                    }
                    state.set_message("".into());
                }
                Err(e) => state.set_message(format!("{e:#}").into()),
            }
            let mut icons = shared.borrow_mut();
            icons.reload(&dir);
            fill(&ui, &mut icons);
        });
    });

    let (weak, shared, dir) = (ui.as_weak(), icons.clone(), data.to_owned());
    state.on_remove(move || {
        let Some(ui) = weak.upgrade() else { return };
        let state = ui.global::<IconState>();
        if let Err(e) = bora_engine::icons::remove(Some(&dir), &state.get_selected(), false) {
            state.set_message(format!("{e:#}").into());
        }
        let mut icons = shared.borrow_mut();
        icons.reload(&dir);
        fill(&ui, &mut icons);
    });

    let (weak, shared) = (ui.as_weak(), icons.clone());
    state.on_open_folder(move || {
        let Some(ui) = weak.upgrade() else { return };
        // `IconList::iconDirectory`: a file's folder, else the icons folder
        let icons = shared.borrow();
        let key = ui.global::<IconState>().get_selected();
        let folder = icons.list.find(&key).and_then(|i| i.file.as_deref()).and_then(Path::parent).unwrap_or(&icons.dir).to_owned();
        if let Err(e) = crate::mods::open_folder(&folder) {
            ui.global::<IconState>().set_message(format!("{e:#}").into());
        }
    });

    let (weak, dir) = (ui.as_weak(), data.to_owned());
    state.on_accept(move || {
        let Some(ui) = weak.upgrade() else { return };
        let state = ui.global::<IconState>();
        let (id, key) = (instance.borrow().clone(), state.get_selected());
        if key.is_empty() {
            return;
        }
        match bora_engine::instances::set_icon(Some(&dir), &id, &key) {
            Ok(()) => {
                state.set_show(false);
                changed(Some(&id));
            }
            Err(e) => state.set_message(format!("{e:#}").into()),
        }
    });
}
