//! The "Technic…" window (PACK-08, `bora_engine::technic`): Prism's Technic page
//! of the new-instance dialog (`ui/pages/modplatform/technic/TechnicPage.cpp`)
//! as a window of its own: search, the pack's metadata and versions, install.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use bora_engine::technic::{Client, Details, Modpack, Versions};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::accounts::block_on;
use crate::{MainWindow, TechnicRow, TechnicWindow};

#[derive(Default)]
struct State {
    window: Option<TechnicWindow>,
    packs: Vec<Modpack>,
    rows: Rc<VecModel<TechnicRow>>,
    /// The picked pack's metadata and versions, once loaded.
    current: Option<(Modpack, Details, Versions)>,
    /// Increased with every search and pick: late answers are dropped.
    session: Arc<AtomicU64>,
}

thread_local! {
    /// The window's state; only the event loop's thread touches it.
    static STATE: RefCell<State> = RefCell::default();
}

fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

/// `StringUtils::htmlListPatch` + `setHtml`, as plain text.
pub(crate) fn plain(html: &str) -> String {
    let html = html.replace("<br>", "\n").replace("<br/>", "\n").replace("<br />", "\n").replace("</p>", "\n\n").replace("<li>", "\n• ");
    let mut out = String::new();
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    let out = out.replace("&nbsp;", " ").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&");
    out.trim().to_owned()
}

/// `metadataLoaded`: the name, the author, the description.
fn describe(pack: &Modpack, d: &Details) -> String {
    let mut text = pack.name.clone();
    if !d.author.is_empty() {
        text += &format!("\nby {}", d.author);
    }
    if !d.website.is_empty() {
        text += &format!("\n{}", d.website);
    }
    if !d.minecraft.is_empty() {
        text += &format!("\nMinecraft {}", d.minecraft);
    }
    text += &format!("\n\n{}", plain(&d.description));
    text
}

fn report(window: &TechnicWindow, text: String) {
    window.set_busy(false);
    window.set_message(text.into());
}

/// Downloads the logos one after the other; each shows when it is there.
fn load_logos(window: &TechnicWindow, data: &Path, packs: Vec<Modpack>, session: u64, counter: Arc<AtomicU64>) {
    let (weak, data) = (window.as_weak(), data.to_owned());
    std::thread::spawn(move || {
        let Ok(client) = Client::open(Some(&data)) else { return };
        for (i, pack) in packs.iter().enumerate() {
            if counter.load(Ordering::SeqCst) != session {
                return;
            }
            let Some(path) = block_on(async { Ok(client.logo(pack).await) }).ok().flatten() else { continue };
            let counter = counter.clone();
            let _ = weak.upgrade_in_event_loop(move |_| {
                if counter.load(Ordering::SeqCst) != session {
                    return;
                }
                with(|s| {
                    if let (Some(mut row), Ok(image)) = (s.rows.row_data(i), slint::Image::load_from_path(&path)) {
                        row.logo = image;
                        s.rows.set_row_data(i, row);
                    }
                });
            });
        }
    });
}

fn search(window: &TechnicWindow, data: &Path, term: String) {
    let (session, counter) = with(|s| {
        s.packs.clear();
        s.current = None;
        s.rows.set_vec(Vec::new());
        (s.session.fetch_add(1, Ordering::SeqCst) + 1, s.session.clone())
    });
    window.set_selected(-1);
    window.set_versions(ModelRc::default());
    window.set_can_install(false);
    window.set_busy(true);
    window.set_message("Searching…".into());
    let (weak, dir) = (window.as_weak(), data.to_owned());
    std::thread::spawn(move || {
        let found = block_on(async { Client::open(Some(&dir))?.search(&term).await });
        let _ = weak.upgrade_in_event_loop(move |w| {
            if counter.load(Ordering::SeqCst) != session {
                return;
            }
            match found {
                Ok(packs) => {
                    let rows: Vec<TechnicRow> = packs.iter().map(|p| TechnicRow { name: p.name.as_str().into(), logo: slint::Image::default() }).collect();
                    with(|s| {
                        s.rows.set_vec(rows);
                        s.packs = packs.clone();
                    });
                    report(&w, if packs.is_empty() { "Nothing found.".into() } else { String::new() });
                    load_logos(&w, &dir, packs, session, counter);
                }
                Err(e) => report(&w, format!("{e:#}")),
            }
        });
    });
}

fn pick(window: &TechnicWindow, data: &Path, index: i32) {
    let Some(pack) = usize::try_from(index).ok().and_then(|i| with(|s| s.packs.get(i).cloned())) else { return };
    let (session, counter) = with(|s| {
        s.current = None;
        (s.session.fetch_add(1, Ordering::SeqCst) + 1, s.session.clone())
    });
    window.set_selected(index);
    window.set_details(format!("{}\n\nLoading…", pack.name).into());
    window.set_versions(ModelRc::default());
    window.set_can_install(false);
    window.set_name(pack.name.as_str().into());
    window.set_busy(true);
    window.set_message("".into());
    let (weak, dir) = (window.as_weak(), data.to_owned());
    std::thread::spawn(move || {
        let loaded = block_on(async {
            let client = Client::open(Some(&dir))?;
            let details = client.details(&pack.slug).await?;
            let versions = client.versions(&pack.slug, &details).await;
            Ok((details, versions))
        });
        let _ = weak.upgrade_in_event_loop(move |w| {
            if counter.load(Ordering::SeqCst) != session {
                return;
            }
            match loaded {
                Ok((details, versions)) => {
                    w.set_details(describe(&pack, &details).into());
                    let list: Vec<SharedString> = versions.list.iter().map(|v| v.as_str().into()).collect();
                    w.set_versions(ModelRc::new(VecModel::from(list)));
                    w.set_version(versions.list.iter().position(|v| *v == versions.selected).unwrap_or(0) as i32);
                    w.set_can_install(true);
                    with(|s| s.current = Some((pack, details, versions)));
                    report(&w, String::new());
                }
                Err(e) => {
                    w.set_details(pack.name.as_str().into());
                    report(&w, format!("{e:#}"));
                }
            }
        });
    });
}

fn install(window: &TechnicWindow, main: &MainWindow, data: &Path) {
    let Some((pack, details, versions)) = with(|s| s.current.clone()) else { return };
    let Some(version) = usize::try_from(window.get_version()).ok().and_then(|i| versions.list.get(i).cloned()) else { return };
    let (name, group) = (window.get_name().to_string(), window.get_group().to_string());
    window.set_busy(true);
    window.set_message(format!("Installing {} {version}…", pack.name).into());
    let (weak, main_weak, dir) = (window.as_weak(), main.as_weak(), data.to_owned());
    std::thread::spawn(move || {
        let progress = {
            let weak = weak.clone();
            move |done: usize, total: usize| {
                let _ = weak.upgrade_in_event_loop(move |w| w.set_message(format!("Downloading: {done} of {total} files…").into()));
            }
        };
        let result = block_on(async { Client::open(Some(&dir))?.install(&pack, &details, &version, &name, Some(&group), &progress).await });
        let _ = weak.upgrade_in_event_loop(move |w| {
            match result {
                Ok(created) => report(&w, format!("Created the instance {}.", created.name)),
                Err(e) => report(&w, format!("{e:#}")),
            }
        });
        let _ = main_weak.upgrade_in_event_loop(|main| main.invoke_refresh());
    });
}

pub fn setup(ui: &MainWindow, data: &Path) {
    let (main, data) = (ui.as_weak(), data.to_owned());
    ui.on_open_technic(move || {
        let Some(main) = main.upgrade() else { return };
        let existing = with(|s| s.window.as_ref().map(|w| w.as_weak()));
        let window = match existing.and_then(|w| w.upgrade()) {
            Some(window) => window,
            None => match TechnicWindow::new() {
                Ok(window) => {
                    window.set_packs(ModelRc::from(with(|s| s.rows.clone())));
                    wire(&window, &main, &data);
                    crate::appearance::follow(&window);
                    with(|s| s.window = Some(window.clone_strong()));
                    search(&window, &data, String::new());
                    window
                }
                Err(e) => {
                    main.set_status_text(format!("{e}").into());
                    return;
                }
            },
        };
        let _ = window.show();
    });
}

fn wire(window: &TechnicWindow, main: &MainWindow, data: &Path) {
    let (weak, dir) = (window.as_weak(), data.to_owned());
    window.on_search(move |term| {
        if let Some(w) = weak.upgrade() {
            search(&w, &dir, term.to_string());
        }
    });
    let (weak, dir) = (window.as_weak(), data.to_owned());
    window.on_pick(move |i| {
        if let Some(w) = weak.upgrade() {
            pick(&w, &dir, i);
        }
    });
    let (weak, main_weak, dir) = (window.as_weak(), main.as_weak(), data.to_owned());
    window.on_install(move || {
        if let (Some(w), Some(main)) = (weak.upgrade(), main_weak.upgrade()) {
            install(&w, &main, &dir);
        }
    });
    let weak = window.as_weak();
    window.on_close(move || {
        if let Some(w) = weak.upgrade() {
            let _ = w.hide();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptions_as_text() {
        assert_eq!(plain("<p>A <b>big</b> pack</p><ul><li>one</li></ul>&amp; more"), "A big pack\n\n\n• one& more");
        assert_eq!(plain("line<br>next"), "line\nnext");
    }
}
