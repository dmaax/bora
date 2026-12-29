//! The "ATLauncher…" window (PACK-09, `bora_engine::atlauncher`): Prism's
//! ATLauncher page of the new-instance dialog (`AtlPage.cpp`) as a window of
//! its own — the pack list, search and sorting, versions, install — and the
//! questions the install asks (`AtlUserInteractionSupportImpl.cpp`): the
//! install message, the optional mods (`AtlOptionalModDialog.cpp`) and the
//! loader version when the pack lets the user choose it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use bora_engine::atlauncher::{
    Choices, Client, IndexedPack, InstallMode, OptionalMods, PackVersion, Sorting, blocked_answer, blocked_list, choosable, filter, loader_choice, message, suggested, tooltip,
};
use bora_engine::blocked::HashType;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::accounts::block_on;
use crate::technic::plain;
use crate::{AtlModRow, AtlRow, AtlWindow, MainWindow};

/// An install waiting for its answers.
struct Pending {
    pack: IndexedPack,
    version: String,
    manifest: PackVersion,
    optional: OptionalMods,
    choices: Choices,
    loader_versions: Vec<String>,
    /// The mod whose warning is shown.
    warned: Option<usize>,
    name: String,
    group: String,
}

#[derive(Default)]
struct State {
    window: Option<AtlWindow>,
    packs: Vec<IndexedPack>,
    /// Indexes into `packs`, in the shown order.
    shown: Vec<usize>,
    rows: Rc<VecModel<AtlRow>>,
    mod_rows: Rc<VecModel<AtlModRow>>,
    logos: HashMap<String, slint::Image>,
    current: Option<IndexedPack>,
    pending: Option<Pending>,
    /// Increased with every load: late answers are dropped.
    session: Arc<AtomicU64>,
}

thread_local! {
    /// The window's state; only the event loop's thread touches it.
    static STATE: RefCell<State> = RefCell::default();
}

fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

fn report(window: &AtlWindow, text: String) {
    window.set_busy(false);
    window.set_message(text.into());
}

fn sorting(window: &AtlWindow) -> Sorting {
    usize::try_from(window.get_sorting()).ok().and_then(|i| Sorting::ALL.get(i)).map_or(Sorting::default(), |(_, s)| *s)
}

/// `FilterModel::setSearchTerm` / `setSorting`: the rows again.
fn refilter(window: &AtlWindow, term: &str) {
    let sort = sorting(window);
    let current = with(|s| {
        let shown: Vec<usize> = filter(&s.packs, term, sort).into_iter().map(|p| s.packs.iter().position(|q| std::ptr::eq(p, q)).unwrap_or(0)).collect();
        let rows: Vec<AtlRow> = shown
            .iter()
            .map(|&i| {
                let p = &s.packs[i];
                AtlRow { name: p.name.as_str().into(), tooltip: plain(&tooltip(&p.description)).replace('\n', " ").into(), logo: s.logos.get(&p.safe_name).cloned().unwrap_or_default() }
            })
            .collect();
        s.rows.set_vec(rows);
        s.shown = shown;
        let current = s.current.as_ref().and_then(|c| s.shown.iter().position(|&i| s.packs[i].id == c.id));
        if current.is_none() {
            s.current = None;
        }
        current
    });
    window.set_selected(current.map_or(-1, |i| i as i32));
    if current.is_none() {
        window.set_versions(ModelRc::default());
    }
}

/// Downloads the logos one after the other; each shows when it is there.
fn load_logos(window: &AtlWindow, data: &Path, packs: Vec<IndexedPack>) {
    let (weak, data) = (window.as_weak(), data.to_owned());
    std::thread::spawn(move || {
        let Ok(client) = block_on(Client::open(Some(&data))) else { return };
        for pack in packs {
            let Some(path) = block_on(async { Ok(client.logo(&pack).await) }).ok().flatten() else { continue };
            let alive = weak.upgrade_in_event_loop(move |_| {
                let Ok(image) = slint::Image::load_from_path(&path) else { return };
                with(|s| {
                    s.logos.insert(pack.safe_name.clone(), image.clone());
                    for (row, &i) in s.shown.iter().enumerate() {
                        if s.packs[i].safe_name == pack.safe_name
                            && let Some(mut r) = s.rows.row_data(row)
                        {
                            r.logo = image.clone();
                            s.rows.set_row_data(row, r);
                        }
                    }
                });
            });
            if alive.is_err() {
                return;
            }
        }
    });
}

/// `ListModel::request`
fn load(window: &AtlWindow, data: &Path) {
    window.set_busy(true);
    window.set_message("Loading the pack list…".into());
    let (weak, dir) = (window.as_weak(), data.to_owned());
    std::thread::spawn(move || {
        let found = block_on(async { Client::open(Some(&dir)).await?.packs().await });
        let _ = weak.upgrade_in_event_loop(move |w| match found {
            Ok(packs) => {
                with(|s| s.packs = packs.clone());
                refilter(&w, "");
                report(&w, String::new());
                load_logos(&w, &dir, packs);
            }
            Err(e) => report(&w, format!("{e:#}")),
        });
    });
}

/// `onSelectionChanged`: the description and the versions, newest first as listed.
fn pick(window: &AtlWindow, index: i32) {
    let Some(pack) = usize::try_from(index).ok().and_then(|i| with(|s| s.shown.get(i).map(|&p| s.packs[p].clone()))) else { return };
    window.set_selected(index);
    window.set_details(format!("{}\n\n{}", pack.name, plain(&pack.description.replace('\n', "<br>"))).into());
    let versions: Vec<SharedString> = pack.versions.iter().map(|v| format!("{} (Minecraft {})", v.version, v.minecraft).into()).collect();
    window.set_versions(ModelRc::new(VecModel::from(versions)));
    window.set_version(0);
    window.set_name(pack.name.as_str().into());
    window.set_message("".into());
    with(|s| s.current = Some(pack));
}

fn mod_rows(optional: &OptionalMods) -> Vec<AtlModRow> {
    optional
        .mods()
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let colour = optional.colour(i).and_then(|c| u32::from_str_radix(c.trim_start_matches('#'), 16).ok());
            AtlModRow {
                name: m.name.as_str().into(),
                description: m.description.as_str().into(),
                selected: optional.is_selected(i),
                has_colour: colour.is_some(),
                colour: slint::Color::from_argb_encoded(0xff00_0000 | colour.unwrap_or(0)),
            }
        })
        .collect()
}

fn refresh_mods() {
    with(|s| {
        if let Some(p) = &s.pending {
            s.mod_rows.set_vec(mod_rows(&p.optional));
        }
    });
}

#[derive(Clone, Copy)]
enum Step {
    Message,
    Optional,
    Blocked,
    Loader,
    Run,
}

fn stop(window: &AtlWindow, text: &str) {
    with(|s| s.pending = None);
    window.set_stage(0);
    report(window, text.to_owned());
}

/// The next question, or the install.
fn go(window: &AtlWindow, main: &MainWindow, data: &Path, step: Step) {
    window.set_stage_text("".into());
    match step {
        Step::Message => {
            let text = with(|s| s.pending.as_ref().map(|p| message(&p.manifest, InstallMode::Install).to_owned())).unwrap_or_default();
            if text.is_empty() {
                return go(window, main, data, Step::Optional);
            }
            window.set_busy(false);
            window.set_stage_text(plain(&text).into());
            window.set_stage(1);
        }
        Step::Optional => {
            if with(|s| s.pending.as_ref().is_none_or(|p| p.optional.is_empty())) {
                return go(window, main, data, Step::Blocked);
            }
            refresh_mods();
            window.set_busy(false);
            window.set_stage(2);
        }
        Step::Blocked => {
            // `downloadMods`: browser downloads go through BlockedModsDialog (md5).
            let mods = with(|s| s.pending.as_ref().map(|p| blocked_list(&p.manifest, p.choices.optional.as_deref().unwrap_or_default()))).unwrap_or_default();
            if mods.is_empty() {
                return go(window, main, data, Step::Loader);
            }
            window.set_stage(0);
            window.set_busy(true);
            window.set_message("Waiting for the blocked mods…".into());
            let (weak, main_weak, dir) = (window.as_weak(), main.as_weak(), data.to_owned());
            let text = "The following files are not available for download in third party launchers.\nYou will need to manually download them and add them to the instance.";
            crate::blocked::open(data, "Blocked mods found", text, mods, HashType::Md5, move |answer| {
                let (Some(w), Some(main)) = (weak.upgrade(), main_weak.upgrade()) else { return };
                match answer {
                    Some(mods) => {
                        with(|s| s.pending.as_mut().map(|p| p.choices.blocked = Some(blocked_answer(&mods))));
                        report(&w, String::new());
                        go(&w, &main, &dir, Step::Loader);
                    }
                    // `emitFailed(tr("Unknown download type: %1").arg("browser"))`
                    None => stop(&w, "Unknown download type: browser"),
                }
            });
        }
        Step::Loader => {
            let Some((uid, minecraft)) = with(|s| s.pending.as_ref().and_then(|p| loader_choice(&p.manifest).map(|(u, m)| (u.to_owned(), m.map(str::to_owned))))) else {
                return go(window, main, data, Step::Run);
            };
            window.set_stage(0);
            window.set_busy(true);
            window.set_message("Loading the loader versions…".into());
            let (weak, dir) = (window.as_weak(), data.to_owned());
            std::thread::spawn(move || {
                let list = block_on(async { Client::open(Some(&dir)).await?.loader_versions(&uid).await });
                let _ = weak.upgrade_in_event_loop(move |w| {
                    let (versions, preselect, text) = match &list {
                        Ok(list) => {
                            let versions: Vec<String> = choosable(list, minecraft.as_deref()).into_iter().map(str::to_owned).collect();
                            let preselect = suggested(list, minecraft.as_deref()).and_then(|v| versions.iter().position(|x| *x == v)).unwrap_or(0);
                            let text = match (&minecraft, versions.is_empty()) {
                                (Some(m), true) => format!("No versions are currently available for Minecraft {m}"),
                                (None, true) => "No versions are currently available".to_owned(),
                                _ => String::new(),
                            };
                            (versions, preselect, text)
                        }
                        Err(_) => (Vec::new(), 0, "Couldn't load or download the version lists!".to_owned()),
                    };
                    with(|s| {
                        if let Some(p) = s.pending.as_mut() {
                            p.loader_versions = versions.clone();
                        }
                    });
                    let model: Vec<SharedString> = versions.iter().map(|v| v.as_str().into()).collect();
                    w.set_loader_versions(ModelRc::new(VecModel::from(model)));
                    w.set_loader_version(preselect as i32);
                    w.set_stage_text(text.into());
                    report(&w, String::new());
                    w.set_stage(4);
                });
            });
        }
        Step::Run => {
            window.set_stage(0);
            let Some(p) = with(|s| s.pending.take()) else { return };
            window.set_busy(true);
            window.set_message(format!("Installing {} {}…", p.pack.name, p.version).into());
            let (weak, main_weak, dir) = (window.as_weak(), main.as_weak(), data.to_owned());
            std::thread::spawn(move || {
                let progress = {
                    let weak = weak.clone();
                    move |done: usize, total: usize| {
                        let _ = weak.upgrade_in_event_loop(move |w| w.set_message(format!("Downloading: {done} of {total} files…").into()));
                    }
                };
                let result = block_on(async {
                    let client = Client::open(Some(&dir)).await?;
                    client.install(&p.pack, &p.version, &p.manifest, &p.choices, &p.name, Some(&p.group), &progress).await
                });
                let _ = weak.upgrade_in_event_loop(move |w| match result {
                    Ok(created) => report(&w, format!("Created the instance {}.", created.name)),
                    Err(e) => report(&w, format!("{e:#}")),
                });
                let _ = main_weak.upgrade_in_event_loop(|main| main.invoke_refresh());
            });
        }
    }
}

/// `AtlPage::suggestCurrent` + the task's `executeTask`: the manifest, then the questions.
fn install(window: &AtlWindow, main: &MainWindow, data: &Path) {
    let Some(pack) = with(|s| s.current.clone()) else { return };
    let Some(version) = usize::try_from(window.get_version()).ok().and_then(|i| pack.versions.get(i)).map(|v| v.version.clone()) else { return };
    let (name, group) = (window.get_name().to_string(), window.get_group().to_string());
    window.set_busy(true);
    window.set_message(format!("Loading {} {version}…", pack.name).into());
    let session = with(|s| s.session.fetch_add(1, Ordering::SeqCst) + 1);
    let (weak, main_weak, dir) = (window.as_weak(), main.as_weak(), data.to_owned());
    std::thread::spawn(move || {
        let manifest = block_on(async { Client::open(Some(&dir)).await?.manifest(&pack, &version).await });
        let _ = weak.upgrade_in_event_loop(move |w| {
            let Some(main) = main_weak.upgrade() else { return };
            if with(|s| s.session.load(Ordering::SeqCst)) != session {
                return;
            }
            match manifest {
                Ok(manifest) => {
                    let optional = OptionalMods::new(&manifest);
                    with(|s| s.pending = Some(Pending { pack, version, manifest, optional, choices: Choices::default(), loader_versions: Vec::new(), warned: None, name, group }));
                    w.set_share_code("".into());
                    go(&w, &main, &dir, Step::Message);
                }
                Err(e) => report(&w, format!("{e:#}")),
            }
        });
    });
}

fn stage_ok(window: &AtlWindow, main: &MainWindow, data: &Path) {
    match window.get_stage() {
        1 => go(window, main, data, Step::Optional),
        2 => {
            with(|s| {
                if let Some(p) = s.pending.as_mut() {
                    p.choices.optional = Some(p.optional.result());
                }
            });
            go(window, main, data, Step::Blocked);
        }
        3 => {
            with(|s| {
                if let Some(p) = s.pending.as_mut()
                    && let Some(i) = p.warned.take()
                {
                    p.optional.toggle(i);
                }
            });
            refresh_mods();
            window.set_stage_text("".into());
            window.set_stage(2);
        }
        4 => {
            let index = window.get_loader_version();
            with(|s| {
                if let Some(p) = s.pending.as_mut() {
                    p.choices.loader_version = usize::try_from(index).ok().and_then(|i| p.loader_versions.get(i)).cloned();
                }
            });
            go(window, main, data, Step::Run);
        }
        _ => {}
    }
}

fn stage_cancel(window: &AtlWindow) {
    if window.get_stage() == 3 {
        with(|s| s.pending.as_mut().map(|p| p.warned = None));
        window.set_stage_text("".into());
        window.set_stage(2);
        return;
    }
    // `emitAborted`
    stop(window, "Installation cancelled.");
}

fn toggle_mod(window: &AtlWindow, index: i32) {
    let Ok(i) = usize::try_from(index) else { return };
    let warning = with(|s| s.pending.as_ref().and_then(|p| p.optional.warning(i)));
    match warning {
        Some(text) => {
            with(|s| s.pending.as_mut().map(|p| p.warned = Some(i)));
            window.set_stage_text(plain(&text).into());
            window.set_stage(3);
        }
        None => {
            with(|s| s.pending.as_mut().map(|p| p.optional.toggle(i)));
            refresh_mods();
        }
    }
}

/// `AtlOptionalModDialog::useShareCode`
fn use_share_code(window: &AtlWindow, data: &Path) {
    let code = window.get_share_code().to_string();
    window.set_busy(true);
    window.set_stage_text("Loading the share code…".into());
    let (weak, dir) = (window.as_weak(), data.to_owned());
    std::thread::spawn(move || {
        let code = block_on(async { Client::open(Some(&dir)).await?.share_code(&code).await });
        let _ = weak.upgrade_in_event_loop(move |w| {
            w.set_busy(false);
            match code {
                Ok(code) => {
                    with(|s| s.pending.as_mut().map(|p| p.optional.use_share_code(&code)));
                    refresh_mods();
                    w.set_stage_text("".into());
                }
                Err(e) => w.set_stage_text(format!("{e:#}").into()),
            }
        });
    });
}

pub fn setup(ui: &MainWindow, data: &Path) {
    let (main, data) = (ui.as_weak(), data.to_owned());
    ui.on_open_atlauncher(move || {
        let Some(main) = main.upgrade() else { return };
        let existing = with(|s| s.window.as_ref().map(|w| w.as_weak()));
        let window = match existing.and_then(|w| w.upgrade()) {
            Some(window) => window,
            None => match AtlWindow::new() {
                Ok(window) => {
                    crate::appearance::follow(&window);
                    window.set_packs(ModelRc::from(with(|s| s.rows.clone())));
                    window.set_mods(ModelRc::from(with(|s| s.mod_rows.clone())));
                    let labels: Vec<SharedString> = Sorting::ALL.iter().map(|(l, _)| (*l).into()).collect();
                    window.set_sortings(ModelRc::new(VecModel::from(labels)));
                    window.set_sorting(Sorting::ALL.iter().position(|(_, s)| *s == Sorting::default()).unwrap_or(0) as i32);
                    wire(&window, &main, &data);
                    with(|s| s.window = Some(window.clone_strong()));
                    load(&window, &data);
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

fn wire(window: &AtlWindow, main: &MainWindow, data: &Path) {
    let term = Rc::new(RefCell::new(String::new()));
    let (weak, t) = (window.as_weak(), term.clone());
    window.on_search(move |text| {
        *t.borrow_mut() = text.to_string();
        if let Some(w) = weak.upgrade() {
            refilter(&w, &text);
        }
    });
    let weak = window.as_weak();
    window.on_sort(move || {
        if let Some(w) = weak.upgrade() {
            refilter(&w, &term.borrow());
        }
    });
    let weak = window.as_weak();
    window.on_pick(move |i| {
        if let Some(w) = weak.upgrade() {
            pick(&w, i);
        }
    });
    let (weak, main_weak, dir) = (window.as_weak(), main.as_weak(), data.to_owned());
    window.on_install(move || {
        if let (Some(w), Some(main)) = (weak.upgrade(), main_weak.upgrade()) {
            install(&w, &main, &dir);
        }
    });
    let (weak, main_weak, dir) = (window.as_weak(), main.as_weak(), data.to_owned());
    window.on_stage_ok(move || {
        if let (Some(w), Some(main)) = (weak.upgrade(), main_weak.upgrade()) {
            stage_ok(&w, &main, &dir);
        }
    });
    let weak = window.as_weak();
    window.on_stage_cancel(move || {
        if let Some(w) = weak.upgrade() {
            stage_cancel(&w);
        }
    });
    let weak = window.as_weak();
    window.on_toggle_mod(move |i| {
        if let Some(w) = weak.upgrade() {
            toggle_mod(&w, i);
        }
    });
    let (weak, dir) = (window.as_weak(), data.to_owned());
    window.on_use_share_code(move || {
        if let Some(w) = weak.upgrade() {
            use_share_code(&w, &dir);
        }
    });
    window.on_select_recommended(|| {
        with(|s| s.pending.as_mut().map(|p| p.optional.select_recommended()));
        refresh_mods();
    });
    window.on_clear_all(|| {
        with(|s| s.pending.as_mut().map(|p| p.optional.clear_all()));
        refresh_mods();
    });
    let weak = window.as_weak();
    window.on_close(move || {
        if let Some(w) = weak.upgrade() {
            if w.get_stage() != 0 {
                stop(&w, "");
            }
            let _ = w.hide();
        }
    });
}
