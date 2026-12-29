//! The packs tab, over `bora_engine::packs`.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use bora_engine::packs::{self, Pack, Place};
use bora_engine::resources::Kind;
use slint::{ComponentHandle, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel};

use crate::downloads::Selected;
use crate::{MainWindow, PackAction, PackRow};

#[derive(Default)]
pub struct State {
    /// The instance whose packs are shown.
    instance: String,
    places: Vec<Place>,
    place: Option<Place>,
    packs: Vec<Pack>,
    /// The file the dialog asks about.
    asked: String,
    /// There is no trash; the next confirmation deletes for good.
    permanent: bool,
}

pub type Shared = Rc<RefCell<State>>;

/// The place that is shown.
pub fn place(state: &Shared) -> Place {
    state.borrow().place.clone().unwrap_or(Kind::ResourcePack.into())
}

/// `pack.png`, as Prism shows it: 32×32, keeping the aspect ratio. None when
/// it is not a valid image.
fn icon(png: &[u8]) -> Image {
    let Ok(image) = image::load_from_memory(png) else { return Image::default() };
    let image = image.thumbnail(32, 32).into_rgba8();
    Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(image.as_raw(), image.width(), image.height()))
}

fn refresh(ui: &MainWindow, state: &mut State, dir: &Path, instance: Option<Selected>) {
    let id = instance.map(|i| i.id).unwrap_or_default();
    let chosen = usize::try_from(ui.get_pack_place()).ok().and_then(|i| state.places.get(i)).cloned().or(state.place.take());
    let mut error = None;
    let places = if id.is_empty() { Ok(Vec::new()) } else { packs::places(Some(dir), &id) };
    let places = places.unwrap_or_else(|e| {
        error = Some(e);
        Vec::new()
    });
    let index = places.iter().position(|p| Some(p) == chosen.as_ref()).unwrap_or(0);
    if places != state.places {
        let labels: Vec<SharedString> = places.iter().map(|p| p.label().into()).collect();
        ui.set_pack_places(ModelRc::new(VecModel::from(labels)));
    }
    ui.set_pack_place(index as i32);
    let place = places.get(index).cloned();
    ui.set_packs_with_icons(place.as_ref().is_some_and(|p| p.kind != Kind::ShaderPack));
    let found = place.as_ref().map_or(Ok(Vec::new()), |p| packs::list(Some(dir), &id, p));
    let found = found.unwrap_or_else(|e| {
        error = Some(e);
        Vec::new()
    });
    if (&id, &place, &found) != (&state.instance, &state.place, &state.packs) {
        ui.set_pack_selected(-1);
    }
    let row = |p: &Pack| PackRow { name: p.name.as_str().into(), description: p.description.as_str().into(), enabled: p.enabled, is_folder: p.is_folder, icon: icon(&p.icon) };
    ui.set_packs(ModelRc::new(VecModel::from(found.iter().map(row).collect::<Vec<_>>())));
    let empty = if found.is_empty() && place.is_some() { "No packs" } else { "" };
    ui.set_packs_message(error.map_or_else(|| empty.into(), |e| format!("{e:#}").into()));
    (state.instance, state.places, state.place, state.packs) = (id, places, place, found);
}

pub fn setup(ui: &MainWindow, data: &Path, selected: impl Fn() -> Option<Selected> + Clone + 'static) -> Shared {
    let state = Shared::default();

    // The game reads the data packs of its worlds at any time.
    let locked = {
        let (state, selected) = (state.clone(), selected.clone());
        move |ui: &MainWindow| {
            let locked = place(&state).kind == Kind::DataPack && selected().is_none_or(|i| i.running);
            if locked {
                ui.set_status_text("Close the game before changing its data packs".into());
            }
            locked
        }
    };

    let (weak, shared, dir, current, is_locked) = (ui.as_weak(), state.clone(), data.to_owned(), selected.clone(), locked.clone());
    ui.on_pack_action(move |action| {
        let Some(ui) = weak.upgrade() else { return };
        if action == PackAction::Refresh {
            return refresh(&ui, &mut shared.borrow_mut(), &dir, current());
        }
        if is_locked(&ui) {
            return;
        }
        match action {
            PackAction::Download => ui.invoke_open_download(false),
            PackAction::Update => ui.invoke_open_updates(false),
            _ => {
                let mut state = shared.borrow_mut();
                let Some(pack) = usize::try_from(ui.get_pack_selected()).ok().and_then(|i| state.packs.get(i)).cloned() else { return };
                ui.set_pack_dialog_title(format!("Delete {}", pack.name).into());
                ui.set_pack_dialog_confirm("Move to trash".into());
                ui.set_pack_dialog_message("The pack will be moved to the trash.".into());
                ui.set_show_pack_dialog(true);
                (state.asked, state.permanent) = (pack.file_name, false);
            }
        }
    });

    let (weak, shared, dir, current) = (ui.as_weak(), state.clone(), data.to_owned(), selected);
    ui.on_toggle_pack(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        if !locked(&ui) {
            let state = shared.borrow();
            if let (Some(place), Some(pack)) = (&state.place, state.packs.get(i as usize))
                && let Err(e) = packs::toggle(Some(&dir), &state.instance, place, &pack.file_name)
            {
                ui.set_status_text(format!("{e:#}").into());
            }
        }
        // Also resets the check box after a failure.
        refresh(&ui, &mut shared.borrow_mut(), &dir, current());
    });

    let (weak, shared, dir) = (ui.as_weak(), state.clone(), data.to_owned());
    ui.on_accept_pack_dialog(move || {
        let Some(ui) = weak.upgrade() else { return };
        let mut state = shared.borrow_mut();
        let Some(place) = &state.place else { return };
        match packs::delete(Some(&dir), &state.instance, place, &state.asked, state.permanent) {
            Ok(()) => {
                drop(state);
                ui.set_show_pack_dialog(false);
                ui.invoke_pack_action(PackAction::Refresh);
            }
            Err(e) if !state.permanent => {
                state.permanent = true;
                ui.set_pack_dialog_confirm("Delete permanently".into());
                ui.set_pack_dialog_message(format!("It could not be moved to the trash: {e:#}\nDeleting it permanently cannot be undone.").into());
            }
            Err(e) => ui.set_pack_dialog_message(format!("{e:#}").into()),
        }
    });
    state
}
