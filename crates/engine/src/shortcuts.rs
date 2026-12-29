//! Instance shortcuts: port of Prism 12.0.0 `minecraft/ShortcutUtils.cpp`,
//! `FileSystem.cpp` (`createShortcut`, `quoteDesktopExecArg(s)`, `quoteArgs`,
//! `RemoveInvalidFilenameChars`, `getDesktopDir`, `getApplicationsDir`) and the
//! tracking of `BaseInstance.cpp` (`registerShortcut`, `shortcuts`,
//! `setShortcuts`); `InstanceList.cpp` removes them with the instance
//! (`manage::trash` / `manage::delete`).
//!
//! * Linux: a `.desktop` file, written byte for byte like Prism, and the icon
//!   at 64 pixels as `<instance>/icon.png`.
//! * macOS: the `.app` bundle (`Contents/Info.plist`, `Contents/MacOS/Run.command`,
//!   `Contents/Resources/Icon.icns`) — plain files, written like Prism's.
//! * Windows: the 64 px `icon.ico` and a `.lnk` file written by [`lnk`] from
//!   the MS-SHLLINK spec, with what Prism gives `IShellLink` (D-042).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail, ensure};
use bora_config::{Flavor, InstanceSettings, SettingsFile};
use serde_json::{Map, Value};

pub mod lnk;

/// `ShortcutTarget`: where the shortcut was saved (stored as its number).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Desktop = 0,
    Applications = 1,
    Other = 2,
}

impl Target {
    fn from_int(v: i64) -> Option<Target> {
        match v {
            0 => Some(Target::Desktop),
            1 => Some(Target::Applications),
            2 => Some(Target::Other),
            _ => None,
        }
    }
}

/// `ShortcutData`: a shortcut the instance knows about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tracked {
    pub name: String,
    pub file_path: PathBuf,
    pub target: Target,
}

/// What kind of shortcut `createShortcut` makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Linux,
    MacOs,
    Windows,
}

impl Platform {
    pub fn current() -> Platform {
        if cfg!(windows) {
            Platform::Windows
        } else if cfg!(target_os = "macos") {
            Platform::MacOs
        } else {
            Platform::Linux
        }
    }

    /// `createInstanceShortcutInOther`'s file dialog extension.
    pub fn extension(self) -> &'static str {
        match self {
            Platform::Linux => ".desktop",
            Platform::Windows => ".lnk",
            Platform::MacOs => "",
        }
    }
}

/// `FS::RemoveInvalidFilenameChars(name, '-')`. Qt walks UTF-16 code units:
/// a character outside the BMP is two surrogates, each not printable, so it
/// becomes two dashes, as in Prism.
pub fn remove_invalid_filename_chars(name: &str) -> String {
    const BAD: &str = "<>:\"|?*\r\n!\\/";
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        if c.len_utf16() == 2 {
            out.push_str("--");
        } else if (c as u32) < 0x20 || !is_print(c) || BAD.contains(c) {
            out.push('-');
        } else {
            out.push(c);
        }
    }
    out
}

/// `QChar::isPrint` for a BMP character: not of category `Other_*`. Rust has no
/// category table; controls, the format characters, private use and the
/// non-characters are covered, unassigned code points are not.
fn is_print(c: char) -> bool {
    let u = c as u32;
    let format = matches!(u, 0xAD | 0x600..=0x605 | 0x61C | 0x6DD | 0x70F | 0x180E | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064 | 0x2066..=0x206F | 0xFEFF | 0xFFF9..=0xFFFB);
    let private = (0xE000..=0xF8FF).contains(&u);
    let nonchar = (0xFDD0..=0xFDEF).contains(&u) || u == 0xFFFE || u == 0xFFFF;
    !(c.is_control() || format || private || nonchar)
}

/// `quoteDesktopExecArg` (the replacements in Prism's order).
fn quote_desktop_exec_arg(arg: &str) -> String {
    let arg = arg.replace('\\', r"\\\\").replace('$', r"\\$").replace('"', "\\\"").replace('`', "\\`").replace('%', "%%");
    format!("\"{arg}\"")
}

/// `quoteArgs` (Windows, macOS).
pub fn quote_args(args: &[String], wrap: &str, escape: &str, wrap_only_if_needed: bool) -> String {
    let quoted: Vec<String> = args
        .iter()
        .map(|arg| {
            let arg = arg.replace(wrap, escape);
            let needs = !wrap_only_if_needed || arg.contains(' ') || arg.contains('\t') || arg.contains(wrap);
            if needs { format!("{wrap}{arg}{wrap}") } else { arg }
        })
        .collect();
    quoted.join(" ")
}

/// The `.desktop` file `createShortcut` writes on Linux.
pub fn desktop_entry(target: &str, args: &[String], name: &str, icon: &str) -> String {
    let exec: Vec<String> = std::iter::once(target).chain(args.iter().map(String::as_str)).map(quote_desktop_exec_arg).collect();
    let mut out = String::new();
    out.push_str("[Desktop Entry]\n");
    out.push_str("Type=Application\n");
    out.push_str("Categories=Game;ActionGame;AdventureGame;Simulation\n");
    out.push_str(&format!("Exec={}\n", exec.join(" ")));
    out.push_str(&format!("Name={name}\n"));
    if !icon.is_empty() {
        out.push_str(&format!("Icon={icon}\n"));
    }
    out
}

/// macOS: `Contents/MacOS/Run.command`.
pub fn mac_run_command(target: &str, args: &[String]) -> String {
    format!("#!/bin/bash\n\"{target}\" {}\n", quote_args(args, "\"", "\\\"", false))
}

/// macOS: `Contents/Info.plist` (the name is not escaped, as in Prism).
pub fn mac_info_plist(name: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?> \n\
<!DOCTYPE plist PUBLIC \"-//Apple Computer//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\"><plist version=\"1.0\">\n\
<dict>\n    <key>CFBundleExecutable</key>\n    <string>Run.command</string>\n    <key>CFBundleIconFile</key>\n    <string>Icon.icns</string>\n    \
<key>CFBundleName</key>\n    <string>{name}</string>\n    <key>CFBundlePackageType</key>\n    <string>APPL</string>\n    \
<key>CFBundleShortVersionString</key>\n    <string>1.0</string>\n    <key>CFBundleVersion</key>\n    <string>1.0</string>\n</dict>\n</plist>"
    )
}

/// `BaseInstance::shortcuts`: the valid entries of the `shortcuts` setting whose
/// file still exists.
pub fn parse_tracked(value: &str, exists: impl Fn(&Path) -> bool) -> Vec<Tracked> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(value) else { return Vec::new() };
    let mut out = Vec::new();
    for item in items {
        let Value::Object(o) = item else { continue };
        let (Some(Value::String(name)), Some(Value::String(path)), Some(target)) = (o.get("name"), o.get("filePath"), o.get("target")) else { continue };
        // QJsonValue::toInt(-1): only whole numbers.
        let Some(target) = target.as_f64().filter(|f| f.fract() == 0.0).and_then(|f| Target::from_int(f as i64)) else { continue };
        let path = PathBuf::from(path);
        if !exists(&path) {
            continue;
        }
        out.push(Tracked { name: name.clone(), file_path: path, target });
    }
    out
}

/// `BaseInstance::setShortcuts`: compact JSON.
pub fn tracked_to_setting(list: &[Tracked]) -> String {
    let items = list
        .iter()
        .map(|t| {
            let mut o = Map::new();
            o.insert("name".into(), t.name.clone().into());
            o.insert("filePath".into(), t.file_path.to_string_lossy().into_owned().into());
            o.insert("target".into(), (t.target as i64).into());
            Value::Object(o)
        })
        .collect();
    bora_qtjson::to_compact(&Value::Array(items))
}

/// `QStandardPaths::writableLocation` of the desktop and the applications menu
/// (`FS::getDesktopDir`, `FS::getApplicationsDir`); `None` = not found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Locations {
    pub desktop: Option<PathBuf>,
    pub applications: Option<PathBuf>,
}

impl Locations {
    /// From the environment and the user's files.
    pub fn of(platform: Platform, env: &dyn Fn(&str) -> Option<String>, home: &Path, read: &dyn Fn(&Path) -> Option<String>) -> Locations {
        let home_known = !home.as_os_str().is_empty();
        match platform {
            Platform::Linux => {
                // qstandardpaths_unix.cpp: XDG_DESKTOP_DIR of user-dirs.dirs, else ~/Desktop;
                // GenericDataLocation ($XDG_DATA_HOME or ~/.local/share) + /applications.
                let config = env("XDG_CONFIG_HOME").filter(|d| Path::new(d).is_absolute()).map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
                let desktop = read(&config.join("user-dirs.dirs")).and_then(|f| xdg_user_dir(&f, "DESKTOP", home)).or_else(|| home_known.then(|| home.join("Desktop")));
                let data = env("XDG_DATA_HOME").filter(|d| Path::new(d).is_absolute()).map(PathBuf::from).or_else(|| home_known.then(|| home.join(".local/share")));
                Locations { desktop, applications: data.map(|d| d.join("applications")) }
            }
            Platform::MacOs => Locations { desktop: home_known.then(|| home.join("Desktop")), applications: home_known.then(|| home.join("Applications")) },
            // qstandardpaths_win.cpp: FOLDERID_Desktop and FOLDERID_Programs
            // (see `current`); these are their default places.
            Platform::Windows => Locations {
                desktop: env("USERPROFILE").map(|p| Path::new(&p).join("Desktop")),
                applications: env("APPDATA").map(|p| ["Microsoft", "Windows", "Start Menu", "Programs"].iter().fold(PathBuf::from(p), |d, c| d.join(c))),
            },
        }
    }

    /// The real ones of this system.
    pub fn current() -> Locations {
        let env = |k: &str| std::env::var(k).ok();
        let home = PathBuf::from(env("HOME").unwrap_or_default());
        with_known_folders(Locations::of(Platform::current(), &env, &home, &|p| std::fs::read_to_string(p).ok()))
    }
}

/// `SHGetKnownFolderPath`, as Qt asks: the folders may have been moved.
#[cfg(windows)]
fn with_known_folders(defaults: Locations) -> Locations {
    use known_folders::{KnownFolder, get_known_folder_path};
    Locations {
        desktop: get_known_folder_path(KnownFolder::Desktop).or(defaults.desktop),
        applications: get_known_folder_path(KnownFolder::Programs).or(defaults.applications),
    }
}

#[cfg(not(windows))]
fn with_known_folders(defaults: Locations) -> Locations {
    defaults
}

/// `xdgUserDir`: `XDG_<key>_DIR=` of `user-dirs.dirs`, quotes removed and a
/// leading `$HOME` expanded.
fn xdg_user_dir(file: &str, key: &str, home: &Path) -> Option<PathBuf> {
    let prefix = format!("XDG_{key}_DIR=");
    let line = file.lines().find(|l| l.starts_with(&prefix))?;
    let mut value = &line[prefix.len()..];
    if value.len() > 2 && value.starts_with('"') && value.ends_with('"') {
        value = &value[1..value.len() - 1];
    }
    let path = match value.strip_prefix("$HOME") {
        Some(rest) => PathBuf::from(format!("{}{rest}", home.display())),
        None => PathBuf::from(value),
    };
    (!value.is_empty()).then_some(path)
}

/// `QApplication::applicationFilePath()` as the shortcut runs it: inside an
/// AppImage, the AppImage itself (`$APPIMAGE`, without a trailing slash).
pub fn launcher_path(exe: &Path, env: &dyn Fn(&str) -> Option<String>) -> Result<PathBuf> {
    if cfg!(unix) && exe.to_string_lossy().starts_with("/tmp/.mount_") {
        let image = env("APPIMAGE").filter(|a| !a.is_empty()).ok_or_else(|| anyhow!("Launcher is running as misconfigured AppImage? ($APPIMAGE environment variable is missing)"))?;
        return Ok(PathBuf::from(image.strip_suffix('/').unwrap_or(&image)));
    }
    Ok(exe.to_owned())
}

/// What the "Create shortcut" dialog asks for (`ShortcutUtils::Shortcut`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub name: String,
    /// Empty: the instance's icon.
    pub icon_key: String,
    /// `--world …`, `--server …`, `--profile …`.
    pub extra_args: Vec<String>,
    pub target: Target,
}

/// The file a shortcut goes to, without the extension `createShortcut` adds
/// (`createInstanceShortcutOnDesktop` / `InApplications`). On Windows and macOS
/// the applications menu gets a "<launcher> Instances" folder.
pub fn file_path(platform: Platform, locations: &Locations, target: Target, name: &str) -> Result<PathBuf> {
    let file = remove_invalid_filename_chars(name);
    match target {
        Target::Desktop => Ok(locations.desktop.as_ref().context("Couldn't find desktop?!")?.join(file)),
        Target::Applications => {
            let mut dir = locations.applications.clone().context("Couldn't find applications folder?!")?;
            if platform != Platform::Linux {
                dir = dir.join(format!("{} Instances", crate::DISPLAY_NAME));
            }
            Ok(dir.join(file))
        }
        Target::Other => bail!("choose where the shortcut goes"),
    }
}

/// What "Other..." suggests in its file dialog: on the desktop, with the extension.
pub fn suggested_other(platform: Platform, locations: &Locations, name: &str) -> PathBuf {
    let dir = locations.desktop.clone().unwrap_or_default();
    dir.join(format!("{}{}", remove_invalid_filename_chars(name), platform.extension()))
}

/// `createInstanceShortcutInOther`: the chosen file without the extension.
pub fn strip_extension(platform: Platform, chosen: &Path) -> PathBuf {
    let text = chosen.to_string_lossy();
    let ext = platform.extension();
    match text.strip_suffix(ext) {
        Some(stem) if !ext.is_empty() => PathBuf::from(stem),
        _ => chosen.to_owned(),
    }
}

struct Instance {
    data: crate::Data,
    root: PathBuf,
    settings: InstanceSettings,
}

fn open(dir: Option<&Path>, id: &str) -> Result<Instance> {
    let data = crate::open_data(dir)?;
    let root = crate::find_instance(&data.path, &data.global, id)?;
    let settings = InstanceSettings::new(SettingsFile::load(&root.join("instance.cfg"), Flavor::native())?);
    Ok(Instance { data, root, settings })
}

/// The instance's shortcuts that still exist.
pub fn tracked(dir: Option<&Path>, id: &str) -> Result<Vec<Tracked>> {
    let inst = open(dir, id)?;
    Ok(parse_tracked(&inst.settings.get("shortcuts", &inst.data.global)?.to_qstring(), |p| p.exists()))
}

/// `traits().contains("feature:is_quick_play_singleplayer")`: whether the
/// dialog offers worlds to join. Without the metadata there are no traits.
pub fn joins_worlds(dir: Option<&Path>, id: &str) -> bool {
    let Ok(inst) = open(dir, id) else { return false };
    bora_meta::instance_profile::build(&inst.root, &inst.data.path.join("meta"), &crate::components::runtime()).is_ok_and(|b| b.profile.has_trait("feature:is_quick_play_singleplayer"))
}

/// `/.flatpak-info` exists (`DesktopServices::isFlatpak`): then only "Other..."
/// is offered.
pub fn is_flatpak() -> bool {
    cfg!(target_os = "linux") && Path::new("/.flatpak-info").exists()
}

/// The instance whose id or uuid this is (`InstanceList::getInstanceById`).
pub fn resolve_id(dir: Option<&Path>, id_or_uuid: &str) -> Result<Option<String>> {
    if id_or_uuid.is_empty() {
        return Ok(None);
    }
    let data = crate::open_data(dir)?;
    let get = |id: &str| data.global.get(id).map(|v| v.to_qstring());
    let roots = bora_instance::discovery::roots(&data.path, &get("InstanceDir")?, &get("AdditionalInstanceDirs")?);
    for found in bora_instance::discovery::discover(&roots) {
        if found.id == id_or_uuid {
            return Ok(Some(found.id));
        }
        let Ok(file) = SettingsFile::load(&found.path.join("instance.cfg"), Flavor::native()) else { continue };
        if InstanceSettings::new(file).get("uuid", &data.global)?.to_qstring() == id_or_uuid {
            return Ok(Some(found.id));
        }
    }
    Ok(None)
}

/// `createInstanceShortcut` + `FS::createShortcut` + `registerShortcut`.
/// `file` is where it goes, without the extension; `app` is the launcher
/// (`launcher_path`). Returns the shortcut's path.
pub fn create(dir: Option<&Path>, id: &str, request: &Request, file: &Path, app: &Path) -> Result<PathBuf> {
    create_for(Platform::current(), dir, id, request, file, app)
}

fn create_for(platform: Platform, dir: Option<&Path>, id: &str, request: &Request, file: &Path, app: &Path) -> Result<PathBuf> {
    let mut inst = open(dir, id)?;
    // BaseInstance's constructor gives every instance a uuid.
    let mut uuid = inst.settings.get("uuid", &inst.data.global)?.to_qstring();
    if uuid.is_empty() {
        uuid = bora_config::create_instance_uuid().map_err(|e| anyhow!("system RNG unavailable: {e}"))?;
        inst.settings.set("uuid", uuid.as_str(), &mut inst.data.global)?;
    }
    let key = if request.icon_key.is_empty() { inst.settings.get("iconKey", &inst.data.global)?.to_qstring() } else { request.icon_key.clone() };
    let icons = bora_instance::icons::IconList::load(&inst.data.path.join(inst.data.global.get("IconsDir")?.to_qstring()));
    let source = icons.get(&key).source();

    let mut args = vec!["--launch".to_owned(), uuid];
    args.extend(request.extra_args.iter().cloned());
    let app = app.to_string_lossy();

    // FS::ensureFilePathExists
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    }
    let path = match platform {
        Platform::Linux => {
            let icon = inst.root.join("icon.png");
            let image = crate::icons::render(&source, 64).context("Failed to create icon for shortcut.")?;
            image.save_with_format(&icon, image::ImageFormat::Png).with_context(|| format!("Failed to create icon for shortcut: {}", icon.display()))?;
            let mut path = file.as_os_str().to_owned();
            if !file.to_string_lossy().ends_with(".desktop") {
                path.push(".desktop");
            }
            let path = PathBuf::from(path);
            let entry = desktop_entry(&app, &args, &request.name, &icon.to_string_lossy());
            if let Err(e) = write_executable(&path, entry.as_bytes()) {
                let _ = std::fs::remove_file(&icon);
                return Err(e.context("Failed to create instance shortcut!"));
            }
            path
        }
        Platform::MacOs => {
            ensure!(!app.starts_with("/private/var/"), "The launcher is in the folder it was extracted from, therefore it cannot create shortcuts.");
            let image = crate::icons::render(&source, 1024).context("Failed to create icon for application.")?;
            let mut bundle = file.as_os_str().to_owned();
            bundle.push(".app");
            let bundle = PathBuf::from(bundle);
            ensure!(!bundle.exists(), "Application already exists!");
            let contents = bundle.join("Contents");
            for sub in ["Resources", "MacOS"] {
                std::fs::create_dir_all(contents.join(sub))?;
            }
            std::fs::write(contents.join("Resources/Icon.icns"), icns(&image)?)?;
            write_executable(&contents.join("MacOS/Run.command"), mac_run_command(&app, &args).as_bytes())?;
            std::fs::write(contents.join("Info.plist"), mac_info_plist(&request.name))?;
            bundle
        }
        Platform::Windows => {
            let icon = inst.root.join("icon.ico");
            let image = crate::icons::render(&source, 64).context("Failed to create icon for shortcut.")?;
            image.save_with_format(&icon, image::ImageFormat::Ico).with_context(|| format!("Failed to create icon for shortcut: {}", icon.display()))?;
            // ShortcutUtils removes the icon when createShortcut fails.
            match write_lnk(file, Path::new(app.as_ref()), &args, &icon) {
                Ok(path) => path,
                Err(e) => {
                    let _ = std::fs::remove_file(&icon);
                    return Err(e.context("Failed to create instance shortcut!"));
                }
            }
        }
    };

    // BaseInstance::registerShortcut: the entries that still exist, and this one.
    let mut list = parse_tracked(&inst.settings.get("shortcuts", &inst.data.global)?.to_qstring(), |p| p.exists());
    list.push(Tracked { name: request.name.clone(), file_path: path.clone(), target: request.target });
    inst.settings.set("shortcuts", tracked_to_setting(&list), &mut inst.data.global)?;
    Ok(path)
}

/// `MAX_PATH`, the limit `createShortcut` checks every string against.
const MAX_PATH: usize = 260;

/// A path as Windows writes it.
fn windows_path(path: &Path) -> String {
    path.to_string_lossy().replace('/', "\\")
}

/// `FS::createShortcut`, Windows branch: `<file>.lnk` to `target` with
/// `args`, started in the target's folder, with `icon`.
fn write_lnk(file: &Path, target: &Path, args: &[String], icon: &Path) -> Result<PathBuf> {
    let meta = std::fs::metadata(target).map_err(|_| anyhow!("Target file does not exist!"))?;
    let absolute = std::path::absolute(target)?;
    let target_text = windows_path(&absolute);
    ensure!(target_text.encode_utf16().count() < MAX_PATH, "Target file path is too long!");
    let icon_text = windows_path(icon);
    ensure!(icon_text.encode_utf16().count() < MAX_PATH, "Icon path is too long!");
    let mut destination = file.as_os_str().to_owned();
    destination.push(".lnk");
    let destination = PathBuf::from(destination);
    ensure!(destination.to_string_lossy().encode_utf16().count() < MAX_PATH, "Destination path is too long!");
    let arguments = quote_args(args, "\"", "\\\"", true);
    ensure!(arguments.encode_utf16().count() < MAX_PATH, "Arguments string is too long!");
    let link = lnk::ShellLink {
        target: target_text,
        arguments,
        working_dir: absolute.parent().map(windows_path).unwrap_or_default(),
        icon: icon_text,
        attributes: lnk::FILE_ATTRIBUTE_ARCHIVE,
        file_size: meta.len() as u32,
        creation_time: meta.created().map(lnk::filetime).unwrap_or(0),
        access_time: meta.accessed().map(lnk::filetime).unwrap_or(0),
        write_time: meta.modified().map(lnk::filetime).unwrap_or(0),
    };
    std::fs::write(&destination, lnk::shell_link(&link)).with_context(|| format!("writing {}", destination.display()))?;
    Ok(destination)
}

/// Writes a file and adds the executable bits (`setPermissions(… | ExeOwner |
/// ExeGroup | ExeOther)`).
fn write_executable(path: &Path, bytes: &[u8]) -> Result<()> {
    std::fs::write(path, bytes).with_context(|| format!("writing {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(path)?.permissions();
        perms.set_mode(perms.mode() | 0o111);
        std::fs::set_permissions(path, perms)?;
    }
    Ok(())
}

/// An `.icns` file with one PNG image, on a square of the next ICNS size.
fn icns(image: &image::RgbaImage) -> Result<Vec<u8>> {
    const SIZES: [(u32, &[u8; 4]); 7] = [(16, b"icp4"), (32, b"icp5"), (64, b"icp6"), (128, b"ic07"), (256, b"ic08"), (512, b"ic09"), (1024, b"ic10")];
    let side = image.width().max(image.height());
    let (size, kind) = SIZES.iter().copied().find(|(s, _)| *s >= side).unwrap_or(SIZES[6]);
    let mut canvas = image::RgbaImage::new(size, size);
    let (x, y) = ((size.saturating_sub(image.width())) / 2, (size.saturating_sub(image.height())) / 2);
    image::imageops::overlay(&mut canvas, image, x.into(), y.into());
    let mut png = Vec::new();
    canvas.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)?;
    let mut out = Vec::with_capacity(png.len() + 16);
    out.extend_from_slice(b"icns");
    out.extend_from_slice(&((png.len() + 16) as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(&((png.len() + 8) as u32).to_be_bytes());
    out.extend_from_slice(&png);
    Ok(out)
}

/// `InstanceList::trashInstance` / `deleteInstance` on the shortcuts: each is
/// moved to the trash (`trash`), else deleted. Returns the trashed ones.
pub(crate) fn remove_all(list: &[Tracked], trash: bool) -> Vec<PathBuf> {
    let mut trashed = Vec::new();
    for t in list {
        if trash && trash::delete(&t.file_path).is_ok() {
            trashed.push(t.file_path.clone());
            continue;
        }
        let _ = crate::manage::remove_any(&t.file_path);
    }
    trashed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    // Expected bytes derived from FileSystem.cpp `createShortcut` (Linux branch)
    // and `quoteDesktopExecArg`, by hand.
    #[test]
    fn desktop_entry_like_prism() {
        let entry = desktop_entry("/opt/bora/bora", &args(&["--launch", "0123abcd"]), "My Pack", "/data/instances/My Pack/icon.png");
        assert_eq!(
            entry,
            "[Desktop Entry]\nType=Application\nCategories=Game;ActionGame;AdventureGame;Simulation\n\
Exec=\"/opt/bora/bora\" \"--launch\" \"0123abcd\"\nName=My Pack\nIcon=/data/instances/My Pack/icon.png\n"
        );
        // no icon: no Icon line
        assert!(!desktop_entry("a", &[], "n", "").contains("Icon="));
        // R"(\)" -> R"(\\\\)", R"($)" -> R"(\\$)", " -> \", ` -> \`, % -> %%
        assert_eq!(quote_desktop_exec_arg(r#"a\b$c"d`e%f"#), r#""a\\\\b\\$c\"d\`e%%f""#);
        let entry = desktop_entry("/x y/bora", &args(&["--launch", "u", "--server", "mc.example.org:25565", "--profile", "Ünïcode"]), "Pack - Server mc", "");
        assert!(entry.contains("Exec=\"/x y/bora\" \"--launch\" \"u\" \"--server\" \"mc.example.org:25565\" \"--profile\" \"Ünïcode\"\n"), "{entry}");
    }

    #[test]
    fn filename_chars_like_qt() {
        assert_eq!(remove_invalid_filename_chars("a/b\\c:d*e?f\"g<h>i|j!k\tl"), "a-b-c-d-e-f-g-h-i-j-k-l");
        // a surrogate pair is two QChars, each replaced
        assert_eq!(remove_invalid_filename_chars("Pack 😀 ç"), "Pack -- ç");
        assert_eq!(remove_invalid_filename_chars("a\u{200B}b\u{E000}c"), "a-b-c");
    }

    #[test]
    fn quote_args_like_prism() {
        let a = args(&["--launch", "id", "--server", "a b", "q\"x"]);
        assert_eq!(quote_args(&a, "\"", "\\\"", true), r#"--launch id --server "a b" "q\"x""#);
        assert_eq!(quote_args(&a, "\"", "\\\"", false), r#""--launch" "id" "--server" "a b" "q\"x""#);
        assert_eq!(mac_run_command("/Applications/Bora.app/Contents/MacOS/bora", &a[..2]), "#!/bin/bash\n\"/Applications/Bora.app/Contents/MacOS/bora\" \"--launch\" \"id\"\n");
        let plist = mac_info_plist("Pack");
        assert!(plist.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?> \n<!DOCTYPE plist PUBLIC \"-//Apple Computer//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\"><plist version=\"1.0\">\n<dict>\n"));
        assert!(plist.contains("    <key>CFBundleName</key>\n    <string>Pack</string>\n") && plist.ends_with("</dict>\n</plist>"));
    }

    // BaseInstance::setShortcuts / shortcuts.
    #[test]
    fn tracking_format() {
        let list = vec![
            Tracked { name: "A \"q\"".into(), file_path: "/d/A.desktop".into(), target: Target::Desktop },
            Tracked { name: "B".into(), file_path: "/apps/B.desktop".into(), target: Target::Other },
        ];
        let text = tracked_to_setting(&list);
        // QJsonObject keys are sorted.
        assert_eq!(text, r#"[{"filePath":"/d/A.desktop","name":"A \"q\"","target":0},{"filePath":"/apps/B.desktop","name":"B","target":2}]"#);
        assert_eq!(parse_tracked(&text, |_| true), list);
        assert_eq!(parse_tracked(&text, |p| p.ends_with("B.desktop")), list[1..]);
        let odd = r#"[1,{"name":"x","filePath":"/x","target":3},{"name":"y","filePath":"/y"},{"name":2,"filePath":"/z","target":1},{"name":"ok","filePath":"/ok","target":1.0}]"#;
        assert_eq!(parse_tracked(odd, |_| true), [Tracked { name: "ok".into(), file_path: "/ok".into(), target: Target::Applications }]);
        assert!(parse_tracked("", |_| true).is_empty());
        assert!(parse_tracked("{}", |_| true).is_empty());
    }

    #[test]
    fn locations_and_paths() {
        let home = Path::new("/home/u");
        let none = |_: &str| None;
        let dirs = "# comment\nXDG_DOWNLOAD_DIR=\"$HOME/Downloads\"\nXDG_DESKTOP_DIR=\"$HOME/Schreibtisch\"\n";
        let read = |p: &Path| (p == Path::new("/home/u/.config/user-dirs.dirs")).then(|| dirs.to_owned());
        let l = Locations::of(Platform::Linux, &none, home, &read);
        assert_eq!(l.desktop.as_deref(), Some(Path::new("/home/u/Schreibtisch")));
        assert_eq!(l.applications.as_deref(), Some(Path::new("/home/u/.local/share/applications")));
        let env = |k: &str| (k == "XDG_DATA_HOME").then(|| "/xdg/data".to_owned());
        let l = Locations::of(Platform::Linux, &env, home, &|_| None);
        assert_eq!(l, Locations { desktop: Some("/home/u/Desktop".into()), applications: Some("/xdg/data/applications".into()) });

        assert_eq!(file_path(Platform::Linux, &l, Target::Desktop, "A/B").unwrap(), Path::new("/home/u/Desktop/A-B"));
        assert_eq!(file_path(Platform::Linux, &l, Target::Applications, "A").unwrap(), Path::new("/xdg/data/applications/A"));
        assert_eq!(file_path(Platform::MacOs, &l, Target::Applications, "A").unwrap(), Path::new("/xdg/data/applications/Bora Instances/A"));
        assert!(file_path(Platform::Linux, &Locations { desktop: None, applications: None }, Target::Desktop, "A").is_err());
        assert_eq!(suggested_other(Platform::Linux, &l, "A"), Path::new("/home/u/Desktop/A.desktop"));
        assert_eq!(strip_extension(Platform::Linux, Path::new("/x/A.desktop")), Path::new("/x/A"));
        assert_eq!(strip_extension(Platform::MacOs, Path::new("/x/A.desktop")), Path::new("/x/A.desktop"));

        assert_eq!(launcher_path(Path::new("/usr/bin/bora"), &none).unwrap(), Path::new("/usr/bin/bora"));
        if cfg!(unix) {
            let env = |k: &str| (k == "APPIMAGE").then(|| "/home/u/Bora.AppImage/".to_owned());
            assert_eq!(launcher_path(Path::new("/tmp/.mount_Borax/usr/bin/bora"), &env).unwrap(), Path::new("/home/u/Bora.AppImage"));
            assert!(launcher_path(Path::new("/tmp/.mount_Borax/usr/bin/bora"), &none).is_err());
        }
    }

    fn instance(data: &Path, id: &str, cfg: &str) -> PathBuf {
        let root = data.join("instances").join(id);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("instance.cfg"), format!("[General]\nConfigVersion=1.3\nInstanceType=OneSix\n{cfg}")).unwrap();
        root
    }

    #[test]
    fn create_linux_shortcut_in_a_temp_desktop() {
        let dir = tempfile::tempdir().unwrap();
        let data = Some(dir.path());
        let root = instance(dir.path(), "pack", "name=Pack\niconKey=flame\nuuid=0123456789abcdef0123456789abcdef\n");
        let desktop = dir.path().join("Desktop");
        let request = Request { name: "Pack - Server mc".into(), icon_key: String::new(), extra_args: args(&["--server", "mc"]), target: Target::Desktop };
        let path = create_for(Platform::Linux, data, "pack", &request, &desktop.join("Pack - Server mc"), Path::new("/opt/bora/bora")).unwrap();
        assert_eq!(path, desktop.join("Pack - Server mc.desktop"));
        let icon = root.join("icon.png");
        let expected = format!(
            "[Desktop Entry]\nType=Application\nCategories=Game;ActionGame;AdventureGame;Simulation\nExec=\"/opt/bora/bora\" \"--launch\" \"0123456789abcdef0123456789abcdef\" \"--server\" \"mc\"\nName=Pack - Server mc\nIcon={}\n",
            icon.display()
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o111, 0o111);
        }
        let png = image::open(&icon).unwrap();
        assert!(png.width() <= 64 && png.height() <= 64);

        // tracked, and found by its uuid
        assert_eq!(tracked(data, "pack").unwrap(), [Tracked { name: "Pack - Server mc".into(), file_path: path.clone(), target: Target::Desktop }]);
        let cfg = std::fs::read_to_string(root.join("instance.cfg")).unwrap();
        assert!(cfg.contains("shortcuts=\"[{\\\"filePath\\\":"), "{cfg}");
        assert_eq!(resolve_id(data, "0123456789abcdef0123456789abcdef").unwrap().as_deref(), Some("pack"));
        assert_eq!(resolve_id(data, "pack").unwrap().as_deref(), Some("pack"));
        assert_eq!(resolve_id(data, "nope").unwrap(), None);

        // a second one; a removed one drops out of the list
        let other = Request { name: "Pack".into(), icon_key: "grass".into(), extra_args: Vec::new(), target: Target::Other };
        let second = create_for(Platform::Linux, data, "pack", &other, &dir.path().join("elsewhere/Pack.desktop"), Path::new("/bora")).unwrap();
        assert_eq!(second, dir.path().join("elsewhere/Pack.desktop"));
        std::fs::remove_file(&path).unwrap();
        assert_eq!(tracked(data, "pack").unwrap().len(), 1);
    }

    #[test]
    fn create_gives_a_uuid_and_makes_a_mac_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let data = Some(dir.path());
        let root = instance(dir.path(), "a", "name=A\n");
        let request = Request { name: "A".into(), icon_key: String::new(), extra_args: Vec::new(), target: Target::Applications };
        let bundle = create_for(Platform::MacOs, data, "a", &request, &dir.path().join("Apps/A"), Path::new("/Applications/Bora.app/Contents/MacOS/bora")).unwrap();
        assert_eq!(bundle, dir.path().join("Apps/A.app"));
        let cfg = std::fs::read_to_string(root.join("instance.cfg")).unwrap();
        let uuid = cfg.lines().find_map(|l| l.strip_prefix("uuid=")).unwrap().to_owned();
        assert_eq!(uuid.len(), 32);
        let run = std::fs::read_to_string(bundle.join("Contents/MacOS/Run.command")).unwrap();
        assert_eq!(run, format!("#!/bin/bash\n\"/Applications/Bora.app/Contents/MacOS/bora\" \"--launch\" \"{uuid}\"\n"));
        assert_eq!(std::fs::read_to_string(bundle.join("Contents/Info.plist")).unwrap(), mac_info_plist("A"));
        let icns = std::fs::read(bundle.join("Contents/Resources/Icon.icns")).unwrap();
        assert_eq!(&icns[..4], b"icns");
        assert_eq!(u32::from_be_bytes(icns[4..8].try_into().unwrap()) as usize, icns.len());
        // it exists already
        assert!(create_for(Platform::MacOs, data, "a", &request, &dir.path().join("Apps/A"), Path::new("/bora")).is_err());
        // Windows: no launcher there, and nothing is left behind
        let error = create_for(Platform::Windows, data, "a", &request, &dir.path().join("W/A"), Path::new("C:/bora.exe")).unwrap_err();
        assert!(format!("{error:#}").contains("Target file does not exist!"), "{error:#}");
        assert!(!root.join("icon.ico").exists());
        assert_eq!(tracked(data, "a").unwrap().len(), 1);
    }

    /// The fields of a `.lnk` (MS-SHLLINK): target, working dir, arguments, icon.
    fn read_lnk(b: &[u8]) -> (u32, String, String, String, String) {
        let u32_at = |at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
        let u16_at = |at: usize| u16::from_le_bytes(b[at..at + 2].try_into().unwrap()) as usize;
        let wide = |at: usize, n: usize| String::from_utf16(&(0..n).map(|i| u16_at(at + 2 * i) as u16).collect::<Vec<_>>()).unwrap();
        let li = 76;
        let base = li + u32_at(li + 28) as usize;
        let len = (0..).find(|&i| u16_at(base + 2 * i) == 0).unwrap();
        let target = wide(base, len);
        let mut at = li + u32_at(li) as usize;
        let mut strings = Vec::new();
        for _ in 0..3 {
            let n = u16_at(at);
            strings.push(wide(at + 2, n));
            at += 2 + 2 * n;
        }
        assert_eq!(&b[at..], &[0, 0, 0, 0]);
        (u32_at(20), target, strings[0].clone(), strings[1].clone(), strings[2].clone())
    }

    #[test]
    fn create_windows_shortcut() {
        let dir = tempfile::tempdir().unwrap();
        let data = Some(dir.path());
        let root = instance(dir.path(), "a", "name=A\nuuid=0123456789abcdef0123456789abcdef\n");
        let app = dir.path().join("Program Files/Bora/bora.exe");
        std::fs::create_dir_all(app.parent().unwrap()).unwrap();
        std::fs::write(&app, b"MZ").unwrap();
        let request = Request { name: "A - World".into(), icon_key: String::new(), extra_args: args(&["--world", "My World"]), target: Target::Desktop };
        let path = create_for(Platform::Windows, data, "a", &request, &dir.path().join("Desktop/A - World"), &app).unwrap();
        assert_eq!(path, dir.path().join("Desktop/A - World.lnk"));
        let bytes = std::fs::read(&path).unwrap();
        let (flags, target, working_dir, arguments, icon) = read_lnk(&bytes);
        // HasLinkInfo | HasWorkingDir | HasArguments | HasIconLocation | IsUnicode
        assert_eq!(flags, 0xF2);
        assert_eq!(u32::from_le_bytes(bytes[52..56].try_into().unwrap()), 2); // FileSize of the target
        let windows = |p: &Path| p.to_string_lossy().replace('/', "\\");
        assert_eq!(target, windows(&app));
        assert_eq!(working_dir, windows(app.parent().unwrap()));
        // quoteArgs(args, "\"", "\\\"", true)
        assert_eq!(arguments, r#"--launch 0123456789abcdef0123456789abcdef --world "My World""#);
        assert_eq!(icon, windows(&root.join("icon.ico")));
        let ico = std::fs::read(root.join("icon.ico")).unwrap();
        assert_eq!(&ico[..4], &[0, 0, 1, 0]);
        assert_eq!(tracked(data, "a").unwrap(), [Tracked { name: "A - World".into(), file_path: path, target: Target::Desktop }]);

        // `MAX_PATH`: too long a destination fails and leaves no icon.
        let long = dir.path().join("x".repeat(260));
        let error = create_for(Platform::Windows, data, "a", &request, &long, &app).unwrap_err();
        assert!(format!("{error:#}").contains("Destination path is too long!"), "{error:#}");
        assert!(!root.join("icon.ico").exists());
    }

    #[test]
    fn windows_locations() {
        let env = |k: &str| match k {
            "USERPROFILE" => Some(r"C:\Users\Zoë".to_owned()),
            "APPDATA" => Some(r"C:\Users\Zoë\AppData\Roaming".to_owned()),
            _ => None,
        };
        let l = Locations::of(Platform::Windows, &env, Path::new(""), &|_| None);
        assert_eq!(l.desktop, Some(Path::new(r"C:\Users\Zoë").join("Desktop")));
        assert_eq!(l.applications, Some(Path::new(r"C:\Users\Zoë\AppData\Roaming").join("Microsoft").join("Windows").join("Start Menu").join("Programs")));
        // The applications menu gets a "<launcher> Instances" folder.
        let file = file_path(Platform::Windows, &l, Target::Applications, "A:B").unwrap();
        assert_eq!(file, l.applications.clone().unwrap().join(format!("{} Instances", crate::DISPLAY_NAME)).join("A-B"));
        assert_eq!(suggested_other(Platform::Windows, &l, "A"), l.desktop.clone().unwrap().join("A.lnk"));
        let none = Locations::of(Platform::Windows, &|_| None, Path::new(""), &|_| None);
        assert!(file_path(Platform::Windows, &none, Target::Desktop, "A").is_err());
    }

    #[test]
    fn deleting_the_instance_deletes_its_shortcuts() {
        let dir = tempfile::tempdir().unwrap();
        let data = Some(dir.path());
        instance(dir.path(), "a", "name=A\n");
        let request = Request { name: "A".into(), icon_key: String::new(), extra_args: Vec::new(), target: Target::Other };
        let file = create_for(Platform::Linux, data, "a", &request, &dir.path().join("menu/A"), Path::new("/bora")).unwrap();
        let bundle = create_for(Platform::MacOs, data, "a", &request, &dir.path().join("menu/A"), Path::new("/bora")).unwrap();
        assert_eq!(crate::manage::shortcut_count(data, "a").unwrap(), 2);
        crate::manage::delete(data, "a").unwrap();
        assert!(!file.exists() && !bundle.exists() && dir.path().join("menu").is_dir());
    }
}
