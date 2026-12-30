//! The settings pages of an instance and of the launcher:
//! `ui/widgets/{MinecraftSettingsWidget,JavaSettingsWidget}.cpp` and
//! `ui/pages/global/{LauncherPage,ProxyPage,APIPage}.cpp`. Only settings that
//! have an effect are listed; the others in a group keep their values.

use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail, ensure};
use bora_auth::{AccountStore, Keychain};
use bora_config::{Flavor, InstanceSettings, SettingsFile, Var, catalog};
use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// Starts a group. `id` is the setting that turns the group on; empty = always on.
    Group,
    Check,
    Text,
    Number(RangeInclusive<i64>),
    /// `NAME=value` lines.
    Variables,
    /// An account's name.
    Account,
    /// Not shown while typing.
    Secret,
    /// The address of a server's folder; empty = the default one.
    Url,
    /// One of these (value, label); the first is the default. The text is the label.
    Choice(&'static [(&'static str, &'static str)]),
}

/// One line of the page.
#[derive(Debug, Clone)]
pub struct Row {
    pub id: &'static str,
    pub label: &'static str,
    pub kind: Kind,
    pub text: String,
    pub checked: bool,
}

const MEMORY: Kind = Kind::Number(8..=1_048_576);
const PIXELS: Kind = Kind::Number(1..=65_536);

const ROWS: &[(Kind, &str, &str)] = &[
    (Kind::Group, "", "General"),
    (Kind::Text, "name", "Name"),
    (Kind::Group, "OverrideMemory", "Memory"),
    (MEMORY, "MinMemAlloc", "Minimum (MiB)"),
    (MEMORY, "MaxMemAlloc", "Maximum (MiB)"),
    // JavaSettingsWidget.ui `lowMemWarningCheckBox` (EnsureAvailableMemory)
    (Kind::Check, "LowMemWarning", "Warn when there is not enough free memory"),
    (Kind::Group, "OverrideJavaArgs", "Java arguments"),
    (Kind::Text, "JvmArgs", "Arguments"),
    (Kind::Group, "OverrideWindow", "Game window"),
    (PIXELS, "MinecraftWinWidth", "Width (pixels)"),
    (PIXELS, "MinecraftWinHeight", "Height (pixels)"),
    // MinecraftSettingsWidget.ui: in the window box, gated by OverrideMiscellaneous too.
    (Kind::Check, "CloseAfterLaunch", "When the game window opens, hide the launcher"),
    (Kind::Check, "QuitAfterGameStop", "When the game window closes, quit the launcher"),
    // MinecraftSettingsWidget.ui `consoleSettingsBox`; the console is a tab here (D-032).
    (Kind::Group, "OverrideConsole", "Console"),
    (Kind::Check, "ShowConsole", "When the game is launched, show the console"),
    (Kind::Check, "ShowConsoleOnError", "When the game crashes, show the console"),
    (Kind::Check, "AutoCloseConsole", "When the game quits, hide the console"),
    (Kind::Group, "UseAccountForInstance", "Account for this instance"),
    (Kind::Account, "InstanceAccountId", "Account"),
    (Kind::Group, "JoinServerOnLaunch", "Join on launch"),
    (Kind::Text, "JoinServerOnLaunchAddress", "Server address"),
    (Kind::Text, "JoinWorldOnLaunch", "or world folder (1.20+)"),
    (Kind::Group, "GlobalDataPacksEnabled", "Global data packs (need a mod)"),
    (Kind::Text, "GlobalDataPacksPath", "Folder (empty = datapacks)"),
    (Kind::Group, "OverrideCommands", "Custom commands"),
    (Kind::Text, "PreLoadCommand", "Before loading"),
    (Kind::Text, "PreLaunchCommand", "Before launch"),
    (Kind::Text, "WrapperCommand", "Wrapper"),
    (Kind::Text, "PostExitCommand", "After exit"),
    (Kind::Group, "OverrideEnv", "Environment variables"),
    (Kind::Variables, "Env", "NAME=value, one per line"),
    (Kind::Group, "OverridePerformance", "Performance"),
    (Kind::Check, "UseDiscreteGpu", "Use discrete GPU"),
    (Kind::Check, "UseZink", "Use Zink"),
    (Kind::Group, "OverrideNativeWorkarounds", "Native libraries"),
    (Kind::Check, "UseNativeGLFW", "Use system GLFW"),
    (Kind::Text, "CustomGLFWPath", "GLFW library path"),
    (Kind::Check, "UseNativeOpenAL", "Use system OpenAL"),
    (Kind::Text, "CustomOpenALPath", "OpenAL library path"),
    (Kind::Group, "OverrideLegacySettings", "Legacy versions"),
    (Kind::Check, "OnlineFixes", "Online fixes (experimental)"),
    (Kind::Group, "OverrideGameTime", "Game time"),
    (Kind::Check, "RecordGameTime", "Record time spent playing"),
];

/// The launcher's settings, after the groups it shares with the instances.
const LAUNCHER_ROWS: &[(Kind, &str, &str)] = &[
    // LauncherPage.ui: "Instance view sorting mode", the double-click box and the icons folder.
    (Kind::Group, "", "Instances"),
    (Kind::Choice(&[("Name", "By name"), ("LastLaunch", "By last launched"), ("Playtime", "By total time played")]), "InstSortMode", "Sort"),
    (Kind::Check, "EditInstanceOnDoubleClick", "Double-click opens the instance's page instead of launching it"),
    // LauncherPage.ui `preferMenuBarCheckBox`
    (Kind::Check, "MenuBarInsteadOfToolBar", "Replace toolbar with menubar"),
    (Kind::Text, "IconsDir", "Instance icons folder"),
    (Kind::Group, "", "Java"),
    (Kind::Text, "JavaPath", "Java executable"),
    (Kind::Check, "IgnoreJavaCompatibility", "Skip the Java compatibility check"),
    (Kind::Check, "AutomaticJavaSwitch", "Choose Java automatically"),
    (Kind::Check, "AutomaticJavaDownload", "Download Java when needed"),
    (Kind::Group, "", "Mods"),
    (Kind::Choice(&[("[]", "All"), (r#"["release"]"#, "Releases"), (r#"["release", "beta"]"#, "Releases and betas")]), "ModUpdateReleaseTypes", "Versions for updates"),
    (Kind::Check, "ModMetadataDisabled", "Do not keep metadata (no updates)"),
    (Kind::Check, "ModDependenciesDisabled", "Do not install dependencies"),
    // LauncherPage.ui (Console box) and AppearanceWidget.ui (console font).
    (Kind::Group, "", "Console"),
    (Kind::Number(10_000..=1_000_000), "ConsoleMaxLines", "Log history limit (lines)"),
    (Kind::Check, "ConsoleOverflowStop", "Stop logging when log overflows"),
    (Kind::Text, "ConsoleFont", "Font"),
    (Kind::Number(5..=16), "ConsoleFontSize", "Font size (points)"),
    (Kind::Group, "", "Downloads"),
    (Kind::Number(1..=1000), "NumberOfConcurrentDownloads", "At the same time"),
    (Kind::Number(0..=1000), "NetworkRetryLimit", "Retries"),
    (Kind::Number(1..=86_400), "RequestTimeout", "Timeout (seconds)"),
    (Kind::Group, "", "Proxy"),
    (Kind::Choice(&[("None", "None"), ("Default", "System"), ("SOCKS5", "SOCKS5"), ("HTTP", "HTTP")]), "ProxyType", "Type"),
    (Kind::Text, "ProxyAddr", "Address"),
    (Kind::Number(0..=65_535), "ProxyPort", "Port"),
    (Kind::Text, "ProxyUser", "User name"),
    (Kind::Secret, "ProxyPass", "Password (stored as plain text)"),
    (Kind::Group, "", "Services (empty = default)"),
    (Kind::Text, "MSAClientIDOverride", "Microsoft client ID"),
    (Kind::Secret, "ModrinthToken", "Modrinth token"),
    // APIPage.ui `flameKey`: there is no default key (D-049).
    (Kind::Secret, "FlameKeyOverride", "CurseForge API key"),
    (Kind::Check, "FallbackMRBlockedMods", "Enable fallback to Modrinth for blocked mods"),
    (Kind::Text, "TechnicClientID", "Technic client ID"),
    (Kind::Text, "UserAgentOverride", "User agent"),
    (Kind::Url, "MetaURLOverride", "Metadata server"),
    (Kind::Url, "ResourceURLOverride", "Assets server"),
    (Kind::Url, "LegacyFMLLibsURLOverride", "Legacy FML libraries server"),
    // APIPage.ui: the paste service in the order of its combo box, and its base URL.
    (Kind::Choice(&[("3", "mclo.gs"), ("0", "0x0.st"), ("2", "paste.gg"), ("1", "hastebin")]), "PastebinType", "Paste service"),
    (Kind::Text, "PastebinCustomAPIBase", "Paste service address"),
];

/// The window group's setting, and the one it also sets.
const WINDOW: &str = "OverrideWindow";
const MISCELLANEOUS: &str = "OverrideMiscellaneous";

/// `JavaSettingsWidget::updateThresholds` for the values typed in a page:
/// the notice under the memory settings, and whether it is red.
pub fn memory_notice(rows: &[Row]) -> Option<(&'static str, bool)> {
    let value = |id: &str| rows.iter().find(|r| r.id == id).and_then(|r| r.text.trim().parse::<u64>().ok());
    crate::lifecycle::memory_notice(value("MinMemAlloc")?, value("MaxMemAlloc")?, crate::lifecycle::total_ram_mib())
}

/// Groups of `ROWS` that only make sense for an instance.
const INSTANCE_ONLY: [&str; 4] = ["", "UseAccountForInstance", "JoinServerOnLaunch", "GlobalDataPacksEnabled"];

/// The lines of a page. The launcher's groups are always on.
fn layout(instance: bool) -> Vec<(Kind, &'static str, &'static str)> {
    if instance {
        return ROWS.to_vec();
    }
    let shared = ROWS.chunk_by(|_, next| next.0 != Kind::Group).filter(|group| !INSTANCE_ONLY.contains(&group[0].1));
    let mut rows: Vec<_> = shared.flatten().chain(LAUNCHER_ROWS).cloned().collect();
    for row in rows.iter_mut().filter(|r| r.0 == Kind::Group) {
        row.1 = "";
    }
    rows
}

struct Open {
    data: crate::Data,
    /// `None` = the launcher's settings.
    inst: Option<InstanceSettings>,
}

fn open(dir: Option<&Path>, instance: Option<&str>) -> Result<Open> {
    let data = crate::open_data(dir)?;
    let inst = match instance {
        Some(id) => {
            let root: PathBuf = crate::find_instance(&data.path, &data.global, id)?;
            Some(InstanceSettings::new(SettingsFile::load(&root.join("instance.cfg"), Flavor::native())?))
        }
        None => None,
    };
    Ok(Open { data, inst })
}

impl Open {
    fn get(&self, id: &str) -> Result<Var> {
        Ok(match &self.inst {
            Some(inst) => inst.get(id, &self.data.global)?,
            None => self.data.global.get(id)?,
        })
    }

    fn set(&mut self, id: &str, value: impl Into<Var>) -> Result<()> {
        match &mut self.inst {
            Some(inst) => inst.set(id, value, &mut self.data.global)?,
            None => self.data.global.set(id, value)?,
        }
        Ok(())
    }

    fn reset(&mut self, id: &str) -> Result<()> {
        match &mut self.inst {
            Some(inst) => inst.reset(id, &mut self.data.global)?,
            None => self.data.global.reset(id)?,
        }
        Ok(())
    }
}

/// The name of the account chosen for the instance, if it still exists.
pub fn account(dir: Option<&Path>, instance: &str) -> Result<Option<String>> {
    account_name(&open(dir, Some(instance))?)
}

fn account_name(open: &Open) -> Result<Option<String>> {
    let id = open.get("InstanceAccountId")?.to_qstring();
    if id.is_empty() {
        return Ok(None);
    }
    let store = AccountStore::open(&open.data.path, Keychain)?;
    Ok(store.find(&id).and_then(|i| store.accounts().nth(i)).map(|a| a.profile.name.clone()))
}

/// What the console of an instance's launch uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Console {
    /// `getConsoleMaxLines` (BaseInstance.cpp).
    pub max_lines: usize,
    /// `shouldStopOnConsoleOverflow`.
    pub overflow_stop: bool,
    pub show: bool,
    pub show_on_error: bool,
    pub auto_close: bool,
    pub font: String,
    /// In points (`QFont(family, pointSize)` in LogPage.cpp).
    pub font_size: i64,
}

/// `QVariant::toInt(&ok)`: `None` when the value is not a number.
fn qt_int(value: &Var) -> Option<i64> {
    match value {
        Var::Int(i) => i32::try_from(*i).ok().map(i64::from),
        Var::Bool(b) => Some(*b as i64),
        Var::Invalid => None,
        other => other.to_qstring().trim().parse::<i32>().ok().map(i64::from),
    }
}

/// The console settings of an instance, or of the launcher (an instance's fall back to the launcher's:
/// `ShowConsole*`/`AutoCloseConsole` are gated by `OverrideConsole`, the
/// limits pass through — BaseInstance.cpp).
pub fn console(dir: Option<&Path>, instance: Option<&str>) -> Result<Console> {
    let open = open(dir, instance)?;
    // getConsoleMaxLines: a value that is not a number is the default. A
    // number below 1 would break Prism's ring buffer; it is the default too (D-032).
    let max_lines = qt_int(&open.get("ConsoleMaxLines")?).filter(|n| *n >= 1).unwrap_or(100_000);
    // LogPage.cpp: "if (!conversionOk) fontSize = 11".
    let font_size = qt_int(&open.data.global.get("ConsoleFontSize")?).unwrap_or(11);
    Ok(Console {
        max_lines: usize::try_from(max_lines).unwrap_or(100_000),
        overflow_stop: open.get("ConsoleOverflowStop")?.to_bool(),
        show: open.get("ShowConsole")?.to_bool(),
        show_on_error: open.get("ShowConsoleOnError")?.to_bool(),
        auto_close: open.get("AutoCloseConsole")?.to_bool(),
        font: open.data.global.get("ConsoleFont")?.to_qstring(),
        font_size,
    })
}

/// The page of an instance, or of the launcher.
pub fn load(dir: Option<&Path>, instance: Option<&str>) -> Result<Vec<Row>> {
    let open = open(dir, instance)?;
    layout(instance.is_some())
        .into_iter()
        .map(|(kind, id, label)| {
            let mut row = Row { id, label, kind, text: String::new(), checked: id.is_empty() };
            if id.is_empty() {
                return Ok(row);
            }
            let value = open.get(id)?;
            match &row.kind {
                // MinecraftSettingsWidget::loadSettings: the window box is on with either override.
                Kind::Group if id == WINDOW => row.checked = value.to_bool() || open.get(MISCELLANEOUS)?.to_bool(),
                Kind::Group | Kind::Check => row.checked = value.to_bool(),
                Kind::Text | Kind::Secret | Kind::Url => row.text = value.to_qstring(),
                Kind::Choice(options) => {
                    let value = value.to_qstring();
                    row.text = options.iter().find(|o| same(o.0, &value)).unwrap_or(&options[0]).1.into();
                }
                Kind::Number(_) => row.text = value.to_int().to_string(),
                Kind::Account => row.text = account_name(&open)?.unwrap_or_default(),
                Kind::Variables => {
                    let variables: Map<String, Value> = serde_json::from_str(&value.to_qstring()).unwrap_or_default();
                    let lines = variables.iter().map(|(name, v)| format!("{name}={}", v.as_str().map_or_else(|| v.to_string(), str::to_owned)));
                    row.text = lines.collect::<Vec<_>>().join("\n");
                }
            }
            Ok(row)
        })
        .collect()
}

/// Lists are equal in any order.
fn same(a: &str, b: &str) -> bool {
    let list = |s: &str| {
        let mut items: Vec<String> = serde_json::from_str(&s.to_lowercase()).ok()?;
        items.sort();
        Some(items)
    };
    a == b || list(a).is_some_and(|a| Some(a) == list(b))
}

/// `APIPage::applySettings`: ends with a slash, and is only insecure on this computer.
fn server(text: &str) -> Result<String> {
    if text.is_empty() {
        return Ok(String::new());
    }
    let mut url = url::Url::parse(text).ok().filter(|u| ["http", "https"].contains(&u.scheme())).with_context(|| format!("\"{text}\" is not a web address"))?;
    if !url.path().ends_with('/') {
        url.set_path(&format!("{}/", url.path()));
    }
    if url.scheme() == "http" && !["localhost", "127.0.0.1", "[::1]"].contains(&url.host_str().unwrap_or_default()) {
        let _ = url.set_scheme("https");
    }
    Ok(url.into())
}

fn variables(text: &str) -> Result<String> {
    let mut map = Map::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (name, value) = line.split_once('=').map(|(n, v)| (n.trim(), v.trim())).filter(|(n, _)| !n.is_empty()).with_context(|| format!("\"{line}\" is not NAME=value"))?;
        map.insert(name.into(), value.into());
    }
    Ok(bora_qtjson::to_compact(&Value::Object(map)))
}

/// What to store, for one row of an active group.
fn value(row: &Row, data: &crate::Data) -> Result<Var> {
    let text = row.text.trim();
    Ok(match &row.kind {
        Kind::Group | Kind::Check => row.checked.into(),
        Kind::Text => text.replace('\n', " ").into(),
        Kind::Number(range) => {
            let number = text.parse::<i64>().ok().filter(|n| range.contains(n));
            number.with_context(|| format!("{} must be a number from {} to {}", row.label, range.start(), range.end()))?.into()
        }
        Kind::Secret => row.text.as_str().into(),
        Kind::Url => server(text)?.into(),
        Kind::Choice(options) => options.iter().find(|o| o.1 == text).unwrap_or(&options[0]).0.into(),
        Kind::Variables => variables(text)?.into(),
        Kind::Account => {
            let store = AccountStore::open(&data.path, Keychain)?;
            let account = store.find(text).and_then(|i| store.accounts().nth(i)).ok_or_else(|| anyhow!("choose an account for this instance, or log in first"))?;
            account.profile.id.clone().into()
        }
    })
}

/// Stores the page. Nothing is changed if a value is not valid.
pub fn save(dir: Option<&Path>, instance: Option<&str>, rows: &[Row]) -> Result<()> {
    let mut open = open(dir, instance)?;
    // Each group's setting, whether it is on, and its values.
    let mut groups = Vec::new();
    for group in rows.chunk_by(|_, next| next.kind != Kind::Group) {
        let [head, fields @ ..] = group else { continue };
        let mut values = Vec::new();
        for row in fields.iter().filter(|_| head.checked) {
            values.push((row.id, value(row, &open.data)?));
        }
        groups.push((head, fields, values));
    }
    let text = |id: &str| rows.iter().find(|r| r.id == id).map(|r| r.text.trim()).unwrap_or_default();
    ensure!(instance.is_none() || !text("name").is_empty(), "the instance needs a name");
    if rows.iter().any(|r| r.id == "JoinServerOnLaunch" && r.checked) && text("JoinServerOnLaunchAddress").is_empty() == text("JoinWorldOnLaunch").is_empty() {
        bail!("to join on launch, enter either a server or a world");
    }

    for (head, fields, mut values) in groups {
        let gated = || catalog::INSTANCE.iter().filter(|s| matches!(s.kind, catalog::InstanceSettingKind::Override { gate, .. } if gate == head.id)).map(|s| s.id);
        // MinecraftSettingsWidget::saveSettings: one box sets both overrides.
        if head.id == WINDOW {
            open.set(MISCELLANEOUS, head.checked)?;
        }
        if !head.checked {
            open.set(head.id, false)?;
            for id in gated().chain(fields.iter().map(|r| r.id)) {
                open.reset(id)?;
            }
            continue;
        }
        if !head.id.is_empty() {
            // Settings that are not listed keep the value they have now.
            for id in gated().filter(|id| fields.iter().all(|r| r.id != *id)) {
                values.push((id, open.get(id)?));
            }
            open.set(head.id, true)?;
        }
        if let [("MinMemAlloc", min), ("MaxMemAlloc", max), ..] = &mut values[..]
            && min.to_int() > max.to_int()
        {
            std::mem::swap(min, max);
        }
        for (id, value) in values {
            open.set(id, value)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_override_and_inherit() {
        let dir = tempfile::tempdir().unwrap();
        let (data, root) = (Some(dir.path()), dir.path().join("instances/a"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("mmc-pack.json"), r#"{"formatVersion":1,"components":[]}"#).unwrap();
        // A launch leaves inherited values in the file; PermGen is an old one.
        std::fs::write(root.join("instance.cfg"), "[General]\nConfigVersion=1.3\nInstanceType=OneSix\nname=A\nPermGen=64\nnotes=mine\n").unwrap();
        std::fs::write(dir.path().join("prismlauncher.cfg"), "[General]\nConfigVersion=1.3\nMaxMemAlloc=3000\nPermGen=200\n").unwrap();
        let get = |id: &str| {
            open(data, Some("a")).unwrap().get(id).unwrap().to_qstring()
        };
        let edit = |changes: &[(&str, &str)]| {
            let mut rows = load(data, Some("a")).unwrap();
            for (id, text) in changes {
                let row = rows.iter_mut().find(|r| r.id == *id).unwrap();
                match row.kind {
                    Kind::Group | Kind::Check => row.checked = *text == "true",
                    _ => row.text = (*text).into(),
                }
            }
            save(data, Some("a"), &rows)
        };

        let memory = [("OverrideMemory", "true"), ("MinMemAlloc", "5000"), ("MaxMemAlloc", "1000")];
        edit(&[&memory[..], &[("name", "B"), ("OverrideEnv", "true"), ("Env", "B = 2=3\n\nA=1")]].concat()).unwrap();
        assert_eq!([get("MinMemAlloc"), get("MaxMemAlloc"), get("PermGen")], ["1000", "5000", "200"]);
        assert_eq!([get("name"), get("notes"), get("Env")], ["B", "mine", r#"{"A":"1","B":"2=3"}"#]);
        assert_eq!(load(data, Some("a")).unwrap().iter().find(|r| r.id == "Env").unwrap().text, "A=1\nB=2=3");

        // Invalid values change nothing.
        let before = std::fs::read(root.join("instance.cfg")).unwrap();
        for bad in [
            &[("name", " ")][..],
            &[("name", "C"), ("MaxMemAlloc", "lots")],
            &[("name", "C"), ("Env", "novalue")],
            &[("name", "C"), ("UseAccountForInstance", "true")],
            &[("name", "C"), ("JoinServerOnLaunch", "true")],
        ] {
            assert!(edit(bad).is_err(), "{bad:?}");
        }
        assert_eq!(std::fs::read(root.join("instance.cfg")).unwrap(), before);

        edit(&[("OverrideMemory", "false"), ("JoinServerOnLaunch", "true"), ("JoinServerOnLaunchAddress", "example.org")]).unwrap();
        assert_eq!([get("MaxMemAlloc"), get("JoinServerOnLaunchAddress")], ["3000", "example.org"]);
        edit(&[("JoinServerOnLaunch", "false")]).unwrap();
        assert_eq!(get("JoinServerOnLaunchAddress"), "");
        assert_eq!(std::fs::read_to_string(dir.path().join("prismlauncher.cfg")).unwrap().matches("MaxMemAlloc=3000").count(), 1);
    }

    // MinecraftSettingsWidget: the window box writes OverrideWindow and
    // OverrideMiscellaneous (CloseAfterLaunch, QuitAfterGameStop); either turns it on.
    #[test]
    fn window_box_has_the_miscellaneous_settings() {
        let dir = tempfile::tempdir().unwrap();
        let (data, root) = (Some(dir.path()), dir.path().join("instances/a"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("mmc-pack.json"), r#"{"formatVersion":1,"components":[]}"#).unwrap();
        std::fs::write(root.join("instance.cfg"), "[General]\nConfigVersion=1.3\nInstanceType=OneSix\nname=A\nOverrideMiscellaneous=true\nQuitAfterGameStop=true\n").unwrap();
        std::fs::write(dir.path().join("prismlauncher.cfg"), "[General]\nConfigVersion=1.3\nCloseAfterLaunch=true\n").unwrap();
        let get = |id: &str| open(data, Some("a")).unwrap().get(id).unwrap().to_qstring();
        let mut rows = load(data, Some("a")).unwrap();
        let checked = |rows: &[Row], id: &str| rows.iter().find(|r| r.id == id).unwrap().checked;
        assert_eq!([checked(&rows, "OverrideWindow"), checked(&rows, "QuitAfterGameStop"), checked(&rows, "CloseAfterLaunch")], [true, true, true]);
        rows.iter_mut().find(|r| r.id == "QuitAfterGameStop").unwrap().checked = false;
        assert!(checked(&rows, "LowMemWarning"));
        save(data, Some("a"), &rows).unwrap();
        assert_eq!([get("OverrideWindow"), get("OverrideMiscellaneous"), get("CloseAfterLaunch"), get("QuitAfterGameStop")], ["true", "true", "true", "false"]);
        rows.iter_mut().find(|r| r.id == "QuitAfterGameStop").unwrap().checked = true;
        rows.iter_mut().find(|r| r.id == "OverrideWindow").unwrap().checked = false;
        save(data, Some("a"), &rows).unwrap();
        // The launcher's value again.
        assert_eq!([get("OverrideWindow"), get("OverrideMiscellaneous"), get("CloseAfterLaunch"), get("QuitAfterGameStop")], ["false", "false", "true", "false"]);
        let text = std::fs::read_to_string(root.join("instance.cfg")).unwrap();
        assert!(!text.contains("QuitAfterGameStop="), "{text}");
        // The memory notice follows the typed values.
        let mut rows = load(data, Some("a")).unwrap();
        for (id, v) in [("MinMemAlloc", "4096"), ("MaxMemAlloc", "1024")] {
            rows.iter_mut().find(|r| r.id == id).unwrap().text = v.into();
        }
        if crate::lifecycle::total_ram_mib() > 2048 {
            assert_eq!(memory_notice(&rows), Some(("Your maximum memory allocation is below the minimum memory allocation.", false)));
        }
        rows.iter_mut().find(|r| r.id == "MaxMemAlloc").unwrap().text = "x".into();
        assert_eq!(memory_notice(&rows), None);
    }

    #[test]
    fn console_settings() {
        let dir = tempfile::tempdir().unwrap();
        let (data, root) = (Some(dir.path()), dir.path().join("instances/a"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("mmc-pack.json"), r#"{"formatVersion":1,"components":[]}"#).unwrap();
        let write = |global: &str, inst: &str| {
            std::fs::write(dir.path().join("prismlauncher.cfg"), format!("[General]\nConfigVersion=1.3\n{global}")).unwrap();
            std::fs::write(root.join("instance.cfg"), format!("[General]\nConfigVersion=1.3\nInstanceType=OneSix\nname=A\n{inst}")).unwrap();
        };
        // The defaults registered in Application.cpp.
        write("", "");
        let defaults = Console { max_lines: 100_000, overflow_stop: true, show: false, show_on_error: true, auto_close: false, font: "Monospace".into(), font_size: 11 };
        assert_eq!(console(data, Some("a")).unwrap(), defaults);
        // Without OverrideConsole the instance's values are ignored; the limits pass through.
        write("ShowConsole=true\nConsoleMaxLines=20000\nConsoleOverflowStop=false\nConsoleFont=Mono X\nConsoleFontSize=14\n", "AutoCloseConsole=true\n");
        let c = console(data, Some("a")).unwrap();
        assert_eq!((c.show, c.auto_close, c.max_lines, c.overflow_stop, c.font.as_str(), c.font_size), (true, false, 20_000, false, "Mono X", 14));
        assert_eq!(console(data, None).unwrap(), Console { auto_close: false, ..c });
        write("ShowConsole=true\n", "OverrideConsole=true\nShowConsole=false\nShowConsoleOnError=false\nAutoCloseConsole=true\n");
        let c = console(data, Some("a")).unwrap();
        assert_eq!((c.show, c.show_on_error, c.auto_close), (false, false, true));
        // getConsoleMaxLines: not a number -> the default.
        write("ConsoleMaxLines=lots\nConsoleFontSize=big\n", "");
        let c = console(data, Some("a")).unwrap();
        assert_eq!((c.max_lines, c.font_size), (100_000, 11));
    }

    #[test]
    fn launcher_settings() {
        let dir = tempfile::tempdir().unwrap();
        let data = Some(dir.path());
        std::fs::write(dir.path().join("prismlauncher.cfg"), "[General]\nConfigVersion=1.3\nModUpdateReleaseTypes=\"[\\\"beta\\\",\\\"release\\\"]\"\n").unwrap();
        let get = |id: &str| open(data, None).unwrap().get(id).unwrap().to_qstring();
        let mut rows = load(data, None).unwrap();
        assert!(rows.iter().all(|r| r.kind != Kind::Group || (r.id.is_empty() && r.checked)));
        assert!(rows.iter().all(|r| r.id != "name" && r.kind != Kind::Account));
        let mut edit = |id: &str, text: &str| {
            let row = rows.iter_mut().find(|r| r.id == id).unwrap();
            let old = std::mem::replace(&mut row.text, text.into());
            (old, save(data, None, &rows))
        };

        let (old, saved) = edit("ModUpdateReleaseTypes", "Releases");
        saved.unwrap();
        assert_eq!((old.as_str(), get("ModUpdateReleaseTypes").as_str()), ("Releases and betas", r#"["release"]"#));
        edit("ProxyType", "SOCKS5").1.unwrap();
        edit("ProxyPass", " a b ").1.unwrap();
        assert_eq!([get("ProxyType"), get("ProxyPass")], ["SOCKS5", " a b "]);
        for (text, stored) in [("http://meta.example/v1", "https://meta.example/v1/"), ("http://localhost:80/x", "http://localhost/x/"), ("", "")] {
            edit("MetaURLOverride", text).1.unwrap();
            assert_eq!(get("MetaURLOverride"), stored);
        }
        assert!(edit("MetaURLOverride", "meta").1.is_err());
        edit("MetaURLOverride", "").1.unwrap();
        assert_eq!(edit("PastebinType", "paste.gg").0, "mclo.gs");
        edit("PastebinCustomAPIBase", "https://paste.example").1.unwrap();
        assert_eq!(crate::paste::service(data).unwrap(), crate::paste::Service { kind: crate::paste::PasteType::PasteGG, base: "https://paste.example".into() });
    }
}
