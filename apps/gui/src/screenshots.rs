//! The screenshots tab, over `bora_engine::screenshots`.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use bora_engine::screenshots::{self, Screenshot};
use slint::{ComponentHandle, Image, Model, Rgb8Pixel, SharedPixelBuffer, VecModel};

use crate::downloads::Selected;
use crate::worlds::spawn;
use crate::{MainWindow, ManageAction, ScreenshotAction, ScreenshotRow};

#[derive(Default)]
struct State {
    /// The instance whose screenshots are shown.
    instance: String,
    screenshots: Vec<Screenshot>,
    rows: Rc<VecModel<ScreenshotRow>>,
    /// Counts the refreshes, to notice outdated thumbnails.
    refreshes: usize,
    /// What the dialog asks about.
    asked: Option<(ScreenshotAction, Screenshot)>,
    /// There is no trash; the next confirmation deletes for good.
    permanent: bool,
}

type Shared = Rc<RefCell<State>>;

/// Reads an image; at most `size` pixels wide and high, if given.
fn load(path: &Path, size: Option<u32>) -> anyhow::Result<SharedPixelBuffer<Rgb8Pixel>> {
    let mut image = image::open(path)?;
    if let Some(size) = size.filter(|s| image.width() > *s || image.height() > *s) {
        image = image.thumbnail(size, size);
    }
    let image = image.into_rgb8();
    Ok(SharedPixelBuffer::clone_from_slice(image.as_raw(), image.width(), image.height()))
}

fn refresh(ui: &MainWindow, shared: &Shared, dir: &Path, instance: Option<Selected>) {
    // Thumbnails take time, so only for who looks at them.
    let id = instance.filter(|_| ui.get_screenshots_shown()).map(|i| i.id).unwrap_or_default();
    let result = if id.is_empty() { Ok(Vec::new()) } else { screenshots::list(Some(dir), &id) };
    let failed = result.as_ref().err().map(|e| format!("{e:#}"));
    let new = result.unwrap_or_default();

    let mut state = shared.borrow_mut();
    let known = |s: &Screenshot| state.screenshots.iter().position(|old| old == s).and_then(|i| state.rows.row_data(i)).map(|r| r.image);
    let rows: Vec<_> = new.iter().map(|s| ScreenshotRow { name: s.name().into(), image: known(s).unwrap_or_default() }).collect();
    let missing: Vec<_> = new.iter().zip(&rows).enumerate().filter(|(_, (_, r))| r.image.size().width == 0).map(|(i, (s, _))| (i, s.path.clone())).collect();
    if new != state.screenshots {
        ui.set_screenshot_selected(-1);
    }
    let empty = if rows.is_empty() && !id.is_empty() { "No screenshots" } else { "" };
    ui.set_screenshots_message(failed.unwrap_or_else(|| empty.into()).into());
    state.rows.set_vec(rows);
    state.screenshots = new;
    state.instance = id;
    state.refreshes += 1;
    if missing.is_empty() {
        return;
    }

    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    std::thread::spawn(move || {
        for (i, path) in missing {
            // Damaged ones stay without a thumbnail.
            if let Ok(thumbnail) = load(&path, Some(256))
                && tx.blocking_send((i, thumbnail)).is_err()
            {
                break;
            }
        }
    });
    let (shared, current) = (shared.clone(), state.refreshes);
    let _ = slint::spawn_local(async move {
        while let Some((i, thumbnail)) = rx.recv().await {
            let (rows, refreshes) = {
                let state = shared.borrow();
                (state.rows.clone(), state.refreshes)
            };
            if refreshes != current {
                break;
            }
            if let Some(row) = rows.row_data(i) {
                rows.set_row_data(i, ScreenshotRow { image: Image::from_rgb8(thumbnail), ..row });
            }
        }
    });
}

pub fn setup(ui: &MainWindow, data: &Path, selected: impl Fn() -> Option<Selected> + 'static) {
    let state = Shared::default();
    ui.set_screenshots(state.borrow().rows.clone().into());

    let (weak, shared, dir) = (ui.as_weak(), state.clone(), data.to_owned());
    ui.on_screenshot_action(move |action| {
        let Some(ui) = weak.upgrade() else { return };
        if action == ScreenshotAction::Refresh {
            return refresh(&ui, &shared, &dir, selected());
        }
        let mut state = shared.borrow_mut();
        let Some(screenshot) = usize::try_from(ui.get_screenshot_selected()).ok().and_then(|i| state.screenshots.get(i)).cloned() else { return };
        let name = screenshot.name();
        if action == ScreenshotAction::View {
            let path = screenshot.path;
            spawn(&ui, move || load(&path, None), |ui, result| match result {
                Ok(image) => {
                    ui.set_screenshot_view(Image::from_rgb8(image));
                    ui.set_show_screenshot(true);
                }
                Err(e) => ui.set_status_text(format!("The screenshot could not be opened: {e:#}").into()),
            });
            return;
        }
        let rename = action == ScreenshotAction::Rename;
        ui.set_screenshot_dialog_kind(if rename { ManageAction::Rename } else { ManageAction::Delete });
        ui.set_screenshot_dialog_title(format!("{} {name}", if rename { "Rename" } else { "Delete" }).into());
        ui.set_screenshot_dialog_confirm(if rename { "Rename" } else { "Move to trash" }.into());
        ui.set_screenshot_dialog_message(if rename { "" } else { "The screenshot will be moved to the trash." }.into());
        ui.set_screenshot_dialog_name(name.into());
        ui.set_show_screenshot_dialog(true);
        (state.asked, state.permanent) = (Some((action, screenshot)), false);
    });

    let weak = ui.as_weak();
    ui.on_accept_screenshot_dialog(move || {
        let Some(ui) = weak.upgrade() else { return };
        let (asked, permanent) = {
            let state = state.borrow();
            (state.asked.clone(), state.permanent)
        };
        let Some((action, screenshot)) = asked else { return };
        let delete = action == ScreenshotAction::Delete;
        let result = if delete { screenshots::delete(&screenshot, permanent) } else { screenshots::rename(&screenshot, &ui.get_screenshot_dialog_name()) };
        match result {
            Ok(()) => {
                ui.set_show_screenshot_dialog(false);
                ui.invoke_screenshot_action(ScreenshotAction::Refresh);
            }
            Err(e) if delete && !permanent => {
                state.borrow_mut().permanent = true;
                ui.set_screenshot_dialog_confirm("Delete permanently".into());
                ui.set_screenshot_dialog_message(format!("It could not be moved to the trash: {e:#}\nDeleting it permanently cannot be undone.").into());
            }
            Err(e) => ui.set_screenshot_dialog_message(format!("{e:#}").into()),
        }
    });
}
