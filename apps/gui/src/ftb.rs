//! The "FTB…" window (PACK-10, PACK-12, `rl_engine::ftb`): Prism's FTB page
//! (`ui/pages/modplatform/ftb/FtbPage.cpp`, its list and filter models),
//! `BlockedModsDialog` for files only CurseForge has, and the FTB App import
//! page (`ui/pages/modplatform/import_ftb/ImportFTBPage.cpp`) and the legacy
//! FTB page (PACK-11, `ui/pages/modplatform/legacy_ftb/Page.cpp`) as tabs of a
//! window of their own.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use rl_engine::ftb::{AppInstance, AppSorting, Client, LegacyPack, Modpack, PackType, Plan, Sorting};
use slint::{ComponentHandle, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel};

use crate::accounts::block_on;
use crate::{FtbBlockedRow, FtbRow, FtbWindow, MainWindow};

#[derive(Default)]
struct State {
    window: Option<FtbWindow>,
    /// Every pack loaded so far, in the order the API listed them.
    all: Vec<Modpack>,
    /// Indices into `all` as shown: filtered and sorted.
    shown: Vec<usize>,
    logos: HashMap<String, Image>,
    rows: Rc<VecModel<FtbRow>>,
    filter: String,
    sorting: Sorting,
    /// The picked pack (its id).
    current: Option<i64>,
    /// A version waiting for the user to bring its blocked files.
    plan: Option<(Plan, String, String)>,
    /// Increased when the window's list is reloaded: late answers are dropped.
    session: Arc<AtomicU64>,

    apps: Vec<(AppInstance, Image)>,
    app_shown: Vec<usize>,
    app_rows: Rc<VecModel<FtbRow>>,
    app_filter: String,
    app_sorting: AppSorting,
    app_current: Option<PathBuf>,

    /// Public, third-party and private packs; loaded when the tab is first opened.
    legacy: [Vec<LegacyPack>; 3],
    legacy_loaded: bool,
    legacy_logos: HashMap<String, Image>,
    legacy_shown: Vec<usize>,
    legacy_rows: Rc<VecModel<FtbRow>>,
    legacy_filter: String,
    legacy_current: Option<LegacyPack>,
}

thread_local! {
    /// The window's state; only the event loop's thread touches it.
    static STATE: RefCell<State> = RefCell::default();
}

fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

fn report(window: &FtbWindow, text: String) {
    window.set_busy(false);
    window.set_message(text.into());
}

fn image(png: &[u8]) -> Image {
    let Ok(image) = image::load_from_memory(png) else { return Image::default() };
    let image = image.thumbnail(96, 96).into_rgba8();
    Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(image.as_raw(), image.width(), image.height()))
}

/// The name, who made it, its tags and its description.
fn describe(pack: &Modpack) -> String {
    let mut text = pack.name.clone();
    let authors: Vec<&str> = pack.authors.iter().map(|a| a.name.as_str()).collect();
    if !authors.is_empty() {
        text += &format!("\nby {}", authors.join(", "));
    }
    let tags: Vec<&str> = pack.tags.iter().map(|t| t.name.as_str()).collect();
    if !tags.is_empty() {
        text += &format!("\n{}", tags.join(", "));
    }
    text += &format!("\n{} plays, {} installs\n\n{}", pack.plays, pack.installs, pack.description);
    text
}

/// `FilterModel`: the rows for the filter and the sorting; the pick follows.
fn show(window: &FtbWindow) {
    let selected = with(|s| {
        let mut order: Vec<Modpack> = s.all.iter().filter(|p| rl_engine::ftb::matches(&p.name, &s.filter)).cloned().collect();
        rl_engine::ftb::sort(&mut order, s.sorting);
        s.shown = order.iter().filter_map(|p| s.all.iter().position(|a| a.id == p.id)).collect();
        let rows: Vec<FtbRow> = order
            .iter()
            .map(|p| FtbRow { name: p.name.as_str().into(), note: p.synopsis.as_str().into(), logo: s.logos.get(&p.safe_name).cloned().unwrap_or_default() })
            .collect();
        s.rows.set_vec(rows);
        s.current.and_then(|id| order.iter().position(|p| p.id == id)).map_or(-1, |i| i as i32)
    });
    window.set_selected(selected);
}

/// `ListModel::request`: the ids, then each pack one after the other, then
/// its logo.
fn load(window: &FtbWindow, data: &Path) {
    let (session, counter) = with(|s| {
        s.all.clear();
        s.current = None;
        (s.session.fetch_add(1, Ordering::SeqCst) + 1, s.session.clone())
    });
    show(window);
    window.set_busy(true);
    window.set_message("Loading the FTB modpacks…".into());
    let (weak, dir) = (window.as_weak(), data.to_owned());
    std::thread::spawn(move || {
        let live = |counter: &AtomicU64| counter.load(Ordering::SeqCst) == session;
        let post = |f: Box<dyn FnOnce(FtbWindow) + Send>| {
            let counter = counter.clone();
            let _ = weak.upgrade_in_event_loop(move |w| {
                if counter.load(Ordering::SeqCst) == session {
                    f(w);
                }
            });
        };
        let client = match Client::open(Some(&dir)) {
            Ok(c) => c,
            Err(e) => return post(Box::new(move |w| report(&w, format!("{e:#}")))),
        };
        let ids = match block_on(client.list()) {
            Ok(ids) => ids,
            Err(e) => return post(Box::new(move |w| report(&w, format!("{e:#}")))),
        };
        post(Box::new(|w| report(&w, String::new())));
        let mut failed = 0;
        for id in ids {
            if !live(&counter) {
                return;
            }
            // Prism leaves out packs that fail to load or have no versions.
            let pack = match block_on(client.pack(id)) {
                Ok(Some(pack)) => pack,
                Ok(None) => continue,
                Err(_) => {
                    failed += 1;
                    continue;
                }
            };
            let logo = block_on(async { Ok(client.logo(&pack).await) }).ok().flatten().and_then(|p| std::fs::read(p).ok());
            post(Box::new(move |w| {
                with(|s| {
                    if let Some(png) = logo {
                        s.logos.insert(pack.safe_name.clone(), image(&png));
                    }
                    s.all.push(pack);
                });
                show(&w);
            }));
        }
        if failed > 0 {
            post(Box::new(move |w| w.set_message(format!("{failed} packs could not be loaded.").into())));
        }
    });
}

fn pick(window: &FtbWindow, index: i32) {
    let Some(pack) = usize::try_from(index).ok().and_then(|i| with(|s| s.shown.get(i).and_then(|&a| s.all.get(a)).cloned())) else { return };
    with(|s| s.current = Some(pack.id));
    window.set_selected(index);
    window.set_details(describe(&pack).into());
    // Newest first.
    let versions: Vec<SharedString> = pack.versions.iter().rev().map(|v| v.name.as_str().into()).collect();
    window.set_versions(ModelRc::new(VecModel::from(versions)));
    window.set_version(0);
    window.set_name(pack.name.as_str().into());
    window.set_can_install(true);
    window.set_message("".into());
}

fn current(window: &FtbWindow) -> Option<(Modpack, String)> {
    let pack = with(|s| s.current.and_then(|id| s.all.iter().find(|p| p.id == id).cloned()))?;
    let version = usize::try_from(window.get_version()).ok().and_then(|i| pack.versions.iter().rev().nth(i)).map(|v| v.name.clone())?;
    Some((pack, version))
}

fn show_blocked(window: &FtbWindow, plan: &Plan) {
    let rows: Vec<FtbBlockedRow> = plan.blocked.iter().map(|b| FtbBlockedRow { name: b.name.as_str().into(), url: b.url.as_str().into(), found: b.local.is_some() }).collect();
    window.set_all_found(plan.blocked.iter().all(|b| b.local.is_some()));
    window.set_blocked(ModelRc::new(VecModel::from(rows)));
    window.set_show_blocked(true);
}

/// `PackInstallTask::executeTask`: the manifest first; blocked files ask the user.
fn install(window: &FtbWindow, main: &MainWindow, data: &Path) {
    let Some((pack, version)) = current(window) else { return };
    let (name, group) = (window.get_name().to_string(), window.get_group().to_string());
    window.set_busy(true);
    window.set_message(format!("Getting the manifest of {} {version}…", pack.name).into());
    let (weak, main_weak, dir) = (window.as_weak(), main.as_weak(), data.to_owned());
    std::thread::spawn(move || {
        let plan = block_on(async { Client::open(Some(&dir))?.prepare(&pack, &version).await });
        let _ = weak.upgrade_in_event_loop(move |w| match plan {
            Ok(plan) if plan.blocked.is_empty() => {
                if let Some(main) = main_weak.upgrade() {
                    run(&w, &main, &dir, plan, name, group);
                }
            }
            Ok(plan) => {
                show_blocked(&w, &plan);
                with(|s| s.plan = Some((plan, name, group)));
                report(&w, String::new());
            }
            Err(e) => report(&w, format!("{e:#}")),
        });
    });
}

/// `createInstance` + `downloadPack`.
fn run(window: &FtbWindow, main: &MainWindow, data: &Path, plan: Plan, name: String, group: String) {
    window.set_busy(true);
    window.set_message(format!("Installing {} {}…", plan.pack.name, plan.version.name).into());
    let (weak, main_weak, dir) = (window.as_weak(), main.as_weak(), data.to_owned());
    std::thread::spawn(move || {
        let progress = {
            let weak = weak.clone();
            move |done: usize, total: usize| {
                let _ = weak.upgrade_in_event_loop(move |w| w.set_message(format!("Downloading: {done} of {total} files…").into()));
            }
        };
        let result = block_on(async { Client::open(Some(&dir))?.install(&plan, &name, Some(&group), &progress).await });
        let _ = weak.upgrade_in_event_loop(move |w| match result {
            Ok(created) => report(&w, format!("Created the instance {}.", created.name)),
            Err(e) => report(&w, format!("{e:#}")),
        });
        let _ = main_weak.upgrade_in_event_loop(|main| main.invoke_refresh());
    });
}

/// "Add folder" / rescan of the blocked files dialog; hashing runs off the UI thread.
fn rescan(window: &FtbWindow, data: &Path, folder: Option<PathBuf>) {
    let Some((mut plan, name, group)) = with(|s| s.plan.take()) else { return };
    window.set_busy(true);
    window.set_message("Looking for the files…".into());
    let (weak, dir) = (window.as_weak(), data.to_owned());
    std::thread::spawn(move || {
        if let Ok(client) = Client::open(Some(&dir)) {
            client.rescan(&mut plan, folder.as_deref());
        }
        let _ = weak.upgrade_in_event_loop(move |w| {
            show_blocked(&w, &plan);
            with(|s| s.plan = Some((plan, name, group)));
            report(&w, String::new());
        });
    });
}

// ---- FTB App ---------------------------------------------------------------

fn show_apps(window: &FtbWindow) {
    let selected = with(|s| {
        let mut order: Vec<AppInstance> = s.apps.iter().map(|(p, _)| p.clone()).filter(|p| rl_engine::ftb::matches(&p.name, &s.app_filter)).collect();
        rl_engine::ftb::sort_app(&mut order, s.app_sorting);
        s.app_shown = order.iter().filter_map(|p| s.apps.iter().position(|(a, _)| a.path == p.path)).collect();
        let rows: Vec<FtbRow> = s
            .app_shown
            .iter()
            .map(|&i| {
                let (p, icon) = &s.apps[i];
                FtbRow { name: p.name.as_str().into(), note: format!("Minecraft {}", p.mc_version).into(), logo: icon.clone() }
            })
            .collect();
        s.app_rows.set_vec(rows);
        s.app_current.as_ref().and_then(|c| s.app_shown.iter().position(|&i| &s.apps[i].0.path == c)).map_or(-1, |i| i as i32)
    });
    window.set_app_selected(selected);
}

/// `ListModel::update`
fn scan_apps(window: &FtbWindow, data: &Path) {
    let client = match Client::open(Some(data)) {
        Ok(c) => c,
        Err(e) => return report(window, format!("{e:#}")),
    };
    window.set_app_path(client.app_path().into());
    let found: Vec<(AppInstance, Image)> =
        client.app_instances().into_iter().map(|p| { let icon = Client::app_icon(&p).map(|png| image(&png)).unwrap_or_default(); (p, icon) }).collect();
    let empty = found.is_empty();
    with(|s| {
        s.apps = found;
        s.app_current = None;
    });
    show_apps(window);
    if empty {
        window.set_message("No FTB App instances found; choose their folder with Browse.".into());
    }
}

fn app_pick(window: &FtbWindow, index: i32) {
    let Some(pack) = usize::try_from(index).ok().and_then(|i| with(|s| s.app_shown.get(i).map(|&a| s.apps[a].0.clone()))) else { return };
    with(|s| s.app_current = Some(pack.path.clone()));
    window.set_app_selected(index);
    window.set_app_name(pack.name.as_str().into());
}

fn app_import(window: &FtbWindow, main: &MainWindow, data: &Path) {
    let Some(pack) = with(|s| s.app_current.as_ref().and_then(|c| s.apps.iter().find(|(p, _)| &p.path == c)).map(|(p, _)| p.clone())) else { return };
    let (name, group) = (window.get_app_name().to_string(), window.get_app_group().to_string());
    window.set_busy(true);
    window.set_message(format!("Copying {}…", pack.name).into());
    let (weak, main_weak, dir) = (window.as_weak(), main.as_weak(), data.to_owned());
    std::thread::spawn(move || {
        let result = Client::open(Some(&dir)).and_then(|c| c.import_app(&pack, &name, Some(&group), &mut |_| {}));
        let _ = weak.upgrade_in_event_loop(move |w| match result {
            Ok(created) => report(&w, format!("Created the instance {}.", created.name)),
            Err(e) => report(&w, format!("{e:#}")),
        });
        let _ = main_weak.upgrade_in_event_loop(|main| main.invoke_refresh());
    });
}

// ---- legacy FTB ------------------------------------------------------------

fn list_index(kind: PackType) -> usize {
    match kind {
        PackType::Public => 0,
        PackType::ThirdParty => 1,
        PackType::Private => 2,
    }
}

fn legacy_show(window: &FtbWindow) {
    let list = window.get_legacy_list().clamp(0, 2) as usize;
    let sorting = AppSorting::ALL.get(window.get_legacy_sorting() as usize).copied().unwrap_or_default();
    let selected = with(|s| {
        let mut order: Vec<LegacyPack> = s.legacy[list].iter().filter(|p| rl_engine::ftb::matches_legacy(p, &s.legacy_filter)).cloned().collect();
        rl_engine::ftb::sort_legacy(&mut order, sorting);
        s.legacy_shown = order.iter().filter_map(|p| s.legacy[list].iter().position(|a| a == p)).collect();
        let rows: Vec<FtbRow> = order
            .iter()
            .map(|p| FtbRow { name: p.name.as_str().into(), note: format!("Minecraft {}", p.mc_version).into(), logo: s.legacy_logos.get(&p.logo).cloned().unwrap_or_default() })
            .collect();
        s.legacy_rows.set_vec(rows);
        s.legacy_current.as_ref().and_then(|c| order.iter().position(|p| p == c)).map_or(-1, |i| i as i32)
    });
    window.set_legacy_selected(selected);
    if selected < 0 {
        window.set_legacy_versions(ModelRc::default());
    }
}

/// Adds packs to their list and loads their logos.
fn legacy_add(window: &FtbWindow, data: &Path, packs: Vec<LegacyPack>) {
    with(|s| {
        for pack in &packs {
            s.legacy[list_index(pack.kind)].push(pack.clone());
        }
    });
    legacy_show(window);
    let (weak, dir) = (window.as_weak(), data.to_owned());
    std::thread::spawn(move || {
        let Ok(client) = Client::open(Some(&dir)) else { return };
        for pack in packs {
            let Some(png) = block_on(async { Ok(client.legacy_logo(&pack).await) }).ok().flatten().and_then(|p| std::fs::read(p).ok()) else { continue };
            let _ = weak.upgrade_in_event_loop(move |w| {
                with(|s| s.legacy_logos.insert(pack.logo.clone(), image(&png)));
                legacy_show(&w);
            });
        }
    });
}

/// `Page::openedImpl`: the lists and the private packs, once.
fn legacy_open(window: &FtbWindow, data: &Path) {
    if with(|s| std::mem::replace(&mut s.legacy_loaded, true)) {
        return;
    }
    window.set_busy(true);
    window.set_message("Loading the legacy FTB packs…".into());
    let (weak, dir) = (window.as_weak(), data.to_owned());
    std::thread::spawn(move || {
        let loaded = block_on(async {
            let client = Client::open(Some(&dir))?;
            let lists = client.legacy_packs().await;
            let mut private = Vec::new();
            let mut failed = Vec::new();
            for code in client.private_codes() {
                match client.private_packs(&code).await {
                    Ok(packs) => private.extend(packs),
                    Err(_) => failed.push(code),
                }
            }
            Ok((lists, private, failed))
        });
        let _ = weak.upgrade_in_event_loop(move |w| {
            let (lists, private, failed) = match loaded {
                Ok(l) => l,
                Err(e) => return report(&w, format!("{e:#}")),
            };
            let mut text = String::new();
            let mut packs = private;
            match lists {
                Ok((public, third)) => packs.extend(public.into_iter().chain(third)),
                Err(e) => text = format!("{e:#}"),
            }
            for code in failed {
                text += &format!("\nFailed to download pack information for code {code}.");
            }
            report(&w, text.trim().to_owned());
            legacy_add(&w, &dir, packs);
        });
    });
}

fn legacy_pick(window: &FtbWindow, index: i32) {
    let list = window.get_legacy_list().clamp(0, 2) as usize;
    let Some(pack) = usize::try_from(index).ok().and_then(|i| with(|s| s.legacy_shown.get(i).and_then(|&a| s.legacy[list].get(a)).cloned())) else { return };
    window.set_legacy_selected(index);
    let mods: String = pack.mods.split(';').map(|m| format!("\n• {}", m.trim())).collect();
    window.set_legacy_details(format!("{}\nPack by {}\nMinecraft {}\n\n{}\n{mods}", pack.name, pack.author, pack.mc_version, pack.description).into());
    let versions: Vec<SharedString> = if pack.broken { Vec::new() } else { rl_engine::ftb::legacy_versions(&pack).iter().map(|v| v.as_str().into()).collect() };
    window.set_legacy_versions(ModelRc::new(VecModel::from(versions)));
    window.set_legacy_version(0);
    window.set_legacy_name(pack.name.as_str().into());
    with(|s| s.legacy_current = Some(pack));
}

fn legacy_add_code(window: &FtbWindow, data: &Path) {
    let code = window.get_legacy_code().trim().to_owned();
    if code.is_empty() {
        return;
    }
    window.set_busy(true);
    window.set_message(format!("Looking for the pack {code}…").into());
    let (weak, dir) = (window.as_weak(), data.to_owned());
    std::thread::spawn(move || {
        let found = block_on(async {
            let client = Client::open(Some(&dir))?;
            client.add_private_code(&code)?;
            client.private_packs(&code).await
        });
        let _ = weak.upgrade_in_event_loop(move |w| match found {
            Ok(packs) => {
                w.set_legacy_code("".into());
                report(&w, if packs.is_empty() { format!("No pack has the code {code}.") } else { String::new() });
                legacy_add(&w, &dir, packs);
            }
            Err(e) => report(&w, format!("Failed to download pack information for code {code}: {e:#}")),
        });
    });
}

fn legacy_remove_code(window: &FtbWindow, data: &Path) {
    let Some(pack) = with(|s| s.legacy_current.clone()).filter(|p| p.kind == PackType::Private) else { return };
    let result = Client::open(Some(data)).and_then(|c| c.remove_private_code(&pack.pack_code));
    with(|s| {
        s.legacy[2].retain(|p| p.pack_code != pack.pack_code);
        s.legacy_current = None;
    });
    window.set_message(result.err().map(|e| format!("{e:#}")).unwrap_or_default().into());
    legacy_show(window);
}

fn legacy_install(window: &FtbWindow, main: &MainWindow, data: &Path) {
    let Some(pack) = with(|s| s.legacy_current.clone()) else { return };
    let versions = rl_engine::ftb::legacy_versions(&pack);
    let Some(version) = usize::try_from(window.get_legacy_version()).ok().and_then(|i| versions.get(i).cloned()) else { return };
    let (name, group) = (window.get_legacy_name().to_string(), window.get_legacy_group().to_string());
    window.set_busy(true);
    window.set_message(format!("Downloading {} {version}…", pack.name).into());
    let (weak, main_weak, dir) = (window.as_weak(), main.as_weak(), data.to_owned());
    std::thread::spawn(move || {
        let result = block_on(async { Client::open(Some(&dir))?.legacy_install(&pack, &version, &name, Some(&group)).await });
        let _ = weak.upgrade_in_event_loop(move |w| match result {
            Ok(created) => report(&w, format!("Created the instance {}.", created.name)),
            Err(e) => report(&w, format!("{e:#}")),
        });
        let _ = main_weak.upgrade_in_event_loop(|main| main.invoke_refresh());
    });
}

pub fn setup(ui: &MainWindow, data: &Path) {
    let (main, data) = (ui.as_weak(), data.to_owned());
    ui.on_open_ftb(move || {
        let Some(main) = main.upgrade() else { return };
        let existing = with(|s| s.window.as_ref().map(|w| w.as_weak()));
        let window = match existing.and_then(|w| w.upgrade()) {
            Some(window) => window,
            None => match FtbWindow::new() {
                Ok(window) => {
                    crate::appearance::follow(&window);
                    window.set_packs(ModelRc::from(with(|s| s.rows.clone())));
                    window.set_apps(ModelRc::from(with(|s| s.app_rows.clone())));
                    window.set_legacy(ModelRc::from(with(|s| s.legacy_rows.clone())));
                    let labels = |l: Vec<&str>| ModelRc::new(VecModel::from(l.into_iter().map(SharedString::from).collect::<Vec<_>>()));
                    window.set_sortings(labels(Sorting::ALL.iter().map(|s| s.label()).collect()));
                    window.set_sorting(Sorting::ALL.iter().position(|s| *s == Sorting::default()).unwrap_or(0) as i32);
                    window.set_app_sortings(labels(AppSorting::ALL.iter().map(|s| s.label()).collect()));
                    window.set_app_sorting(0);
                    wire(&window, &main, &data);
                    with(|s| s.window = Some(window.clone_strong()));
                    scan_apps(&window, &data);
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

fn wire(window: &FtbWindow, main: &MainWindow, data: &Path) {
    let weak = window.as_weak();
    window.on_filter(move |term| {
        with(|s| s.filter = term.to_string());
        if let Some(w) = weak.upgrade() {
            show(&w);
        }
    });
    let weak = window.as_weak();
    window.on_sort_changed(move |i| {
        with(|s| s.sorting = Sorting::ALL.get(i as usize).copied().unwrap_or_default());
        if let Some(w) = weak.upgrade() {
            show(&w);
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
    let (weak, dir) = (window.as_weak(), data.to_owned());
    window.on_blocked_folder(move || {
        let (weak, dir) = (weak.clone(), dir.clone());
        let _ = slint::spawn_local(async move {
            let picked = rfd::AsyncFileDialog::new().set_title("Choose a folder with the downloaded files").pick_folder().await;
            if let (Some(folder), Some(w)) = (picked, weak.upgrade()) {
                rescan(&w, &dir, Some(folder.path().to_owned()));
            }
        });
    });
    let (weak, dir) = (window.as_weak(), data.to_owned());
    window.on_blocked_rescan(move || {
        if let Some(w) = weak.upgrade() {
            rescan(&w, &dir, None);
        }
    });
    let (weak, main_weak, dir) = (window.as_weak(), main.as_weak(), data.to_owned());
    window.on_blocked_accept(move || {
        let (Some(w), Some(main)) = (weak.upgrade(), main_weak.upgrade()) else { return };
        let Some((plan, name, group)) = with(|s| s.plan.take()) else { return };
        w.set_show_blocked(false);
        run(&w, &main, &dir, plan, name, group);
    });
    let weak = window.as_weak();
    window.on_blocked_cancel(move || {
        with(|s| s.plan = None);
        if let Some(w) = weak.upgrade() {
            w.set_show_blocked(false);
            report(&w, "Cancelled.".into());
        }
    });
    let weak = window.as_weak();
    window.on_open_url(move |url| {
        if let (Err(e), Some(w)) = (crate::mods::open_folder(Path::new(url.as_str())), weak.upgrade()) {
            w.set_message(format!("{e}").into());
        }
    });

    let weak = window.as_weak();
    window.on_app_filter(move |term| {
        with(|s| s.app_filter = term.to_string());
        if let Some(w) = weak.upgrade() {
            show_apps(&w);
        }
    });
    let weak = window.as_weak();
    window.on_app_sort_changed(move |i| {
        with(|s| s.app_sorting = AppSorting::ALL.get(i as usize).copied().unwrap_or_default());
        if let Some(w) = weak.upgrade() {
            show_apps(&w);
        }
    });
    let weak = window.as_weak();
    window.on_app_pick(move |i| {
        if let Some(w) = weak.upgrade() {
            app_pick(&w, i);
        }
    });
    let (weak, dir) = (window.as_weak(), data.to_owned());
    window.on_app_refresh(move || {
        if let Some(w) = weak.upgrade() {
            w.set_message("".into());
            scan_apps(&w, &dir);
        }
    });
    let (weak, dir) = (window.as_weak(), data.to_owned());
    window.on_app_browse(move || {
        let (weak, dir) = (weak.clone(), dir.clone());
        let _ = slint::spawn_local(async move {
            let start = weak.upgrade().map(|w| w.get_app_path().to_string()).unwrap_or_default();
            let mut dialog = rfd::AsyncFileDialog::new().set_title("Select FTBApp instances directory");
            if !start.is_empty() {
                dialog = dialog.set_directory(&start);
            }
            let (Some(folder), Some(w)) = (dialog.pick_folder().await, weak.upgrade()) else { return };
            let saved = Client::open(Some(&dir)).and_then(|mut c| c.set_app_path(folder.path()));
            w.set_message(saved.err().map(|e| format!("{e:#}")).unwrap_or_default().into());
            scan_apps(&w, &dir);
        });
    });
    let (weak, main_weak, dir) = (window.as_weak(), main.as_weak(), data.to_owned());
    window.on_app_import(move || {
        if let (Some(w), Some(main)) = (weak.upgrade(), main_weak.upgrade()) {
            app_import(&w, &main, &dir);
        }
    });

    let (weak, dir) = (window.as_weak(), data.to_owned());
    window.on_legacy_open(move || {
        if let Some(w) = weak.upgrade() {
            legacy_open(&w, &dir);
        }
    });
    let weak = window.as_weak();
    window.on_legacy_filter(move |term| {
        with(|s| s.legacy_filter = term.to_string());
        if let Some(w) = weak.upgrade() {
            legacy_show(&w);
        }
    });
    let weak = window.as_weak();
    window.on_legacy_changed(move || {
        if let Some(w) = weak.upgrade() {
            legacy_show(&w);
        }
    });
    let weak = window.as_weak();
    window.on_legacy_pick(move |i| {
        if let Some(w) = weak.upgrade() {
            legacy_pick(&w, i);
        }
    });
    let (weak, dir) = (window.as_weak(), data.to_owned());
    window.on_legacy_add_code(move || {
        if let Some(w) = weak.upgrade() {
            legacy_add_code(&w, &dir);
        }
    });
    let (weak, dir) = (window.as_weak(), data.to_owned());
    window.on_legacy_remove_code(move || {
        if let Some(w) = weak.upgrade() {
            legacy_remove_code(&w, &dir);
        }
    });
    let (weak, main_weak, dir) = (window.as_weak(), main.as_weak(), data.to_owned());
    window.on_legacy_install(move || {
        if let (Some(w), Some(main)) = (weak.upgrade(), main_weak.upgrade()) {
            legacy_install(&w, &main, &dir);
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
    fn descriptions() {
        let pack = Modpack { name: "P".into(), plays: 3, installs: 2, description: "**d**".into(), ..Default::default() };
        assert_eq!(describe(&pack), "P\n3 plays, 2 installs\n\n**d**");
    }
}
