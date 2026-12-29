//! The first-run setup wizard (`ui/setupwizard/SetupWizard.cpp` and its pages,
//! `ui/widgets/JavaWizardWidget.cpp`) over `bora_engine::setup_wizard`: which
//! pages and what they save are decided there; this shows them over the main
//! window until the wizard is finished or skipped (D-045). The Language and
//! Appearance pages are the launcher's own (`LanguageSelection`, `ThemeFields`),
//! the login is the accounts dialog.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use bora_engine::Player;
use bora_engine::java::{Checked, Installation};
use bora_engine::setup_wizard::{self as engine, Check, JavaPage, JavaStatus, Level, Page, Plan, Validation};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::accounts::block_on;
use crate::{AppearanceState, JavaRow, MainWindow, SetupWizardState, WizardPage};

/// `BuildConfig.LAUNCHER_DISPLAYNAME`
const DISPLAY_NAME: &str = "Bora";
/// `BuildConfig.HELP_URL` with `java-wizard` (Prism's help pages).
const JAVA_HELP_URL: &str = "https://prismlauncher.org/wiki/help-pages/java-wizard";

/// What the Java page knows besides its widgets.
#[derive(Default)]
struct Java {
    status: JavaStatus,
    /// The last check that worked: whether its Java is 64-bit (`m_result.is_64bit`).
    bits_64: Option<bool>,
    /// What the status button tells about the last check.
    details: String,
    found: Vec<Installation>,
    checking: bool,
    queued: Option<String>,
}

/// An open message box and what it answers.
#[derive(Clone, Copy, PartialEq)]
enum Asking {
    /// An information (OK).
    Info,
    /// "Do you wish to proceed?" before Next (`false`) or Finish (`true`).
    Proceed(bool),
}

struct Wizard {
    data: PathBuf,
    pages: Vec<Page>,
    current: usize,
    /// `QWizard::IndependentPages`: `initializePage` only on the first visit.
    visited: Vec<bool>,
    java: Java,
    asking: Option<Asking>,
    /// "Add Microsoft account" was clicked: a login moves on.
    login: bool,
    then: Option<Box<dyn FnOnce()>>,
}

thread_local! {
    static WIZARD: RefCell<Option<Wizard>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Wizard) -> R) -> Option<R> {
    WIZARD.with(|w| w.borrow_mut().as_mut().map(f))
}

fn slint_page(page: Page) -> WizardPage {
    match page {
        Page::Language => WizardPage::Language,
        Page::Java => WizardPage::Java,
        Page::AutoJava => WizardPage::AutoJava,
        Page::Paste => WizardPage::Paste,
        Page::Theme => WizardPage::Theme,
        Page::Login => WizardPage::Login,
    }
}

/// `createSetupWizard`'s decision; call it before anything can set `Language`.
pub fn plan(data: &Path) -> Plan {
    engine::start(Some(data)).unwrap_or_else(|e| {
        eprintln!("Setup wizard: {e:#}");
        Plan::default()
    })
}

/// A text set from Rust: Prism's translation with `%1`… filled in.
fn tr(context: &str, source: &str, args: &[&str]) -> String {
    let mut text = crate::i18n::tr(context, source);
    for (i, arg) in args.iter().enumerate() {
        text = text.replace(&format!("{{{i}}}"), arg);
    }
    text
}

/// The text of a Qt rich-text label (`<html>…</html>`), without its tags.
fn plain(html: &str) -> String {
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
    out.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").trim().to_owned()
}

/// `retranslate` of the wizard and its pages: the texts set from Rust.
pub fn relabel(ui: &MainWindow) {
    let Some(page) = with(|w| w.pages.get(w.current).copied()).flatten() else { return };
    let s = ui.global::<SetupWizardState>();
    let (title, subtitle) = match page {
        Page::Language => (tr("LanguageWizardPage", "Language", &[]), tr("LanguageWizardPage", "Select the language to use in %1", &[DISPLAY_NAME])),
        // Prism's text names Prism Launcher instead of LAUNCHER_DISPLAYNAME.
        Page::Java => (
            tr("JavaWizardPage", "Java", &[]),
            tr("JavaWizardPage", "Please select how much memory to allocate to instances and if Prism Launcher should manage Java automatically or manually.", &[])
                .replace("Prism Launcher", DISPLAY_NAME),
        ),
        Page::Theme => (tr("ThemeWizardPage", "Appearance", &[]), tr("ThemeWizardPage", "Select theme and icons to use", &[])),
        Page::AutoJava | Page::Paste | Page::Login => (String::new(), String::new()),
    };
    s.set_title(title.into());
    s.set_subtitle(subtitle.into());
    let heading = |context: &str, text: &str| plain(&tr(context, &format!("<html><head/><body><p><span style=\" font-size:14pt; font-weight:600;\">{text}</span></p></body></html>"), &[]));
    s.set_auto_java_heading(heading("AutoJavaWizardPage", "New Feature Alert!").into());
    s.set_login_heading(heading("LoginWizardPage", "Add Microsoft account").into());
}

/// Shows the wizard if `plan` has pages; `then` runs once it is closed (at once
/// without pages): `performMainStartupAction`.
pub fn setup(ui: &MainWindow, data: &Path, plan: Plan, then: impl FnOnce() + 'static) {
    if plan.pages.is_empty() {
        return then();
    }
    let count = plan.pages.len();
    let s = ui.global::<SetupWizardState>();
    s.set_pages(ModelRc::new(VecModel::from(plan.pages.iter().copied().map(slint_page).collect::<Vec<_>>())));
    WIZARD.with(|w| {
        *w.borrow_mut() = Some(Wizard {
            data: data.to_owned(),
            pages: plan.pages.clone(),
            current: 0,
            visited: vec![false; count],
            java: Java::default(),
            asking: None,
            login: false,
            then: Some(Box::new(then)),
        })
    });
    show_page(ui, 0);
    s.set_shown(true);

    // "set default theme after going into theme wizard", once the system's colour
    // scheme is known (the window exists).
    {
        let (weak, dir) = (ui.as_weak(), data.to_owned());
        let _ = slint::spawn_local(async move {
            use slint::winit_030::{WinitWindowAccessor, winit};
            let Some(ui) = weak.upgrade() else { return };
            let dark = match ui.window().winit_window().await {
                Ok(window) => window.theme() == Some(winit::window::Theme::Dark),
                Err(_) => false,
            };
            match engine::default_themes(Some(&dir), &plan, dark) {
                // ThemeManager::applyCurrentlySelectedTheme
                Ok(()) => ui.global::<AppearanceState>().invoke_reload(),
                Err(e) => eprintln!("Setup wizard: {e:#}"),
            }
        });
    }

    let weak = ui.as_weak();
    s.on_next(move || {
        if let Some(ui) = weak.upgrade() {
            validate_and_go(&ui, false);
        }
    });
    let weak = ui.as_weak();
    s.on_finish(move || {
        if let Some(ui) = weak.upgrade() {
            validate_and_go(&ui, true);
        }
    });
    let weak = ui.as_weak();
    s.on_back(move || {
        let (Some(ui), Some(current)) = (weak.upgrade(), with(|w| w.current)) else { return };
        if current > 0 {
            show_page(&ui, current - 1);
        }
    });
    let weak = ui.as_weak();
    s.on_skip(move || {
        if let Some(ui) = weak.upgrade() {
            close(&ui, false);
        }
    });
    let weak = ui.as_weak();
    s.on_refresh(move || {
        if let Some(ui) = weak.upgrade() {
            refresh(&ui);
        }
    });
    let weak = ui.as_weak();
    s.on_box_answer(move |answer| {
        if let Some(ui) = weak.upgrade() {
            box_answer(&ui, answer);
        }
    });
    let weak = ui.as_weak();
    s.on_login(move || {
        let Some(ui) = weak.upgrade() else { return };
        // LoginWizardPage::on_pushButton_clicked: the login dialog, over the wizard.
        with(|w| w.login = true);
        ui.set_show_accounts(true);
        ui.invoke_login();
    });

    let weak = ui.as_weak();
    s.on_java_auto_changed(move || {
        if let Some(ui) = weak.upgrade() {
            thresholds(&ui);
        }
    });
    let weak = ui.as_weak();
    s.on_java_memory_changed(move || {
        if let Some(ui) = weak.upgrade() {
            thresholds(&ui);
        }
    });
    let weak = ui.as_weak();
    s.on_java_pick(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        // javaVersionSelected
        let Some(java) = with(|w| w.java.found.get(i as usize).cloned()).flatten() else { return };
        let s = ui.global::<SetupWizardState>();
        s.set_java_selected(i);
        s.set_java_perm_gen_visible(java.version.requires_perm_gen());
        let path = java.path.display().to_string();
        s.set_java_path(path.as_str().into());
        check(&ui, path);
    });
    let weak = ui.as_weak();
    s.on_java_browse(move || {
        let weak = weak.clone();
        let _ = slint::spawn_local(async move {
            let title = tr("JavaWizardWidget", "Find Java executable", &[]);
            let picked = rfd::AsyncFileDialog::new().set_title(title).pick_file().await;
            if let (Some(file), Some(ui)) = (picked, weak.upgrade()) {
                let path = file.path().display().to_string();
                ui.global::<SetupWizardState>().set_java_path(path.as_str().into());
                check(&ui, path);
            }
        });
    });
    let weak = ui.as_weak();
    s.on_java_path_edited(move || {
        let Some(ui) = weak.upgrade() else { return };
        // checkJavaPathOnEdit: only a file called *java* is checked while typing.
        let path = ui.global::<SetupWizardState>().get_java_path().to_string();
        let data = with(|w| w.data.clone()).unwrap_or_default();
        let named_java = engine::resolve_executable(&data, &path)
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().split('.').next().unwrap_or_default().to_lowercase()))
            .is_some_and(|base| base.contains("java"));
        if named_java {
            check(&ui, path);
        } else if with(|w| !w.java.checking).unwrap_or(false) {
            set_status(&ui, JavaStatus::NotSet);
        }
    });
    let weak = ui.as_weak();
    s.on_java_status_clicked(move || {
        let Some(ui) = weak.upgrade() else { return };
        let Some((status, details)) = with(|w| (w.java.status, w.java.details.clone())) else { return };
        let failed = match status {
            JavaStatus::NotSet => return check(&ui, ui.global::<SetupWizardState>().get_java_path().to_string()),
            JavaStatus::Pending => return,
            JavaStatus::Good => false,
            _ => true,
        };
        let title = if failed { tr("QObject", "Java test failure", &[]) } else { tr("QObject", "Java test success", &[]) };
        message(&ui, &title, &details);
    });
}

/// A message box with OK.
fn message(ui: &MainWindow, title: &str, text: &str) {
    with(|w| w.asking = Some(Asking::Info));
    let s = ui.global::<SetupWizardState>();
    s.set_box_kind(0);
    s.set_box_title(title.into());
    s.set_box_text(text.into());
    s.set_box_shown(true);
}

fn show_page(ui: &MainWindow, index: usize) {
    let Some((page, first, data)) = with(|w| {
        w.current = index;
        let first = !std::mem::replace(&mut w.visited[index], true);
        (w.pages[index], first, w.data.clone())
    }) else {
        return;
    };
    let s = ui.global::<SetupWizardState>();
    s.set_current(index as i32);
    relabel(ui);
    if !first {
        return;
    }
    // initializePage
    match page {
        Page::Language => {
            if let Err(e) = crate::i18n::show_languages(ui, &data) {
                ui.global::<crate::LanguageState>().set_message(format!("{e:#}").into());
            }
        }
        Page::Java => init_java(ui, &data),
        _ => {}
    }
}

/// `JavaWizardWidget::initialize`
fn init_java(ui: &MainWindow, data: &Path) {
    let s = ui.global::<SetupWizardState>();
    let initial = engine::with_settings(Some(data), |g| Ok((JavaPage::initial(g)?, g.get("PermGen")?.to_int())));
    match initial {
        Ok((page, perm_gen)) => {
            s.set_java_min_mem(page.min_mem as i32);
            s.set_java_max_mem(page.max_mem as i32);
            s.set_java_perm_gen(perm_gen as i32);
            s.set_java_auto_detect(page.auto_detect);
            s.set_java_auto_download(page.auto_download);
        }
        Err(e) => s.set_java_message(format!("{e:#}").into()),
    }
    set_status(ui, JavaStatus::NotSet);
    load_javas(ui, false);
}

/// `VersionSelectWidget::loadList` over `bora_engine::java::installations_in`.
fn load_javas(ui: &MainWindow, from_refresh: bool) {
    let Some(data) = with(|w| w.data.clone()) else { return };
    let s = ui.global::<SetupWizardState>();
    s.set_java_loading(true);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let found = block_on(bora_engine::java::installations_in(Some(&data)));
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let s = ui.global::<SetupWizardState>();
            s.set_java_loading(false);
            match found {
                Ok(found) => {
                    s.set_java_list_error("".into());
                    let rows: Vec<JavaRow> = found
                        .iter()
                        .map(|j| JavaRow { name: format!("Java {} · {} · {}", j.version.string, j.arch, j.vendor).into(), path: j.path.display().to_string().into() })
                        .collect();
                    s.set_java_rows(ModelRc::new(VecModel::from(rows)));
                    s.set_java_selected(-1);
                    with(|w| w.java.found = found);
                }
                // JavaCommon::javaCheckNotFound
                Err(e) if from_refresh => message(&ui, &tr("QObject", "Java test failure", &[]), &format!("{}\n\n{e:#}", tr("QObject", "Java checker library could not be found. Please check your installation.", &[]))),
                Err(e) => s.set_java_list_error(format!("{e:#}").into()),
            }
        });
    });
}

/// `setJavaStatus`
fn set_status(ui: &MainWindow, status: JavaStatus) {
    with(|w| w.java.status = status);
    let level = match status {
        JavaStatus::NotSet | JavaStatus::Pending => 0,
        JavaStatus::Good => 1,
        _ => 2,
    };
    ui.global::<SetupWizardState>().set_java_status(level);
}

/// `checkJavaPath`: one check at a time, the last path asked for next.
fn check(ui: &MainWindow, path: String) {
    let Some((data, busy)) = with(|w| (w.data.clone(), w.java.checking)) else { return };
    if busy {
        with(|w| w.java.queued = Some(path));
        return;
    }
    let Some(java) = engine::resolve_executable(&data, &path) else {
        with(|w| w.java.details = tr("QObject", "The specified file either doesn't exist or is not a proper executable.", &[]));
        return set_status(ui, JavaStatus::DoesNotExist);
    };
    set_status(ui, JavaStatus::Pending);
    with(|w| w.java.checking = true);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let result = block_on(bora_engine::java::check(&java));
        let _ = weak.upgrade_in_event_loop(move |ui| finished(&ui, result));
    });
}

/// `checkFinished`
fn finished(ui: &MainWindow, result: anyhow::Result<Checked>) {
    let lines = |text: &str| text.replace("<br />", "\n");
    let (status, bits_64, details) = match result {
        Ok(Checked::Valid(java)) => (
            JavaStatus::Good,
            Some(java.is_64bit),
            lines(&tr("QObject", "Java test succeeded!<br />Platform reported: %1<br />Java version reported: %2<br />", &[&java.arch, &java.version.string])),
        ),
        Ok(Checked::ReturnedInvalidData(out)) => (JavaStatus::ReturnedInvalidData, None, lines(&tr("QObject", "The specified Java binary returned unexpected results:<br />", &[])) + &out),
        Ok(Checked::Errored(e)) => (JavaStatus::DoesNotStart, None, lines(&tr("QObject", "The specified Java binary didn't start properly.<br />", &[])) + &e),
        // No JavaCheck.jar: it cannot start either.
        Err(e) => (JavaStatus::DoesNotStart, None, format!("{}\n{e:#}", tr("QObject", "Java checker library could not be found. Please check your installation.", &[]))),
    };
    let queued = with(|w| {
        w.java.bits_64 = bits_64;
        w.java.details = details;
        w.java.checking = false;
        w.java.queued.take()
    })
    .flatten();
    set_status(ui, status);
    thresholds(ui);
    if let Some(path) = queued {
        check(ui, path);
    }
}

/// `updateThresholds`
fn thresholds(ui: &MainWindow) {
    let s = ui.global::<SetupWizardState>();
    let bits_64 = with(|w| w.java.bits_64 == Some(true)).unwrap_or(false);
    let (level, tip) = engine::memory_level(s.get_java_min_mem().into(), s.get_java_max_mem().into(), engine::total_ram_mib(), s.get_java_auto_download(), bits_64);
    s.set_java_memory_level(match level {
        Level::Good => 0,
        Level::Warning => 1,
        Level::Bad => 2,
    });
    s.set_java_memory_tip(if tip.is_empty() { "".into() } else { tr("JavaWizardWidget", tip, &[]).into() });
}

fn java_page(ui: &MainWindow) -> JavaPage {
    let s = ui.global::<SetupWizardState>();
    JavaPage {
        auto_detect: s.get_java_auto_detect(),
        auto_download: s.get_java_auto_download(),
        java_path: s.get_java_path().into(),
        min_mem: s.get_java_min_mem().into(),
        max_mem: s.get_java_max_mem().into(),
        perm_gen: s.get_java_perm_gen_visible().then(|| s.get_java_perm_gen().into()),
    }
}

/// `JavaWizardPage::validatePage` with the result of `validate`.
fn save_java(ui: &MainWindow, result: Validation) -> bool {
    let (Some(data), page) = (with(|w| w.data.clone()), java_page(ui)) else { return false };
    match engine::with_settings(Some(&data), |g| engine::save_java(g, &page, result)) {
        Ok(go) => go,
        Err(e) => {
            ui.global::<SetupWizardState>().set_java_message(format!("Not saved: {e:#}").into());
            false
        }
    }
}

/// `validateCurrentPage`, then the next page (`next`) or `accept` (`finish`).
fn validate_and_go(ui: &MainWindow, finish: bool) {
    let Some((page, data)) = with(|w| (w.pages[w.current], w.data.clone())) else { return };
    let s = ui.global::<SetupWizardState>();
    let saved = match page {
        Page::Language => {
            let key = crate::i18n::selected_language(ui).unwrap_or_else(|| bora_engine::translations::DEFAULT.into());
            engine::save_language(Some(&data), &key)
        }
        Page::AutoJava => engine::with_settings(Some(&data), |g| engine::save_auto_java(g, s.get_auto_java_enable())),
        Page::Paste => engine::with_settings(Some(&data), |g| engine::save_paste(g, !s.get_paste_use_default())),
        Page::Java => {
            let Some((status, bits_64)) = with(|w| (w.java.status, w.java.bits_64)) else { return };
            let page = java_page(ui);
            match engine::validate(status, page.auto_download, bits_64 == Some(false), page.max_heap()) {
                Check::Done(result) => {
                    if save_java(ui, result) {
                        go(ui, finish);
                    }
                }
                Check::Ask(q) => {
                    with(|w| w.asking = Some(Asking::Proceed(finish)));
                    s.set_box_kind(1);
                    s.set_box_title(tr("JavaWizardWidget", q.title, &[]).into());
                    s.set_box_text(tr("JavaWizardWidget", q.text, &[DISPLAY_NAME]).trim_end().into());
                    s.set_box_shown(true);
                }
            }
            return;
        }
        // ThemeWizardPage (saved as it changes) and LoginWizardPage
        Page::Theme | Page::Login => Ok(()),
    };
    match saved {
        Ok(()) => go(ui, finish),
        Err(e) => eprintln!("Setup wizard: not saved: {e:#}"),
    }
}

fn go(ui: &MainWindow, finish: bool) {
    let Some((current, count)) = with(|w| (w.current, w.pages.len())) else { return };
    if finish || current + 1 >= count {
        close(ui, true);
    } else {
        show_page(ui, current + 1);
    }
}

fn box_answer(ui: &MainWindow, answer: i32) {
    ui.global::<SetupWizardState>().set_box_shown(false);
    match with(|w| w.asking.take()).flatten() {
        Some(Asking::Proceed(finish)) => {
            if answer == 2 {
                let _ = crate::mods::open_folder(Path::new(JAVA_HELP_URL));
            }
            // Yes: JavaBad; No and Help: Bad (the automatic settings are saved all the same).
            if save_java(ui, if answer == 0 { Validation::JavaBad } else { Validation::Bad }) {
                go(ui, finish);
            }
        }
        Some(Asking::Info) | None => {}
    }
}

/// `CustomButton1`: `LanguageWizardPage::refresh` (`downloadIndex`) or
/// `JavaWizardPage::refresh` (the list again, unless Java is downloaded).
fn refresh(ui: &MainWindow) {
    let Some((page, data)) = with(|w| (w.pages[w.current], w.data.clone())) else { return };
    match page {
        Page::Language => {
            let weak = ui.as_weak();
            std::thread::spawn(move || {
                let result = block_on(bora_engine::translations::download_index(Some(&data), bora_engine::translations::FILES_URL));
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    if let Err(e) = result {
                        eprintln!("Translations Index Download Failed: {e:#}");
                    }
                    languages_changed(&ui, &data);
                });
            });
        }
        Page::Java if !(engine::JAVA_DOWNLOADER_ENABLED && ui.global::<SetupWizardState>().get_java_auto_download()) => load_javas(ui, true),
        _ => {}
    }
}

/// The languages (or the `Language` setting) changed: `languageSettingChanged`.
pub fn languages_changed(ui: &MainWindow, data: &Path) {
    let language_shown = with(|w| w.pages.iter().zip(&w.visited).any(|(p, v)| *p == Page::Language && *v)).unwrap_or(false);
    if language_shown && ui.global::<SetupWizardState>().get_shown() {
        let _ = crate::i18n::show_languages(ui, data);
    }
}

/// A login from the wizard's login page finished: the account becomes the
/// default one and the wizard goes on.
pub fn logged_in(ui: &MainWindow, data: &Path, name: &str) {
    if !with(|w| std::mem::take(&mut w.login)).unwrap_or(false) || !ui.global::<SetupWizardState>().get_shown() {
        return;
    }
    if let Err(e) = block_on(bora_engine::account::remember(Some(data), &Player::Account(Some(name.to_owned())))) {
        eprintln!("Setup wizard: {e:#}");
    }
    ui.set_show_accounts(false);
    // `wizard()->accept()` on the last page, else `next()`.
    validate_and_go(ui, false);
}

/// Closing the window while the wizard shows rejects it, like closing
/// Prism's QWizard: the launcher goes on to the main window (D-045).
pub fn reject_if_shown(ui: &MainWindow) -> bool {
    let shown = ui.global::<SetupWizardState>().get_shown();
    if shown {
        close(ui, false);
    }
    shown
}

/// `accept` or `reject`: the main window is usable, and `then` runs.
fn close(ui: &MainWindow, accepted: bool) {
    if !accepted {
        eprintln!("Setup wizard was not completed; continuing with the current settings");
    }
    let then = WIZARD.with(|w| w.borrow_mut().take()).and_then(|w| w.then);
    let s = ui.global::<SetupWizardState>();
    s.set_box_shown(false);
    s.set_shown(false);
    ui.invoke_focus_list();
    if let Some(then) = then {
        then();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rich_text_labels_become_plain() {
        let html = "<html><head/><body><p><span style=\" font-size:14pt; font-weight:600;\">New Feature Alert!</span></p></body></html>";
        assert_eq!(plain(html), "New Feature Alert!");
        assert_eq!(plain("Tom &amp; Jerry"), "Tom & Jerry");
    }
}
