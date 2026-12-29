//! Themes and the cat (`ui/themes/ThemeManager.cpp`, `ui/widgets/AppearanceWidget.cpp`,
//! `InstanceView::setPaintCat`) over `rl_engine::themes`: the theme's palette
//! paints the `Theme` global of every window; the cat image is drawn behind
//! the instance list.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use rl_engine::folders::Folder;
use rl_engine::themes::{self, Appearance, CatFit, CatImage, CatPack, Change, Color, IconTheme, LogLevel, Palette, ThemeKind};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::{AboutState, AppearanceField, AppearanceState, MainWindow, Theme};

/// The built-in cats (`apps/gui/cats`, see its NOTICE), by `:/backgrounds/` name.
const CATS: [(&str, &[u8]); 16] = [
    ("kitteh", include_bytes!("../cats/kitteh.png")),
    ("kitteh-xmas", include_bytes!("../cats/kitteh-xmas.png")),
    ("kitteh-bday", include_bytes!("../cats/kitteh-bday.png")),
    ("kitteh-spooky", include_bytes!("../cats/kitteh-spooky.png")),
    ("rory", include_bytes!("../cats/rory.png")),
    ("rory-xmas", include_bytes!("../cats/rory-xmas.png")),
    ("rory-bday", include_bytes!("../cats/rory-bday.png")),
    ("rory-spooky", include_bytes!("../cats/rory-spooky.png")),
    ("rory-flat", include_bytes!("../cats/rory-flat.png")),
    ("rory-flat-xmas", include_bytes!("../cats/rory-flat-xmas.png")),
    ("rory-flat-bday", include_bytes!("../cats/rory-flat-bday.png")),
    ("rory-flat-spooky", include_bytes!("../cats/rory-flat-spooky.png")),
    ("teawie", include_bytes!("../cats/teawie.png")),
    ("teawie-xmas", include_bytes!("../cats/teawie-xmas.png")),
    ("teawie-bday", include_bytes!("../cats/teawie-bday.png")),
    ("teawie-spooky", include_bytes!("../cats/teawie-spooky.png")),
];

/// The colours of the `Theme` global, derived from a QPalette.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    dark: bool,
    window: Color,
    base: Color,
    alternate_base: Color,
    header: Color,
    header_text: Color,
    text: Color,
    muted: Color,
    faded: Color,
    border: Color,
    highlight: Color,
    highlighted_text: Color,
    highlighted_muted: Color,
    link: Color,
    warning: Color,
    error: Color,
    good: Color,
    log: [Color; 6],
    fatal_background: Color,
}

impl Look {
    pub fn new(palette: &Palette, log: &themes::LogColors) -> Look {
        let dark = palette.is_dark();
        let text = palette.text;
        let log_color = |level: LogLevel| log.foreground(level).unwrap_or(text);
        // Our own warning, error and "running" colours where the log has none.
        let (warning, error, good) = if dark {
            (Color::rgb(0xf0, 0xc6, 0x74), Color::rgb(0xe0, 0x6c, 0x75), Color::rgb(0x7e, 0xc9, 0x7e))
        } else {
            (Color::rgb(0x9a, 0x60, 0x00), Color::rgb(0xc0, 0x30, 0x30), Color::rgb(0x2e, 0x7d, 0x32))
        };
        Look {
            dark,
            window: palette.window,
            base: palette.base,
            alternate_base: palette.alternate_base,
            header: palette.base.mix(text, 0.12),
            header_text: text.mix(palette.link, 0.5),
            text,
            muted: text.mix(palette.window, 0.3),
            faded: text.mix(palette.window, 0.5),
            border: palette.window.mix(text, 0.2),
            highlight: palette.highlight,
            highlighted_text: palette.highlighted_text,
            highlighted_muted: palette.highlighted_text.mix(palette.highlight, 0.3),
            link: palette.link,
            warning: log.foreground(LogLevel::Warning).unwrap_or(warning),
            error: log.foreground(LogLevel::Error).unwrap_or(error),
            good,
            log: LogLevel::ALL.map(log_color),
            fatal_background: log.background(LogLevel::Fatal).unwrap_or(Color { r: 0, g: 0, b: 0, a: 0 }),
        }
    }

    fn paint(&self, t: &Theme<'_>) {
        let c = |c: Color| slint::Color::from_argb_u8(c.a, c.r, c.g, c.b);
        t.set_dark(self.dark);
        t.set_window(c(self.window));
        t.set_base(c(self.base));
        t.set_alternate_base(c(self.alternate_base));
        t.set_header(c(self.header));
        t.set_header_text(c(self.header_text));
        t.set_text(c(self.text));
        t.set_muted(c(self.muted));
        t.set_faded(c(self.faded));
        t.set_border(c(self.border));
        t.set_highlight(c(self.highlight));
        t.set_highlighted_text(c(self.highlighted_text));
        t.set_highlighted_muted(c(self.highlighted_muted));
        t.set_link(c(self.link));
        t.set_warning(c(self.warning));
        t.set_error(c(self.error));
        t.set_good(c(self.good));
        t.set_log_message(c(self.log[LogLevel::Message as usize]));
        t.set_log_launcher(c(self.log[LogLevel::Launcher as usize]));
        t.set_log_debug(c(self.log[LogLevel::Debug as usize]));
        t.set_log_warning(c(self.log[LogLevel::Warning as usize]));
        t.set_log_error(c(self.log[LogLevel::Error as usize]));
        t.set_log_fatal(c(self.log[LogLevel::Fatal as usize]));
        t.set_log_fatal_background(c(self.fatal_background));
    }
}

/// Paints a window that follows the theme; `false` = the window is gone.
type Painter = Box<dyn Fn(&Look) -> bool>;

/// What the page lists and what is applied.
struct State {
    data: PathBuf,
    themes: Vec<themes::Theme>,
    icons: Vec<IconTheme>,
    cats: Vec<CatPack>,
    settings: Appearance,
    /// The system prefers dark colours (winit's theme), for the System theme.
    system_dark: bool,
    look: Option<Look>,
    windows: Vec<Painter>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.borrow_mut().as_mut().map(f))
}

/// The look of the current theme.
fn current_look(s: &State) -> Look {
    let theme = themes::current(&s.themes, &s.settings.theme);
    Look::new(&theme.palette_for(s.system_dark), &theme.log_colors_for(s.system_dark))
}

/// Paints every window that follows the theme.
fn repaint(s: &mut State) {
    let look = current_look(s);
    if s.look == Some(look) {
        return;
    }
    s.look = Some(look);
    s.windows.retain(|paint| paint(&look));
}

/// A window (Migrate, Technic…) takes the theme's colours now and on every change.
pub fn follow<C>(window: &C)
where
    C: ComponentHandle + 'static,
    for<'a> Theme<'a>: slint::Global<'a, C>,
{
    let weak = window.as_weak();
    let paint = move |look: &Look| match weak.upgrade() {
        Some(w) => {
            look.paint(&w.global::<Theme>());
            true
        }
        None => false,
    };
    with(|s| {
        paint(&current_look(s));
        s.windows.push(Box::new(paint));
    });
}

/// The system's light or dark preference changed (or became known).
pub fn set_system_dark(dark: bool) {
    with(|s| {
        s.system_dark = dark;
        repaint(s);
    });
}

fn cat_image(s: &State) -> slint::Image {
    let Some(pack) = themes::current_cat(&s.cats, &s.settings.cat) else { return slint::Image::default() };
    let today = jiff::Timestamp::now().to_zoned_datetime(jiff::tz::TimeZone::system()).date();
    // A "random" folder: the clock's nanoseconds are random enough to pick a cat.
    let random = |n: usize| jiff::Timestamp::now().subsec_nanosecond() as usize % n.max(1);
    match pack.image(today, random) {
        CatImage::BuiltIn(name) => CATS.iter().find(|(n, _)| *n == name).map(|(_, png)| decode_png(png)).unwrap_or_default(),
        CatImage::File(path) => slint::Image::load_from_path(&path).unwrap_or_default(),
        CatImage::None => slint::Image::default(),
    }
}

fn decode_png(png: &[u8]) -> slint::Image {
    let Ok(img) = image::load_from_memory_with_format(png, image::ImageFormat::Png) else { return slint::Image::default() };
    let rgba = img.into_rgba8();
    let buffer = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(rgba.as_raw(), rgba.width(), rgba.height());
    slint::Image::from_rgba8(buffer)
}

fn strings(items: impl Iterator<Item = String>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(items.map(SharedString::from).collect::<Vec<_>>()))
}

/// What a theme cannot do here, after its tooltip.
fn theme_note(theme: &themes::Theme) -> String {
    let mut note = vec![theme.tooltip.clone()];
    if let Some(warning) = &theme.warning {
        note.push(format!("Couldn't read theme json: {warning}"));
    }
    if theme.kind == ThemeKind::Stylesheet || (theme.stylesheet && theme.kind == ThemeKind::Json) {
        note.push("Its Qt stylesheet (QSS) cannot be applied; only its colours are used.".into());
    }
    if theme.kind == ThemeKind::Json && !theme.widgets.is_empty() && !theme.widgets.eq_ignore_ascii_case("fusion") {
        note.push(format!("The Qt widget style \"{}\" is not available.", theme.widgets));
    }
    note.retain(|n| !n.is_empty());
    note.join("\n")
}

/// Shows the state in the page and in the main window.
fn show(ui: &MainWindow, s: &State, warnings: &[String]) {
    let a = ui.global::<AppearanceState>();
    a.set_themes(strings(s.themes.iter().map(|t| t.name.clone())));
    let theme = themes::current(&s.themes, &s.settings.theme);
    a.set_theme(s.themes.iter().position(|t| t.id == theme.id).map_or(-1, |i| i as i32));
    a.set_theme_note(theme_note(&theme).into());
    a.set_icon_themes(strings(s.icons.iter().map(|t| t.name.clone())));
    a.set_icon_theme(s.icons.iter().position(|t| t.id == s.settings.icon_theme).map_or(-1, |i| i as i32));
    a.set_cats(strings(s.cats.iter().map(|c| c.name.clone())));
    let cat = themes::current_cat(&s.cats, &s.settings.cat).map(|c| c.id.clone()).unwrap_or_default();
    a.set_cat(s.cats.iter().position(|c| c.id == cat).map_or(-1, |i| i as i32));
    a.set_cat_enabled(s.settings.cat_enabled);
    a.set_cat_shown(s.settings.cat_shown);
    a.set_cat_opacity(s.settings.cat_opacity as f32);
    a.set_cat_fit(CatFit::ALL.iter().position(|f| *f == s.settings.cat_fit).unwrap_or(0) as i32);
    a.set_cat_image(cat_image(s));
    a.set_status_bar(s.settings.status_bar);
    ui.set_menu_bar_setting(s.settings.menu_bar);
    a.set_message(warnings.join("\n").into());
}

/// `ThemeManager::refresh` with the settings read again.
fn load(data: &Path, s: &mut State) -> Vec<String> {
    s.themes = themes::themes(data);
    s.icons = themes::icon_themes(data);
    let (cats, mut warnings) = themes::cat_packs(data);
    s.cats = cats;
    match themes::load(Some(data)) {
        Ok(settings) => s.settings = settings,
        Err(e) => warnings.push(format!("{e:#}")),
    }
    warnings
}

pub fn setup(ui: &MainWindow, data: &Path) {
    let mut state = State {
        data: data.to_owned(),
        themes: Vec::new(),
        icons: Vec::new(),
        cats: Vec::new(),
        settings: Appearance {
            theme: String::new(),
            icon_theme: String::new(),
            cat: String::new(),
            cat_enabled: true,
            cat_shown: false,
            cat_opacity: 100,
            cat_fit: CatFit::Fit,
            menu_bar: false,
            status_bar: true,
        },
        system_dark: false,
        look: None,
        windows: Vec::new(),
    };
    let warnings = load(data, &mut state);
    show(ui, &state, &warnings);
    STATE.with(|s| *s.borrow_mut() = Some(state));
    follow(ui);
    ui.global::<AboutState>().set_version(env!("CARGO_PKG_VERSION").into());
    // MainWindow::on_actionCloseWindow_triggered: the main window closes, and the launcher with it.
    let weak = ui.as_weak();
    ui.on_close_window(move || {
        if let Some(ui) = weak.upgrade() {
            let _ = ui.hide();
        }
        let _ = slint::quit_event_loop();
    });

    let weak = ui.as_weak();
    let a = ui.global::<AppearanceState>();
    a.on_open(move || {
        let Some(ui) = weak.upgrade() else { return };
        // AppearanceWidget::loadThemeSettings refreshes the theme manager.
        with(|s| {
            let warnings = load(&s.data.clone(), s);
            show(&ui, s, &warnings);
            repaint(s);
        });
        ui.global::<AppearanceState>().set_shown(true);
    });

    let weak = ui.as_weak();
    a.on_reload(move || {
        let Some(ui) = weak.upgrade() else { return };
        with(|s| {
            let warnings = load(&s.data.clone(), s);
            show(&ui, s, &warnings);
            repaint(s);
        });
    });

    let weak = ui.as_weak();
    a.on_open_folder(move |which| {
        let Some(ui) = weak.upgrade() else { return };
        let folder = match which {
            0 => Folder::WidgetThemes,
            1 => Folder::IconThemes,
            _ => Folder::CatPacks,
        };
        let data = with(|s| s.data.clone()).unwrap_or_default();
        let result = rl_engine::folders::prepare(Some(&data), folder).and_then(|p| crate::mods::open_folder(&p).map_err(Into::into));
        if let Err(e) = result {
            ui.global::<AppearanceState>().set_message(format!("{e:#}").into());
        }
    });

    let weak = ui.as_weak();
    a.on_changed(move |field| {
        let Some(ui) = weak.upgrade() else { return };
        let a = ui.global::<AppearanceState>();
        let result = with(|s| {
            let pick = |i: i32| usize::try_from(i).ok();
            let change = match field {
                AppearanceField::Theme => Change::Theme(pick(a.get_theme()).and_then(|i| s.themes.get(i)).map(|t| t.id.clone()).unwrap_or_default()),
                AppearanceField::IconTheme => Change::IconTheme(pick(a.get_icon_theme()).and_then(|i| s.icons.get(i)).map(|t| t.id.clone()).unwrap_or_default()),
                AppearanceField::Cat => Change::Cat(pick(a.get_cat()).and_then(|i| s.cats.get(i)).map(|c| c.id.clone()).unwrap_or_default()),
                AppearanceField::CatEnabled => Change::CatEnabled(a.get_cat_enabled()),
                AppearanceField::CatShown => Change::CatShown(a.get_cat_shown() && s.settings.cat_enabled),
                AppearanceField::CatOpacity => Change::CatOpacity(a.get_cat_opacity().round() as i64),
                AppearanceField::CatFit => Change::CatFit(pick(a.get_cat_fit()).and_then(|i| CatFit::ALL.get(i).copied()).unwrap_or(CatFit::Fit)),
                AppearanceField::StatusBar => Change::StatusBar(a.get_status_bar()),
            };
            let saved = themes::set(Some(&s.data), change);
            if let Ok(settings) = themes::load(Some(&s.data)) {
                s.settings = settings;
            }
            show(&ui, s, &[]);
            repaint(s);
            saved
        });
        if let Some(Err(e)) = result {
            ui.global::<AppearanceState>().set_message(format!("Not saved: {e:#}").into());
        }
    });
}

/// The launcher settings were saved: `MenuBarInsteadOfToolBar` may have changed
/// (`MainWindow::updateMainToolBar`).
pub fn settings_saved(ui: &MainWindow) {
    with(|s| {
        if let Ok(settings) = themes::load(Some(&s.data)) {
            s.settings = settings;
        }
        show(ui, s, &[]);
    });
}

/// The System theme follows the system's light or dark preference, as winit
/// reports it once the window exists and whenever it changes.
pub fn watch_system(ui: &MainWindow) {
    use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
    ui.window().on_winit_window_event(|_, event| {
        if let winit::event::WindowEvent::ThemeChanged(theme) = event {
            set_system_dark(*theme == winit::window::Theme::Dark);
        }
        EventResult::Propagate
    });
    let weak = ui.as_weak();
    let _ = slint::spawn_local(async move {
        let Some(ui) = weak.upgrade() else { return };
        if let Ok(window) = ui.window().winit_window().await {
            set_system_dark(window.theme() == Some(winit::window::Theme::Dark));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_built_in_cat_has_its_seasons() {
        for (id, _) in themes::BUILT_IN_CATS {
            for suffix in ["", "-xmas", "-spooky", "-bday"] {
                let name = format!("{id}{suffix}");
                let png = CATS.iter().find(|(n, _)| *n == name).map(|(_, png)| *png);
                let img = image::load_from_memory_with_format(png.unwrap_or_else(|| panic!("{name}")), image::ImageFormat::Png).unwrap();
                assert!(img.width() > 0, "{name}");
            }
        }
    }

    #[test]
    fn looks_follow_the_palette() {
        let dark = Look::new(&Palette::DARK, &themes::LogColors::defaults(&Palette::DARK));
        assert!(dark.dark);
        assert_eq!(dark.highlight, Palette::DARK.highlight);
        let bright = Look::new(&Palette::BRIGHT, &themes::LogColors::defaults(&Palette::BRIGHT));
        assert!(!bright.dark);
        // Prism's default log colours on a light base: Qt's named colours
        assert_eq!(bright.log[LogLevel::Error as usize], Color::rgb(255, 0, 0));
        assert_eq!(bright.log[LogLevel::Message as usize], Palette::BRIGHT.text);
    }
}
