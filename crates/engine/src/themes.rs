//! Themes, icon themes and cat packs: port of `ui/themes/{ThemeManager,ITheme,
//! SystemTheme,DarkTheme,BrightTheme,CustomTheme,IconTheme,CatPack}.cpp` and the
//! settings of `ui/widgets/AppearanceWidget.cpp` (`ApplicationTheme`,
//! `IconTheme`, `BackgroundCat`, `EnableCat`, `TheCat`, `CatOpacity`, `CatFit`).
//!
//! A theme is a Qt palette here: the GUI (Slint) paints its own surfaces with
//! it and picks the light or dark style of its widgets from the window colour.
//! Qt widget styles (`widgets`) and stylesheets (QSS) cannot be applied (D-041).

use std::path::{Path, PathBuf};

use anyhow::Result;
use jiff::civil::Date;
use serde_json::{Map, Value};

/// An RGBA colour, as `QColor` holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Color {
        Color { r, g, b, a: 255 }
    }

    const fn hex(v: u32) -> Color {
        Color::rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
    }

    /// `QColor(QString)`: `#RGB`, `#RRGGBB`, `#AARRGGBB`, `#RRRGGGBBB`,
    /// `#RRRRGGGGBBBB`, an SVG colour name or `transparent`; `None` = invalid.
    pub fn parse(text: &str) -> Option<Color> {
        let text = text.trim();
        if let Some(hex) = text.strip_prefix('#') {
            if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            let part = |i: usize, n: usize| u32::from_str_radix(&hex[i * n..(i + 1) * n], 16).ok();
            // Each component scaled to 8 bits, as QColor::setRgb64/setRgb do.
            let scale = |v: u32, n: usize| -> u8 {
                match n {
                    1 => (v * 17) as u8,
                    2 => v as u8,
                    3 => (v >> 4) as u8,
                    _ => (v >> 8) as u8,
                }
            };
            return match hex.len() {
                3 | 6 | 9 | 12 => {
                    let n = hex.len() / 3;
                    Some(Color::rgb(scale(part(0, n)?, n), scale(part(1, n)?, n), scale(part(2, n)?, n)))
                }
                8 => Some(Color { a: part(0, 2)? as u8, r: part(1, 2)? as u8, g: part(2, 2)? as u8, b: part(3, 2)? as u8 }),
                _ => None,
            };
        }
        let name = text.to_ascii_lowercase().replace(' ', "");
        if name == "transparent" {
            return Some(Color { r: 0, g: 0, b: 0, a: 0 });
        }
        SVG_COLORS.iter().find(|(n, _)| *n == name).map(|(_, v)| Color::hex(*v))
    }

    /// `Rainbow::mix`: per component, alpha included.
    pub fn mix(self, other: Color, bias: f64) -> Color {
        if bias <= 0.0 || bias.is_nan() {
            return self;
        }
        if bias >= 1.0 {
            return other;
        }
        let m = |a: u8, b: u8| (a as f64 + (b as f64 - a as f64) * bias).round() as u8;
        Color { r: m(self.r, other.r), g: m(self.g, other.g), b: m(self.b, other.b), a: m(self.a, other.a) }
    }

    /// `Rainbow::luma` (KHCY, Rec. 709 with gamma 2.2).
    pub fn luma(self) -> f64 {
        let g = |v: u8| (v as f64 / 255.0).powf(2.2);
        0.2126 * g(self.r) + 0.7152 * g(self.g) + 0.0722 * g(self.b)
    }

    /// `#rrggbb` (or `#rrggbbaa` when not opaque).
    pub fn to_hex(self) -> String {
        if self.a == 255 {
            format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
        } else {
            format!("#{:02x}{:02x}{:02x}{:02x}", self.r, self.g, self.b, self.a)
        }
    }
}

/// The `QPalette` roles a theme sets (the active group).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub window: Color,
    pub window_text: Color,
    pub base: Color,
    pub alternate_base: Color,
    pub tooltip_base: Color,
    pub tooltip_text: Color,
    pub text: Color,
    pub button: Color,
    pub button_text: Color,
    pub bright_text: Color,
    pub link: Color,
    pub highlight: Color,
    pub highlighted_text: Color,
}

impl Palette {
    /// `DarkTheme::colorScheme`.
    pub const DARK: Palette = Palette {
        window: Color::rgb(49, 49, 49),
        window_text: Color::rgb(255, 255, 255),
        base: Color::rgb(34, 34, 34),
        alternate_base: Color::rgb(42, 42, 42),
        tooltip_base: Color::rgb(255, 255, 255),
        tooltip_text: Color::rgb(255, 255, 255),
        text: Color::rgb(255, 255, 255),
        button: Color::rgb(48, 48, 48),
        button_text: Color::rgb(255, 255, 255),
        bright_text: Color::rgb(255, 0, 0),
        link: Color::rgb(47, 163, 198),
        highlight: Color::rgb(150, 219, 89),
        highlighted_text: Color::rgb(0, 0, 0),
    };

    /// `BrightTheme::colorScheme`.
    pub const BRIGHT: Palette = Palette {
        window: Color::rgb(255, 255, 255),
        window_text: Color::rgb(17, 17, 17),
        base: Color::rgb(250, 250, 250),
        alternate_base: Color::rgb(240, 240, 240),
        tooltip_base: Color::rgb(17, 17, 17),
        tooltip_text: Color::rgb(255, 255, 255),
        text: Color::rgb(0, 0, 0),
        button: Color::rgb(249, 249, 249),
        button_text: Color::rgb(0, 0, 0),
        bright_text: Color::rgb(255, 0, 0),
        link: Color::rgb(37, 137, 164),
        highlight: Color::rgb(137, 207, 84),
        highlighted_text: Color::rgb(0, 0, 0),
    };

    /// Qt's own palette (`QPalette()`, the Fusion light colours), for the
    /// "System" theme when the system is light.
    pub const QT_LIGHT: Palette = Palette {
        window: Color::rgb(239, 239, 239),
        window_text: Color::rgb(0, 0, 0),
        base: Color::rgb(255, 255, 255),
        alternate_base: Color::rgb(247, 247, 247),
        tooltip_base: Color::rgb(255, 255, 220),
        tooltip_text: Color::rgb(0, 0, 0),
        text: Color::rgb(0, 0, 0),
        button: Color::rgb(239, 239, 239),
        button_text: Color::rgb(0, 0, 0),
        bright_text: Color::rgb(255, 255, 255),
        link: Color::rgb(0, 0, 255),
        highlight: Color::rgb(48, 140, 198),
        highlighted_text: Color::rgb(255, 255, 255),
    };

    /// Qt 6's dark Fusion palette, for the "System" theme when the system is dark.
    pub const QT_DARK: Palette = Palette {
        window: Color::rgb(50, 50, 50),
        window_text: Color::rgb(255, 255, 255),
        base: Color::rgb(30, 30, 30),
        alternate_base: Color::rgb(45, 45, 45),
        tooltip_base: Color::rgb(255, 255, 220),
        tooltip_text: Color::rgb(0, 0, 0),
        text: Color::rgb(255, 255, 255),
        button: Color::rgb(60, 60, 60),
        button_text: Color::rgb(255, 255, 255),
        bright_text: Color::rgb(255, 255, 255),
        link: Color::rgb(48, 140, 198),
        highlight: Color::rgb(48, 140, 198),
        highlighted_text: Color::rgb(255, 255, 255),
    };

    /// Dark text on a light window or the other way round.
    pub fn is_dark(&self) -> bool {
        self.window.luma() < self.window_text.luma()
    }

    fn set(&mut self, role: &str, color: Color) {
        let slot = match role {
            "Window" => &mut self.window,
            "WindowText" => &mut self.window_text,
            "Base" => &mut self.base,
            "AlternateBase" => &mut self.alternate_base,
            "ToolTipBase" => &mut self.tooltip_base,
            "ToolTipText" => &mut self.tooltip_text,
            "Text" => &mut self.text,
            "Button" => &mut self.button,
            "ButtonText" => &mut self.button_text,
            "BrightText" => &mut self.bright_text,
            "Link" => &mut self.link,
            "Highlight" => &mut self.highlight,
            "HighlightedText" => &mut self.highlighted_text,
            _ => return,
        };
        *slot = color;
    }
}

/// The roles `CustomTheme::read` reads from `colors`, in its order.
const PALETTE_ROLES: [&str; 13] = [
    "Window", "WindowText", "Base", "AlternateBase", "ToolTipBase", "ToolTipText", "Text", "Button", "ButtonText", "BrightText", "Link",
    "Highlight", "HighlightedText",
];

/// `MessageLevel` values that have log colours (`LogColors`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Message,
    Launcher,
    Debug,
    Warning,
    Error,
    Fatal,
}

impl LogLevel {
    pub const ALL: [LogLevel; 6] = [LogLevel::Message, LogLevel::Launcher, LogLevel::Debug, LogLevel::Warning, LogLevel::Error, LogLevel::Fatal];

    fn key(self) -> &'static str {
        match self {
            LogLevel::Message => "Message",
            LogLevel::Launcher => "Launcher",
            LogLevel::Debug => "Debug",
            LogLevel::Warning => "Warning",
            LogLevel::Error => "Error",
            LogLevel::Fatal => "Fatal",
        }
    }
}

/// `LogColors`: per level, a foreground and a background; `None` = the text colour / none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LogColors {
    pub foreground: [Option<Color>; 6],
    pub background: [Option<Color>; 6],
}

impl LogColors {
    pub fn foreground(&self, level: LogLevel) -> Option<Color> {
        self.foreground[level as usize]
    }

    pub fn background(&self, level: LogLevel) -> Option<Color> {
        self.background[level as usize]
    }

    /// `ITheme::defaultLogColors`. On a dark base Prism tints the colours
    /// towards the text with `Rainbow::tint` (a contrast search in HCY space);
    /// here they are mixed half-way with the text colour instead (D-041).
    pub fn defaults(palette: &Palette) -> LogColors {
        let (bg, fg) = (palette.base, palette.text);
        let blend = |color: Color| if fg.luma() > bg.luma() { color.mix(fg, 0.5) } else { color };
        let mut colors = LogColors::default();
        colors.background[LogLevel::Fatal as usize] = Some(Color::rgb(0, 0, 0));
        colors.foreground[LogLevel::Launcher as usize] = Some(blend(Color::hex(0x800080)));
        colors.foreground[LogLevel::Debug as usize] = Some(blend(Color::hex(0x008000)));
        colors.foreground[LogLevel::Warning as usize] = Some(blend(Color::hex(0xffa500)));
        colors.foreground[LogLevel::Error as usize] = Some(blend(Color::hex(0xff0000)));
        colors.foreground[LogLevel::Fatal as usize] = Some(blend(Color::hex(0xff0000)));
        colors
    }
}

/// What a theme is made of.
#[derive(Debug, Clone, PartialEq)]
pub enum ThemeKind {
    /// `SystemTheme` ("system"): the system's colours; `None` = the GUI decides
    /// from the system's light or dark preference.
    System,
    /// `DarkTheme` / `BrightTheme`.
    BuiltIn,
    /// `themes/<id>/theme.json` (`CustomTheme`, manifest).
    Json,
    /// `themes/<dir>/<file>.qss|.css` (`CustomTheme`, stylesheet only).
    Stylesheet,
}

/// One entry of `ThemeManager::getValidApplicationThemes`.
#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    pub id: String,
    pub name: String,
    pub tooltip: String,
    pub kind: ThemeKind,
    /// `None` for the system theme.
    pub palette: Option<Palette>,
    pub log_colors: Option<LogColors>,
    /// A stylesheet Prism would apply (`hasStyleSheet` with a non-empty sheet).
    pub stylesheet: bool,
    /// The Qt widget style asked for (`widgets`).
    pub widgets: String,
    /// Why the theme file could not be read, if it could not.
    pub warning: Option<String>,
}

impl Theme {
    fn system() -> Theme {
        // SystemTheme::name / tooltip for "system"
        Theme {
            id: "system".into(),
            name: "System".into(),
            tooltip: "Your current system theme".into(),
            kind: ThemeKind::System,
            palette: None,
            log_colors: None,
            stylesheet: false,
            widgets: String::new(),
            warning: None,
        }
    }

    fn built_in(id: &str, name: &str, palette: Palette, stylesheet: bool) -> Theme {
        Theme {
            id: id.into(),
            name: name.into(),
            tooltip: String::new(),
            kind: ThemeKind::BuiltIn,
            palette: Some(palette),
            log_colors: None,
            stylesheet,
            widgets: "Fusion".into(),
            warning: None,
        }
    }

    /// The colours to paint with; `system_dark` is the system's preference.
    pub fn palette_for(&self, system_dark: bool) -> Palette {
        self.palette.unwrap_or(if system_dark { Palette::QT_DARK } else { Palette::QT_LIGHT })
    }

    /// `ThemeManager::m_logColors` after `setApplicationTheme`.
    pub fn log_colors_for(&self, system_dark: bool) -> LogColors {
        self.log_colors.unwrap_or_else(|| LogColors::defaults(&self.palette_for(system_dark)))
    }
}

/// `CustomTheme::read`: `name` and `widgets` are required; `colors` are set
/// on the dark theme's palette; `logColors` replace the default log colours.
fn read_theme_json(path: &Path, theme: &mut Theme) -> Result<(), String> {
    let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let root: Map<String, Value> = match serde_json::from_slice(&data) {
        Ok(Value::Object(o)) => o,
        Ok(_) => return Err("Theme JSON file is not an object".into()),
        Err(e) => return Err(format!("Theme JSON file: {e}")),
    };
    let string = |key: &str, what: &str| root.get(key).and_then(Value::as_str).map(str::to_owned).ok_or_else(|| format!("{what} is missing or not a string"));
    theme.name = string("name", "Theme name")?;
    theme.widgets = string("widgets", "Qt widget theme")?;
    let color = |obj: &Map<String, Value>, key: &str| obj.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).and_then(Color::parse);
    let mut palette = theme.palette.unwrap_or(Palette::DARK);
    if let Some(colors) = root.get("colors") {
        let Value::Object(colors) = colors else { return Err("colors is not an object".into()) };
        for role in PALETTE_ROLES {
            if let Some(c) = color(colors, role) {
                palette.set(role, c);
            }
        }
    }
    theme.palette = Some(palette);
    if let Some(log) = root.get("logColors") {
        let Value::Object(log) = log else { return Err("logColors is not an object".into()) };
        // Unset levels stay empty: Prism starts from an empty LogColors here.
        let mut colors = LogColors::default();
        for level in LogLevel::ALL {
            colors.background[level as usize] = color(log, &format!("{}Highlight", level.key()));
            colors.foreground[level as usize] = color(log, level.key());
        }
        theme.log_colors = Some(colors);
    }
    let qss = root.get("qssFilePath").and_then(Value::as_str).unwrap_or("themeStyle.css");
    theme.stylesheet = path.parent().is_some_and(|dir| dir.join(qss).is_file());
    Ok(())
}

/// Folders inside `dir`, links followed, sorted by name.
fn folders(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    out.sort();
    out
}

/// Files inside `dir` whose extension is one of `exts` (lower case), sorted by name.
fn files(dir: &Path, exts: &[&str]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().and_then(|e| e.to_str()).is_some_and(|e| exts.contains(&e.to_ascii_lowercase().as_str())))
        .collect();
    out.sort();
    out
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// `QFileInfo::baseName`: the name up to the first dot.
fn base_name(path: &Path) -> String {
    let name = file_name(path);
    name.split('.').next().unwrap_or_default().to_owned()
}

/// `ThemeManager::initializeWidgets`, ordered by id as its `std::map`. The Qt
/// styles of `QStyleFactory::keys()` are not offered: they are Qt's.
pub fn themes(data: &Path) -> Vec<Theme> {
    let mut list = vec![
        Theme::system(),
        Theme::built_in("dark", "Dark", Palette::DARK, true),
        Theme::built_in("bright", "Bright", Palette::BRIGHT, false),
    ];
    let mut add = |theme: Theme| {
        // ThemeManager::addTheme: "not added to prevent id duplication"
        if !list.iter().any(|t| t.id == theme.id) {
            list.push(theme);
        }
    };
    let dir = data.join("themes");
    let _ = std::fs::create_dir_all(&dir);
    for folder in folders(&dir) {
        let manifest = folder.join("theme.json");
        if manifest.exists() {
            let mut theme = Theme {
                id: file_name(&folder),
                name: String::new(),
                tooltip: String::new(),
                kind: ThemeKind::Json,
                palette: Some(Palette::DARK),
                log_colors: None,
                stylesheet: false,
                widgets: String::new(),
                warning: None,
            };
            if let Err(e) = read_theme_json(&manifest, &mut theme) {
                // "Couldn't read theme json": the dark theme's colours and stylesheet.
                theme.palette = Some(Palette::DARK);
                theme.log_colors = None;
                theme.stylesheet = true;
                theme.warning = Some(e);
            }
            add(theme);
        } else {
            for sheet in files(&folder, &["qss", "css"]) {
                add(Theme {
                    id: file_name(&sheet),
                    name: base_name(&sheet),
                    tooltip: String::new(),
                    kind: ThemeKind::Stylesheet,
                    palette: Some(Palette::DARK),
                    log_colors: None,
                    stylesheet: true,
                    widgets: String::new(),
                    warning: None,
                });
            }
        }
    }
    // std::map<QString, …>: by id, UTF-16 code units (the same order as bytes for the BMP).
    list.sort_by(|a, b| a.id.encode_utf16().cmp(b.id.encode_utf16()));
    list
}

/// `IconTheme::load`: `index.theme` with a `Name` in `[Icon Theme]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconTheme {
    pub id: String,
    pub name: String,
}

/// `ThemeManager::s_builtinIcons` with the names of their `index.theme`.
const BUILT_IN_ICONS: [(&str, &str); 9] = [
    ("pe_colored", "Simple (Colored)"),
    ("pe_light", "Simple (White)"),
    ("pe_dark", "Simple (Black)"),
    ("pe_blue", "Simple (Blue)"),
    ("breeze_light", "Breeze (Black)"),
    ("breeze_dark", "Breeze (White)"),
    ("flat", "Material (Black)"),
    ("flat_white", "Material (White)"),
    ("multimc", "Legacy"),
];

/// `ThemeManager::initializeIcons`, ordered by id.
pub fn icon_themes(data: &Path) -> Vec<IconTheme> {
    let mut list: Vec<IconTheme> = BUILT_IN_ICONS.iter().map(|(id, name)| IconTheme { id: (*id).into(), name: (*name).into() }).collect();
    let dir = data.join("iconthemes");
    let _ = std::fs::create_dir_all(&dir);
    for folder in folders(&dir) {
        let Ok(text) = std::fs::read_to_string(folder.join("index.theme")) else { continue };
        let Some(name) = icon_theme_name(&text) else { continue };
        let id = file_name(&folder);
        if !list.iter().any(|t| t.id == id) {
            list.push(IconTheme { id, name });
        }
    }
    list.sort_by(|a, b| a.id.encode_utf16().cmp(b.id.encode_utf16()));
    list
}

/// `Name` of the `[Icon Theme]` group, read as `QSettings::IniFormat` reads a plain value.
fn icon_theme_name(text: &str) -> Option<String> {
    let mut in_group = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_group = line == "[Icon Theme]";
        } else if in_group && let Some((key, value)) = line.split_once('=') && key.trim() == "Name" {
            return Some(value.trim().trim_matches('"').to_owned());
        }
    }
    None
}

/// The image a cat pack shows today.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatImage {
    /// One of Prism's `:/backgrounds/<name>` images, e.g. `kitteh-xmas`.
    BuiltIn(String),
    File(PathBuf),
    /// A folder without images.
    None,
}

/// `PartialDate` of a `catpack.json` variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartialDate {
    pub month: i8,
    pub day: i8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variant {
    pub path: PathBuf,
    pub start: PartialDate,
    pub end: PartialDate,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatKind {
    /// `BasicCatPack`: a built-in cat with its seasonal variants.
    BuiltIn,
    /// `FileCatPack`: one image.
    File(PathBuf),
    /// `JsonCatPack`: `catpack.json`.
    Json { default: PathBuf, variants: Vec<Variant> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatPack {
    pub id: String,
    pub name: String,
    pub kind: CatKind,
}

/// The built-in cats of `ThemeManager::initializeCatPacks`.
pub const BUILT_IN_CATS: [(&str, &str); 4] = [
    ("kitteh", "Background Cat (from MultiMC)"),
    ("rory", "Rory ID 11 (drawn by Ashtaka)"),
    ("rory-flat", "Rory ID 11 (flat edition, drawn by Ashtaka)"),
    ("teawie", "Teawie (drawn by SympathyTea)"),
];

/// The image formats `QImageReader::supportedImageFormats` lists in a usual Qt 6 build.
pub const IMAGE_FORMATS: [&str; 21] = [
    "bmp", "cur", "gif", "icns", "ico", "jfif", "jpeg", "jpg", "pbm", "pgm", "png", "ppm", "svg", "svgz", "tga", "tif", "tiff", "wbmp", "webp", "xbm",
    "xpm",
];

/// `QDate(year, month, day)` with the day clamped to the month (`ensureDay`).
fn ensure_day(year: i16, month: i8, day: i8) -> Date {
    let first = Date::new(year, month, 1).unwrap_or_default();
    Date::new(year, month, day.min(first.days_in_month())).unwrap_or(first)
}

impl CatPack {
    /// `CatPack::path` for the day `now`; `random` picks in a "random" folder.
    pub fn image(&self, now: Date, random: impl FnOnce(usize) -> usize) -> CatImage {
        match &self.kind {
            CatKind::BuiltIn => {
                // BasicCatPack::path: within 4 days of Christmas or Halloween, 12 of November 1st.
                let days = |month, day| (now - Date::new(now.year(), month, day).unwrap_or(now)).get_days().abs();
                let suffix = if days(12, 25) <= 4 {
                    "-xmas"
                } else if days(10, 31) <= 4 {
                    "-spooky"
                } else if days(11, 1) <= 12 {
                    "-bday"
                } else {
                    ""
                };
                CatImage::BuiltIn(format!("{}{suffix}", self.id))
            }
            CatKind::File(path) => CatImage::File(path.clone()),
            CatKind::Json { default, variants } => {
                for v in variants {
                    let mut start = ensure_day(now.year(), v.start.month, v.start.day);
                    let mut end = ensure_day(now.year(), v.end.month, v.end.day);
                    if start > end {
                        // it spans over the new year
                        if end < now {
                            end = end.checked_add(jiff::Span::new().years(1)).unwrap_or(end);
                        } else {
                            start = start.checked_sub(jiff::Span::new().years(1)).unwrap_or(start);
                        }
                    }
                    if start <= now && now <= end {
                        return CatImage::File(v.path.clone());
                    }
                }
                if !default.is_dir() {
                    return CatImage::File(default.clone());
                }
                let images = files(default, &IMAGE_FORMATS);
                if images.is_empty() {
                    return CatImage::None;
                }
                let mut index = (now.day_of_year() as usize - 1) % images.len();
                if file_name(default).eq_ignore_ascii_case("random") {
                    index = random(images.len()) % images.len();
                }
                CatImage::File(images[index].clone())
            }
        }
    }
}

/// `partialDate`: month and day clamped to 1..=12 and 1..=31, 1 when missing.
fn partial_date(date: &Map<String, Value>) -> PartialDate {
    let get = |key: &str, max: i64| date.get(key).and_then(Value::as_f64).map(|v| v as i64).unwrap_or(1).clamp(1, max) as i8;
    PartialDate { month: get("month", 12), day: get("day", 31) }
}

/// `JsonCatPack::create`: `name` and `default` required, each variant with
/// `path`, `startTime` and `endTime`.
pub fn read_cat_pack(manifest: &Path) -> Result<CatPack, String> {
    let dir = manifest.parent().unwrap_or(Path::new("."));
    let data = std::fs::read(manifest).map_err(|e| format!("{}: {e}", manifest.display()))?;
    let root: Map<String, Value> = match serde_json::from_slice(&data) {
        Ok(Value::Object(o)) => o,
        Ok(_) => return Err("CatPack JSON file is not an object".into()),
        Err(e) => return Err(format!("CatPack JSON file: {e}")),
    };
    let string = |obj: &Map<String, Value>, key: &str, what: &str| obj.get(key).and_then(Value::as_str).map(str::to_owned).ok_or_else(|| format!("{what} is missing or not a string"));
    let name = string(&root, "name", "Catpack name")?;
    let default = dir.join(string(&root, "default", "Default Cat")?);
    let mut variants = Vec::new();
    for v in root.get("variants").and_then(Value::as_array).into_iter().flatten() {
        let empty = Map::new();
        let v = v.as_object().unwrap_or(&empty);
        let path = dir.join(string(v, "path", "Variant path")?);
        let object = |key: &str, what: &str| v.get(key).and_then(Value::as_object).ok_or_else(|| format!("{what} is missing or not an object"));
        let start = partial_date(object("startTime", "Variant startTime")?);
        let end = partial_date(object("endTime", "Variant endTime")?);
        variants.push(Variant { path, start, end });
    }
    Ok(CatPack { id: file_name(dir), name, kind: CatKind::Json { default, variants } })
}

/// `ThemeManager::initializeCatPacks`, ordered by id: the built-in cats, the
/// images in `catpacks/`, then each folder's `catpack.json` or its images.
/// Packs whose `catpack.json` cannot be read are returned as warnings.
pub fn cat_packs(data: &Path) -> (Vec<CatPack>, Vec<String>) {
    let mut list: Vec<CatPack> = BUILT_IN_CATS.iter().map(|(id, name)| CatPack { id: (*id).into(), name: (*name).into(), kind: CatKind::BuiltIn }).collect();
    let mut warnings = Vec::new();
    let mut add = |pack: CatPack| {
        if !list.iter().any(|p| p.id == pack.id) {
            list.push(pack);
        }
    };
    let dir = data.join("catpacks");
    let _ = std::fs::create_dir_all(&dir);
    let images = |dir: &Path| -> Vec<CatPack> {
        files(dir, &IMAGE_FORMATS).into_iter().map(|path| CatPack { id: base_name(&path), name: base_name(&path), kind: CatKind::File(path) }).collect()
    };
    images(&dir).into_iter().for_each(&mut add);
    for folder in folders(&dir) {
        let manifest = folder.join("catpack.json");
        if manifest.is_file() {
            match read_cat_pack(&manifest) {
                Ok(pack) => add(pack),
                Err(e) => warnings.push(format!("Couldn't load catpack json: {e}")),
            }
        } else {
            images(&folder).into_iter().for_each(&mut add);
        }
    }
    list.sort_by(|a, b| a.id.encode_utf16().cmp(b.id.encode_utf16()));
    (list, warnings)
}

/// `CatFit`, with Prism's spelling of "strech".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatFit {
    /// Never larger than the image, aspect kept.
    Fit,
    /// As large as the view, aspect kept.
    Fill,
    /// The whole view, aspect ignored.
    Stretch,
}

impl CatFit {
    pub const ALL: [CatFit; 3] = [CatFit::Fit, CatFit::Fill, CatFit::Stretch];

    /// `AppearanceWidget::applySettings` / `CatPainter::paint`: anything else stretches.
    pub fn from_setting(value: &str) -> CatFit {
        match value {
            "fit" => CatFit::Fit,
            "fill" => CatFit::Fill,
            _ => CatFit::Stretch,
        }
    }

    pub fn setting(self) -> &'static str {
        match self {
            CatFit::Fit => "fit",
            CatFit::Fill => "fill",
            CatFit::Stretch => "strech",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            CatFit::Fit => "Fit",
            CatFit::Fill => "Fill",
            CatFit::Stretch => "Stretch",
        }
    }

    /// `CatPainter::paint`: the size of an image of `image` pixels in a view of
    /// `view` pixels (drawn at the bottom right corner).
    pub fn size(self, image: (f64, f64), view: (f64, f64)) -> (f64, f64) {
        let (iw, ih) = image;
        if iw <= 0.0 || ih <= 0.0 {
            return (0.0, 0.0);
        }
        let (mut w, mut h) = view;
        match self {
            CatFit::Stretch => return (w, h),
            CatFit::Fill => {}
            CatFit::Fit => {
                w = w.min(iw);
                h = h.min(ih);
            }
        }
        // QSize::scaled(…, Qt::KeepAspectRatio)
        let scale = (w / iw).min(h / ih);
        ((iw * scale).round(), (ih * scale).round())
    }
}

/// The settings of the Appearance page and of the cat.
#[derive(Debug, Clone, PartialEq)]
pub struct Appearance {
    /// `ApplicationTheme`; empty = the system theme.
    pub theme: String,
    pub icon_theme: String,
    pub cat: String,
    /// `EnableCat`: the cat can be shown ("Meow" is offered).
    pub cat_enabled: bool,
    /// `TheCat`: the cat is shown.
    pub cat_shown: bool,
    /// `CatOpacity`, 0..=100.
    pub cat_opacity: i64,
    pub cat_fit: CatFit,
    pub menu_bar: bool,
    pub status_bar: bool,
}

pub fn load(dir: Option<&Path>) -> Result<Appearance> {
    let data = crate::open_data(dir)?;
    let get = |id: &str| data.global.get(id);
    Ok(Appearance {
        theme: get("ApplicationTheme")?.to_qstring(),
        icon_theme: get("IconTheme")?.to_qstring(),
        cat: get("BackgroundCat")?.to_qstring(),
        cat_enabled: get("EnableCat")?.to_bool(),
        // MainWindow::updateCatState: no cat while it is disabled.
        cat_shown: get("TheCat")?.to_bool() && get("EnableCat")?.to_bool(),
        cat_opacity: get("CatOpacity")?.to_int().clamp(0, 100),
        cat_fit: CatFit::from_setting(&get("CatFit")?.to_qstring()),
        menu_bar: get("MenuBarInsteadOfToolBar")?.to_bool(),
        status_bar: get("StatusBarVisible")?.to_bool(),
    })
}

/// A setting of the page.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    Theme(String),
    IconTheme(String),
    Cat(String),
    /// `EnableCat`; turning it off also hides the cat (`TheCat`).
    CatEnabled(bool),
    CatShown(bool),
    CatOpacity(i64),
    CatFit(CatFit),
    StatusBar(bool),
}

pub fn set(dir: Option<&Path>, change: Change) -> Result<()> {
    let mut data = crate::open_data(dir)?;
    let g = &mut data.global;
    match change {
        Change::Theme(id) => g.set("ApplicationTheme", id)?,
        Change::IconTheme(id) => g.set("IconTheme", id)?,
        Change::Cat(id) => g.set("BackgroundCat", id)?,
        Change::CatEnabled(on) => {
            g.set("EnableCat", on)?;
            if !on {
                g.set("TheCat", false)?;
            }
        }
        Change::CatShown(on) => g.set("TheCat", on)?,
        Change::CatOpacity(v) => g.set("CatOpacity", v.clamp(0, 100))?,
        Change::CatFit(fit) => g.set("CatFit", fit.setting())?,
        Change::StatusBar(on) => g.set("StatusBarVisible", on)?,
    }
    Ok(())
}

/// `ThemeManager::applyCurrentlySelectedTheme`: the theme of `ApplicationTheme`;
/// empty means the system theme (Prism's default style); an unknown id too
/// (Prism keeps the current theme: at start, the system one).
pub fn current(themes: &[Theme], id: &str) -> Theme {
    themes.iter().find(|t| t.id == id).cloned().unwrap_or_else(Theme::system)
}

/// `getCatPack`: the chosen pack, or the first one when it does not exist.
pub fn current_cat<'a>(packs: &'a [CatPack], id: &str) -> Option<&'a CatPack> {
    packs.iter().find(|p| p.id == id).or_else(|| packs.first())
}

/// QColor's SVG colour names.
const SVG_COLORS: [(&str, u32); 147] = [
    ("aliceblue", 0xf0f8ff), ("antiquewhite", 0xfaebd7), ("aqua", 0x00ffff), ("aquamarine", 0x7fffd4), ("azure", 0xf0ffff),
    ("beige", 0xf5f5dc), ("bisque", 0xffe4c4), ("black", 0x000000), ("blanchedalmond", 0xffebcd), ("blue", 0x0000ff),
    ("blueviolet", 0x8a2be2), ("brown", 0xa52a2a), ("burlywood", 0xdeb887), ("cadetblue", 0x5f9ea0), ("chartreuse", 0x7fff00),
    ("chocolate", 0xd2691e), ("coral", 0xff7f50), ("cornflowerblue", 0x6495ed), ("cornsilk", 0xfff8dc), ("crimson", 0xdc143c),
    ("cyan", 0x00ffff), ("darkblue", 0x00008b), ("darkcyan", 0x008b8b), ("darkgoldenrod", 0xb8860b), ("darkgray", 0xa9a9a9),
    ("darkgreen", 0x006400), ("darkgrey", 0xa9a9a9), ("darkkhaki", 0xbdb76b), ("darkmagenta", 0x8b008b), ("darkolivegreen", 0x556b2f),
    ("darkorange", 0xff8c00), ("darkorchid", 0x9932cc), ("darkred", 0x8b0000), ("darksalmon", 0xe9967a), ("darkseagreen", 0x8fbc8f),
    ("darkslateblue", 0x483d8b), ("darkslategray", 0x2f4f4f), ("darkslategrey", 0x2f4f4f), ("darkturquoise", 0x00ced1), ("darkviolet", 0x9400d3),
    ("deeppink", 0xff1493), ("deepskyblue", 0x00bfff), ("dimgray", 0x696969), ("dimgrey", 0x696969), ("dodgerblue", 0x1e90ff),
    ("firebrick", 0xb22222), ("floralwhite", 0xfffaf0), ("forestgreen", 0x228b22), ("fuchsia", 0xff00ff), ("gainsboro", 0xdcdcdc),
    ("ghostwhite", 0xf8f8ff), ("gold", 0xffd700), ("goldenrod", 0xdaa520), ("gray", 0x808080), ("grey", 0x808080),
    ("green", 0x008000), ("greenyellow", 0xadff2f), ("honeydew", 0xf0fff0), ("hotpink", 0xff69b4), ("indianred", 0xcd5c5c),
    ("indigo", 0x4b0082), ("ivory", 0xfffff0), ("khaki", 0xf0e68c), ("lavender", 0xe6e6fa), ("lavenderblush", 0xfff0f5),
    ("lawngreen", 0x7cfc00), ("lemonchiffon", 0xfffacd), ("lightblue", 0xadd8e6), ("lightcoral", 0xf08080), ("lightcyan", 0xe0ffff),
    ("lightgoldenrodyellow", 0xfafad2), ("lightgray", 0xd3d3d3), ("lightgreen", 0x90ee90), ("lightgrey", 0xd3d3d3), ("lightpink", 0xffb6c1),
    ("lightsalmon", 0xffa07a), ("lightseagreen", 0x20b2aa), ("lightskyblue", 0x87cefa), ("lightslategray", 0x778899), ("lightslategrey", 0x778899),
    ("lightsteelblue", 0xb0c4de), ("lightyellow", 0xffffe0), ("lime", 0x00ff00), ("limegreen", 0x32cd32), ("linen", 0xfaf0e6),
    ("magenta", 0xff00ff), ("maroon", 0x800000), ("mediumaquamarine", 0x66cdaa), ("mediumblue", 0x0000cd), ("mediumorchid", 0xba55d3),
    ("mediumpurple", 0x9370db), ("mediumseagreen", 0x3cb371), ("mediumslateblue", 0x7b68ee), ("mediumspringgreen", 0x00fa9a), ("mediumturquoise", 0x48d1cc),
    ("mediumvioletred", 0xc71585), ("midnightblue", 0x191970), ("mintcream", 0xf5fffa), ("mistyrose", 0xffe4e1), ("moccasin", 0xffe4b5),
    ("navajowhite", 0xffdead), ("navy", 0x000080), ("oldlace", 0xfdf5e6), ("olive", 0x808000), ("olivedrab", 0x6b8e23),
    ("orange", 0xffa500), ("orangered", 0xff4500), ("orchid", 0xda70d6), ("palegoldenrod", 0xeee8aa), ("palegreen", 0x98fb98),
    ("paleturquoise", 0xafeeee), ("palevioletred", 0xdb7093), ("papayawhip", 0xffefd5), ("peachpuff", 0xffdab9), ("peru", 0xcd853f),
    ("pink", 0xffc0cb), ("plum", 0xdda0dd), ("powderblue", 0xb0e0e6), ("purple", 0x800080), ("red", 0xff0000),
    ("rosybrown", 0xbc8f8f), ("royalblue", 0x4169e1), ("saddlebrown", 0x8b4513), ("salmon", 0xfa8072), ("sandybrown", 0xf4a460),
    ("seagreen", 0x2e8b57), ("seashell", 0xfff5ee), ("sienna", 0xa0522d), ("silver", 0xc0c0c0), ("skyblue", 0x87ceeb),
    ("slateblue", 0x6a5acd), ("slategray", 0x708090), ("slategrey", 0x708090), ("snow", 0xfffafa), ("springgreen", 0x00ff7f),
    ("steelblue", 0x4682b4), ("tan", 0xd2b48c), ("teal", 0x008080), ("thistle", 0xd8bfd8), ("tomato", 0xff6347),
    ("turquoise", 0x40e0d0), ("violet", 0xee82ee), ("wheat", 0xf5deb3), ("white", 0xffffff), ("whitesmoke", 0xf5f5f5),
    ("yellow", 0xffff00), ("yellowgreen", 0x9acd32),
];

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    fn fixtures() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/prism-src/CatPacks")
    }

    /// Prism's `tests/CatPack_test.cpp` on its `testdata/CatPacks/index.json`.
    #[test]
    fn json_cat_pack_like_prism() {
        let manifest = fixtures().join("index.json");
        let pack = read_cat_pack(&manifest).unwrap();
        assert_eq!(pack.name, "My Cute Cat");
        let dir = fixtures();
        let at = |y, m, d| pack.image(date(y, m, d), |_| 0);
        let file = |name: &str| CatImage::File(dir.join(name));
        assert_eq!(at(2023, 4, 12), file("oneDay.png"));
        assert_eq!(at(2023, 4, 11), file("maxwell.png"));
        assert_eq!(at(2023, 4, 13), file("maxwell.png"));
        assert_eq!(at(2023, 12, 21), file("christmas.png"));
        assert_eq!(at(2023, 12, 28), file("christmas.png"));
        assert_eq!(at(2023, 12, 29), file("newyear.png"));
        assert_eq!(at(2023, 12, 30), file("newyear2.png"));
        assert_eq!(at(2023, 12, 31), file("newyear2.png"));
        assert_eq!(at(2024, 1, 1), file("newyear2.png"));
        assert_eq!(at(2024, 1, 2), file("newyear.png"));
        assert_eq!(at(2024, 1, 3), file("newyear.png"));
        assert_eq!(at(2024, 1, 4), file("maxwell.png"));
    }

    /// `BasicCatPack::path`, from its date arithmetic.
    #[test]
    fn built_in_cats_are_seasonal() {
        let pack = CatPack { id: "rory".into(), name: String::new(), kind: CatKind::BuiltIn };
        let at = |m, d| match pack.image(date(2026, m, d), |_| 0) {
            CatImage::BuiltIn(name) => name,
            other => panic!("{other:?}"),
        };
        assert_eq!(at(12, 21), "rory-xmas");
        assert_eq!(at(12, 29), "rory-xmas");
        assert_eq!(at(12, 30), "rory");
        assert_eq!(at(1, 1), "rory"); // the days to this year's Christmas
        assert_eq!(at(10, 27), "rory-spooky");
        assert_eq!(at(11, 4), "rory-spooky");
        assert_eq!(at(11, 5), "rory-bday");
        assert_eq!(at(10, 26), "rory-bday");
        assert_eq!(at(11, 13), "rory-bday");
        assert_eq!(at(11, 14), "rory");
        assert_eq!(at(6, 1), "rory");
    }

    #[test]
    fn cat_pack_folders() {
        let dir = tempfile::tempdir().unwrap();
        let cats = dir.path().join("catpacks");
        std::fs::create_dir_all(cats.join("mine/days")).unwrap();
        std::fs::create_dir_all(cats.join("loose")).unwrap();
        std::fs::create_dir_all(cats.join("broken")).unwrap();
        std::fs::write(cats.join("Alone.cat.PNG"), b"x").unwrap();
        std::fs::write(cats.join("notes.txt"), b"x").unwrap();
        std::fs::write(cats.join("loose/b.jpg"), b"x").unwrap();
        std::fs::write(cats.join("broken/catpack.json"), b"{\"name\": 1}").unwrap();
        std::fs::write(cats.join("mine/catpack.json"), br#"{"name": "Mine", "default": "days", "variants": [{"path": "x.png", "startTime": {"month": 13, "day": 0}, "endTime": {"month": 1, "day": 1}}]}"#).unwrap();
        for f in ["2.png", "1.png", "3.png"] {
            std::fs::write(cats.join("mine/days").join(f), b"x").unwrap();
        }
        let (packs, warnings) = cat_packs(dir.path());
        let ids: Vec<&str> = packs.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["Alone", "b", "kitteh", "mine", "rory", "rory-flat", "teawie"]);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        let mine = packs.iter().find(|p| p.id == "mine").unwrap();
        assert_eq!(mine.name, "Mine");
        // month 13 → 12, day 0 → 1: 1 December to 1 January
        let CatKind::Json { variants, .. } = &mine.kind else { panic!() };
        assert_eq!(variants[0].start, PartialDate { month: 12, day: 1 });
        // a folder: the image of the day of the year, in name order
        let days = cats.join("mine/days");
        assert_eq!(mine.image(date(2026, 1, 1), |_| 0), CatImage::File(cats.join("mine/x.png")));
        assert_eq!(mine.image(date(2026, 1, 2), |_| 0), CatImage::File(days.join("2.png")));
        assert_eq!(mine.image(date(2026, 1, 3), |_| 0), CatImage::File(days.join("3.png")));
        assert_eq!(mine.image(date(2026, 1, 4), |_| 0), CatImage::File(days.join("1.png")));
        assert_eq!(current_cat(&packs, "gone").unwrap().id, "Alone");
    }

    #[test]
    fn colors_like_qcolor() {
        assert_eq!(Color::parse("#fff"), Some(Color::rgb(255, 255, 255)));
        assert_eq!(Color::parse("#1d2026"), Some(Color::rgb(0x1d, 0x20, 0x26)));
        assert_eq!(Color::parse("#801d2026"), Some(Color { r: 0x1d, g: 0x20, b: 0x26, a: 0x80 }));
        assert_eq!(Color::parse("#fff000fff"), Some(Color::rgb(255, 0, 255)));
        assert_eq!(Color::parse("#ffff00000000"), Some(Color::rgb(255, 0, 0)));
        assert_eq!(Color::parse("Dark Slate Gray"), Some(Color::rgb(0x2f, 0x4f, 0x4f)));
        assert_eq!(Color::parse("transparent").unwrap().a, 0);
        assert_eq!(Color::parse("#12345"), None);
        assert_eq!(Color::parse("nocolor"), None);
    }

    #[test]
    fn custom_themes() {
        let dir = tempfile::tempdir().unwrap();
        let themes_dir = dir.path().join("themes");
        std::fs::create_dir_all(themes_dir.join("Nord/resources")).unwrap();
        std::fs::create_dir_all(themes_dir.join("bad")).unwrap();
        std::fs::create_dir_all(themes_dir.join("sheets")).unwrap();
        std::fs::write(
            themes_dir.join("Nord/theme.json"),
            r##"{"name": "Nord", "widgets": "Fusion", "colors": {"Window": "#2e3440", "Text": "#eceff4", "Highlight": "nonsense"},
                "logColors": {"Error": "#bf616a", "FatalHighlight": "black"}}"##,
        )
        .unwrap();
        std::fs::write(themes_dir.join("Nord/themeStyle.css"), "QWidget {}").unwrap();
        std::fs::write(themes_dir.join("bad/theme.json"), r#"{"name": "Bad"}"#).unwrap();
        std::fs::write(themes_dir.join("sheets/Blue.qss"), "").unwrap();
        std::fs::write(themes_dir.join("sheets/readme.md"), "").unwrap();
        let list = themes(dir.path());
        let ids: Vec<&str> = list.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["Blue.qss", "Nord", "bad", "bright", "dark", "system"]);
        let nord = current(&list, "Nord");
        let palette = nord.palette.unwrap();
        assert_eq!(palette.window, Color::rgb(0x2e, 0x34, 0x40));
        assert_eq!(palette.text, Color::rgb(0xec, 0xef, 0xf4));
        // unrecognised and missing colours keep the dark theme's
        assert_eq!(palette.highlight, Palette::DARK.highlight);
        assert_eq!(palette.base, Palette::DARK.base);
        assert!(nord.stylesheet);
        let log = nord.log_colors.unwrap();
        assert_eq!(log.foreground(LogLevel::Error), Some(Color::rgb(0xbf, 0x61, 0x6a)));
        assert_eq!(log.background(LogLevel::Fatal), Some(Color::rgb(0, 0, 0)));
        assert_eq!(log.foreground(LogLevel::Warning), None);
        let bad = current(&list, "bad");
        assert!(bad.warning.as_deref().unwrap().contains("widget"), "{:?}", bad.warning);
        assert_eq!(bad.palette, Some(Palette::DARK));
        let blue = current(&list, "Blue.qss");
        assert_eq!((blue.name.as_str(), blue.kind.clone()), ("Blue", ThemeKind::Stylesheet));
        assert_eq!(current(&list, "").id, "system");
        assert_eq!(current(&list, "Fusion").id, "system");
    }

    #[test]
    fn icon_theme_folders() {
        let dir = tempfile::tempdir().unwrap();
        let icons = dir.path().join("iconthemes");
        std::fs::create_dir_all(icons.join("mine")).unwrap();
        std::fs::create_dir_all(icons.join("nameless")).unwrap();
        std::fs::write(icons.join("mine/index.theme"), "[Icon Theme]\nName=My icons\n").unwrap();
        std::fs::write(icons.join("nameless/index.theme"), "[Other]\nName=x\n").unwrap();
        let list = icon_themes(dir.path());
        assert_eq!(list.len(), 10);
        assert!(list.iter().any(|t| t.id == "mine" && t.name == "My icons"));
        assert_eq!(list[0].id, "breeze_dark");
    }

    #[test]
    fn cat_sizes_like_cat_painter() {
        // a 400×300 cat in a 300×600 view
        assert_eq!(CatFit::Fit.size((400.0, 300.0), (300.0, 600.0)), (300.0, 225.0));
        assert_eq!(CatFit::Fill.size((400.0, 300.0), (300.0, 600.0)), (300.0, 225.0));
        // in a larger view: fit stays at the image size, fill grows
        assert_eq!(CatFit::Fit.size((400.0, 300.0), (1000.0, 900.0)), (400.0, 300.0));
        assert_eq!(CatFit::Fill.size((400.0, 300.0), (1000.0, 900.0)), (1000.0, 750.0));
        assert_eq!(CatFit::Stretch.size((400.0, 300.0), (1000.0, 900.0)), (1000.0, 900.0));
        assert_eq!(CatFit::from_setting("strech"), CatFit::Stretch);
        assert_eq!(CatFit::Stretch.setting(), "strech");
    }

    #[test]
    fn appearance_settings() {
        let dir = tempfile::tempdir().unwrap();
        let data = Some(dir.path());
        let a = load(data).unwrap();
        assert_eq!((a.theme.as_str(), a.cat.as_str(), a.cat_enabled, a.cat_shown, a.cat_opacity, a.cat_fit), ("", "kitteh", true, false, 100, CatFit::Fit));
        set(data, Change::CatShown(true)).unwrap();
        set(data, Change::CatFit(CatFit::Stretch)).unwrap();
        set(data, Change::Theme("dark".into())).unwrap();
        assert!(load(data).unwrap().cat_shown);
        set(data, Change::CatEnabled(false)).unwrap();
        let cfg = std::fs::read_to_string(dir.path().join("prismlauncher.cfg")).unwrap();
        assert!(cfg.contains("CatFit=strech\n") && cfg.contains("TheCat=false\n") && cfg.contains("ApplicationTheme=dark\n"), "{cfg}");
    }
}
