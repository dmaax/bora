//! The first-run setup wizard (CFG-10): port of `Application::createSetupWizard`
//! (which pages are shown, in which order, and what is written before the wizard
//! appears) and of what each page saves: the `validatePage` of
//! `ui/setupwizard/{Language,Java,AutoJava,Paste,Theme,Login}WizardPage.cpp`, and
//! `ui/widgets/JavaWizardWidget.cpp` (`validate`, `updateThresholds`).
//!
//! The GUI (`apps/gui/src/setup_wizard.rs`) shows the pages; everything that
//! decides or writes something is here.

use std::path::{Path, PathBuf};

use anyhow::Result;
use bora_config::GlobalSettings;

use crate::paste::PasteType;

/// `BuildConfig.JAVA_DOWNLOADER_ENABLED`. Bora downloads Java (`AutomaticJavaDownload`,
/// D-022), as Prism does when built with `Launcher_ENABLE_JAVA_DOWNLOADER` (the
/// default on Windows and macOS; Linux packagers opt in) — D-045.
pub const JAVA_DOWNLOADER_ENABLED: bool = true;

/// A page of the wizard, in the order `createSetupWizard` adds them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    /// `LanguageWizardPage`: `Language` is empty.
    Language,
    /// `JavaWizardPage`: no usable Java and no automatic downloads.
    Java,
    /// `AutoJavaWizardPage`: never asked about automatic Java downloads.
    AutoJava,
    /// `PasteWizardPage`: the old `PastebinURL` setting is still there.
    Paste,
    /// `ThemeWizardPage`: the theme or the icon theme does not exist.
    Theme,
    /// `LoginWizardPage`: no account owns Minecraft.
    Login,
}

/// What `createSetupWizard` asks of the system besides the settings.
pub struct Host<'a> {
    /// `QHostInfo::localHostName`
    pub host_name: &'a str,
    /// `BuildConfig.JAVA_DOWNLOADER_ENABLED`
    pub java_downloader: bool,
    /// `Application::SupportsMSA`: a Microsoft client ID is configured.
    pub supports_msa: bool,
    /// `AccountList::anyAccountIsValid`: some account owns Minecraft.
    pub any_account_valid: bool,
    /// `!FS::ResolveExecutable(path).isNull()`
    pub resolves: &'a dyn Fn(&str) -> bool,
    /// `ThemeManager::isValidApplicationTheme`
    pub valid_theme: &'a dyn Fn(&str) -> bool,
    /// `ThemeManager::isValidIconTheme`
    pub valid_icon_theme: &'a dyn Fn(&str) -> bool,
}

/// What `createSetupWizard` decided.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Plan {
    /// Empty: no wizard.
    pub pages: Vec<Page>,
    /// `!validWidgets`: `ApplicationTheme` gets a default before the wizard is shown.
    pub default_theme: bool,
    /// `!validIcons`: `IconTheme` gets a default before the wizard is shown.
    pub default_icons: bool,
}

/// `createSetupWizard` up to `SetupWizard setupWizard`: which pages are needed.
/// Like Prism, this records the host name (`LastHostname`) when it changed and
/// the Java question was reached.
pub fn plan(global: &mut GlobalSettings, host: &Host) -> Result<Plan> {
    let java_required = (|| -> Result<bool> {
        if host.java_downloader && global.get("AutomaticJavaDownload")?.to_bool() {
            return Ok(false);
        }
        if global.get("IgnoreJavaWizard")?.to_bool() {
            return Ok(false);
        }
        if host.host_name != global.get("LastHostname")?.to_qstring() {
            global.set("LastHostname", host.host_name)?;
            return Ok(true);
        }
        Ok(!(host.resolves)(&global.get("JavaPath")?.to_qstring()))
    })()?;
    let ask_java = host.java_downloader
        && !java_required
        && !global.get("AutomaticJavaDownload")?.to_bool()
        && !global.get("AutomaticJavaSwitch")?.to_bool()
        && !global.get("UserAskedAboutAutomaticJavaDownload")?.to_bool();
    let language_required = global.get("Language")?.to_qstring().is_empty();
    // `settings()->get("PastebinURL") != ""`
    let paste_required = !global.get("PastebinURL")?.to_qstring().is_empty();
    let valid_widgets = (host.valid_theme)(&global.get("ApplicationTheme")?.to_qstring());
    let valid_icons = (host.valid_icon_theme)(&global.get("IconTheme")?.to_qstring());
    let login = !host.any_account_valid && host.supports_msa;
    let theme_required = !valid_widgets || !valid_icons;

    let mut pages = Vec::new();
    if language_required {
        pages.push(Page::Language);
    }
    if java_required {
        pages.push(Page::Java);
    } else if ask_java {
        pages.push(Page::AutoJava);
    }
    if paste_required {
        pages.push(Page::Paste);
    }
    if theme_required {
        pages.push(Page::Theme);
    }
    if login {
        pages.push(Page::Login);
    }
    Ok(Plan { default_theme: !pages.is_empty() && !valid_widgets, default_icons: !pages.is_empty() && !valid_icons, pages })
}

/// "set default theme after going into theme wizard": the defaults Prism writes
/// for invalid themes before it shows the wizard. `dark` = the system's colour
/// scheme is dark. The Breeze icons Prism picks under Qt's Breeze style are never
/// chosen: there is no Qt style here.
pub fn write_default_themes(global: &mut GlobalSettings, plan: &Plan, dark: bool) -> Result<()> {
    if plan.default_icons {
        global.set("IconTheme", if dark { "flat_white" } else { "flat" })?;
    }
    if plan.default_theme {
        let style = if cfg!(target_os = "linux") {
            "system"
        } else if dark {
            "dark"
        } else {
            "bright"
        };
        global.set("ApplicationTheme", style)?;
    }
    Ok(())
}

/// `QHostInfo::localHostName`: `gethostname` on Unix (what the kernel reports on
/// Linux), the computer name on Windows.
pub fn host_name() -> String {
    let from_file = |p: &str| std::fs::read_to_string(p).ok().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
    from_file("/proc/sys/kernel/hostname")
        .or_else(|| std::env::var("COMPUTERNAME").ok())
        .or_else(|| std::env::var("HOSTNAME").ok())
        .or_else(|| from_file("/etc/hostname"))
        .unwrap_or_default()
}

/// `FS::ResolveExecutable`: a name without `/` is looked up in `PATH`, anything
/// else relative to the data directory (Prism's working directory); it must be an
/// executable file.
pub fn resolve_executable(data: &Path, path: &str) -> Option<PathBuf> {
    if path.is_empty() {
        return None;
    }
    if !path.contains('/') && !Path::new(path).is_absolute() {
        return crate::tools::find_executable(path, std::env::var_os("PATH").as_deref());
    }
    let full = data.join(path);
    (full.is_file() && crate::tools::is_executable(&full)).then_some(full)
}

/// `!FS::ResolveExecutable(path).isNull()`
pub fn resolves(data: &Path, path: &str) -> bool {
    resolve_executable(data, path).is_some()
}

/// `createSetupWizard` on this data directory: which pages are needed. Run it
/// before anything can set `Language` (the translations index, D-045); then
/// [`default_themes`] once the system's colour scheme is known.
pub fn start(dir: Option<&Path>) -> Result<Plan> {
    let mut data = crate::open_data(dir)?;
    let themes = crate::themes::themes(&data.path);
    let icons = crate::themes::icon_themes(&data.path);
    let supports_msa = bora_auth::msa_client_id(&data.global.get("MSAClientIDOverride")?.to_qstring()).is_some();
    let any_account_valid = match bora_auth::AccountStore::open(&data.path, bora_auth::Keychain) {
        Ok(store) => store.accounts().any(|a| a.owns_minecraft()),
        Err(e) => {
            eprintln!("Setup wizard: the accounts could not be read: {e}");
            false
        }
    };
    let root = data.path.clone();
    let host_name = host_name();
    let host = Host {
        host_name: &host_name,
        java_downloader: JAVA_DOWNLOADER_ENABLED,
        supports_msa,
        any_account_valid,
        resolves: &|p| resolves(&root, p),
        valid_theme: &|id| !id.is_empty() && themes.iter().any(|t| t.id == id),
        valid_icon_theme: &|id| !id.is_empty() && icons.iter().any(|t| t.id == id),
    };
    plan(&mut data.global, &host)
}

/// [`write_default_themes`] on this data directory.
pub fn default_themes(dir: Option<&Path>, plan: &Plan, dark: bool) -> Result<()> {
    write_default_themes(&mut crate::open_data(dir)?.global, plan, dark)
}

/// `LanguageWizardPage::validatePage`
pub fn save_language(dir: Option<&Path>, key: &str) -> Result<()> {
    crate::translations::set_language(dir, key)
}

/// `AutoJavaWizardPage::validatePage`: "Enable Auto-Download" (`enable`) or
/// "Disable Auto-Download".
pub fn save_auto_java(global: &mut GlobalSettings, enable: bool) -> Result<()> {
    if enable {
        global.set("AutomaticJavaSwitch", true)?;
        global.set("AutomaticJavaDownload", true)?;
    }
    global.set("UserAskedAboutAutomaticJavaDownload", true)?;
    Ok(())
}

/// `PasteWizardPage::validatePage`: "Use new default service", or "Keep previous
/// settings" (`keep`): 0x0.st with the old URL as its base unless it is the default one.
pub fn save_paste(global: &mut GlobalSettings, keep: bool) -> Result<()> {
    let previous = global.get("PastebinURL")?.to_qstring();
    global.reset("PastebinURL")?;
    if keep {
        let null_pointer = PasteType::NullPointer;
        global.set("PastebinType", null_pointer as i64)?;
        if previous != null_pointer.default_base() {
            global.set("PastebinCustomAPIBase", previous)?;
        }
    }
    Ok(())
}

/// `JavaWizardWidget::JavaStatus`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum JavaStatus {
    #[default]
    NotSet,
    Pending,
    Good,
    DoesNotExist,
    DoesNotStart,
    ReturnedInvalidData,
}

/// `JavaWizardWidget::ValidationStatus`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Validation {
    /// Stay on the page.
    Bad,
    /// Save everything but the Java path.
    JavaBad,
    AllOk,
}

/// The question `JavaWizardWidget::validate` asks before going on without a
/// working Java (Yes / No / Help).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub title: &'static str,
    /// Prism's source text; `%1` is the launcher's name.
    pub text: &'static str,
}

/// `QUESTION_32_BIT` and `QUESTION_NO_JAVA` texts (context `JavaWizardWidget`).
pub const QUESTION_32_BIT: Question = Question {
    title: "32-bit Java detected",
    text: "You selected a 32-bit installation of Java, but allocated more than 2048MiB as maximum memory.\n%1 will not be able to start Minecraft.\nDo you wish to proceed?\n\nYou can change the Java version in the settings later.\n",
};
pub const QUESTION_NO_JAVA: Question = Question {
    title: "No Java version selected",
    text: "You either didn't select a Java version or selected one that does not work.\n%1 will not be able to start Minecraft.\nDo you wish to proceed without a functional version of Java?\n\nYou can change the Java version in the settings later.\n",
};

/// The outcome of `JavaWizardWidget::validate`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    Done(Validation),
    /// Yes = `JavaBad`, No or Help = `Bad` (Help also opens the `java-wizard` help page).
    Ask(Question),
}

/// `JavaWizardWidget::validate`. `auto_download`: "Auto-download Mojang Java" is
/// checked; `bits_32`: the last check reported a 32-bit Java (`mojangPlatform == "32"`).
pub fn validate(status: JavaStatus, auto_download: bool, bits_32: bool, max_heap: i64) -> Check {
    match status {
        JavaStatus::Pending => Check::Done(Validation::Bad),
        JavaStatus::Good => Check::Done(Validation::AllOk),
        _ if JAVA_DOWNLOADER_ENABLED && auto_download => Check::Done(Validation::JavaBad),
        _ if bits_32 && max_heap > 2048 => Check::Ask(QUESTION_32_BIT),
        _ => Check::Ask(QUESTION_NO_JAVA),
    }
}

/// What the Java page holds when it is validated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JavaPage {
    pub auto_detect: bool,
    pub auto_download: bool,
    pub java_path: String,
    /// The two spin boxes, in either order.
    pub min_mem: i64,
    pub max_mem: i64,
    /// `Some` when the PermGen box is shown (the chosen Java needs it).
    pub perm_gen: Option<i64>,
}

impl JavaPage {
    /// `JavaWizardWidget::initialize`: the memory settings, both boxes checked.
    pub fn initial(global: &GlobalSettings) -> Result<JavaPage> {
        Ok(JavaPage {
            auto_detect: true,
            auto_download: JAVA_DOWNLOADER_ENABLED,
            java_path: String::new(),
            min_mem: global.get("MinMemAlloc")?.to_int(),
            max_mem: global.get("MaxMemAlloc")?.to_int(),
            perm_gen: None,
        })
    }

    /// `minHeapSize`
    pub fn min_heap(&self) -> i64 {
        self.min_mem.min(self.max_mem)
    }

    /// `maxHeapSize`
    pub fn max_heap(&self) -> i64 {
        self.min_mem.max(self.max_mem)
    }
}

/// `JavaWizardPage::validatePage` once `validate` (and its question) gave
/// `result`: `false` = stay on the page.
pub fn save_java(global: &mut GlobalSettings, page: &JavaPage, result: Validation) -> Result<bool> {
    global.set("AutomaticJavaSwitch", page.auto_detect)?;
    global.set("AutomaticJavaDownload", JAVA_DOWNLOADER_ENABLED && page.auto_download)?;
    global.set("UserAskedAboutAutomaticJavaDownload", true)?;
    if result == Validation::Bad {
        return Ok(false);
    }
    if result == Validation::AllOk {
        global.set("JavaPath", page.java_path.as_str())?;
    }
    global.set("MinMemAlloc", page.min_heap())?;
    global.set("MaxMemAlloc", page.max_heap())?;
    match page.perm_gen {
        Some(size) => global.set("PermGen", size)?,
        None => global.reset("PermGen")?,
    }
    Ok(true)
}

/// The icon next to the maximum memory (`status-good`, `status-yellow`, `status-bad`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Good,
    Warning,
    Bad,
}

/// `JavaWizardWidget::updateThresholds`: the icon and its tool tip (context
/// `JavaWizardWidget`; empty = none). `available`: the system's memory in MiB.
pub fn memory_level(min: i64, max: i64, available: u64, auto_download: bool, bits_64: bool) -> (Level, &'static str) {
    let max_u = max.max(0) as u64;
    if max_u >= available {
        (Level::Bad, "Your maximum memory allocation exceeds your system memory capacity.")
    } else if max_u * 10 > available * 9 {
        (Level::Warning, "Your maximum memory allocation approaches your system memory capacity.")
    } else if max < min {
        (Level::Warning, "Your maximum memory allocation is smaller than the minimum value")
    } else if JAVA_DOWNLOADER_ENABLED && auto_download {
        (Level::Good, "")
    } else if max > 2048 && !bits_64 {
        (Level::Bad, "You are exceeding the maximum allocation supported by 32-bit installations of Java.")
    } else {
        (Level::Good, "")
    }
}

/// `HardwareInfo::totalRamMiB`
pub fn total_ram_mib() -> u64 {
    crate::total_ram_mib()
}

/// `open_data` for the pages that write global settings.
pub fn with_settings<R>(dir: Option<&Path>, f: impl FnOnce(&mut GlobalSettings) -> Result<R>) -> Result<R> {
    f(&mut crate::open_data(dir)?.global)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(cfg: &str) -> (tempfile::TempDir, crate::Data) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("prismlauncher.cfg"), format!("[General]\nConfigVersion=1.3\n{cfg}")).unwrap();
        let data = crate::open_data(Some(dir.path())).unwrap();
        (dir, data)
    }

    fn cfg(dir: &tempfile::TempDir) -> String {
        std::fs::read_to_string(dir.path().join("prismlauncher.cfg")).unwrap()
    }

    struct Facts {
        host_name: &'static str,
        java_downloader: bool,
        supports_msa: bool,
        any_account_valid: bool,
        java_resolves: bool,
    }

    const FACTS: Facts = Facts { host_name: "box", java_downloader: true, supports_msa: false, any_account_valid: false, java_resolves: true };

    fn pages(global: &mut GlobalSettings, f: &Facts) -> Plan {
        let builtin_themes = ["system", "dark", "bright"];
        let builtin_icons = ["pe_colored", "pe_light", "pe_dark", "pe_blue", "breeze_light", "breeze_dark", "flat", "flat_white", "multimc"];
        let host = Host {
            host_name: f.host_name,
            java_downloader: f.java_downloader,
            supports_msa: f.supports_msa,
            any_account_valid: f.any_account_valid,
            resolves: &|p| !p.is_empty() && f.java_resolves,
            valid_theme: &|id| builtin_themes.contains(&id),
            valid_icon_theme: &|id| builtin_icons.contains(&id),
        };
        plan(global, &host).unwrap()
    }

    /// The settings `tests/parity/write-common.sh` gives Prism 12.0.0 so that no
    /// wizard appears in the oracle runs (with an MSA account that owns Minecraft).
    const ORACLE: &str = "ApplicationTheme=system\nAutomaticJavaDownload=false\nAutomaticJavaSwitch=false\nIconTheme=flat\nIgnoreJavaWizard=true\nJavaPath=/opt/bora/fakejava\nLanguage=en_US\nUserAskedAboutAutomaticJavaDownload=true\n";

    #[test]
    fn the_oracle_settings_show_no_wizard() {
        let (dir, mut d) = data(ORACLE);
        let before = cfg(&dir);
        let plan = pages(&mut d.global, &Facts { supports_msa: true, any_account_valid: true, ..FACTS });
        assert_eq!(plan, Plan::default());
        // Nothing written: IgnoreJavaWizard stops before LastHostname.
        assert_eq!(cfg(&dir), before);
        // Without the account, the login page.
        assert_eq!(pages(&mut d.global, &Facts { supports_msa: true, ..FACTS }).pages, [Page::Login]);
        // No client ID: no Microsoft login at all.
        assert_eq!(pages(&mut d.global, &FACTS).pages, []);
    }

    #[test]
    fn a_new_data_directory_asks_for_language_and_theme() {
        // JavaPath is empty, so AutomaticJavaDownload defaults to on: no Java page.
        let (_dir, mut d) = data("");
        let plan = pages(&mut d.global, &Facts { supports_msa: true, ..FACTS });
        assert_eq!(plan.pages, [Page::Language, Page::Theme, Page::Login]);
        assert!(plan.default_theme && plan.default_icons);
        // A build without the Java downloader asks for Java instead.
        let plan = pages(&mut d.global, &Facts { java_downloader: false, ..FACTS });
        assert_eq!(plan.pages, [Page::Language, Page::Java, Page::Theme]);
    }

    #[test]
    fn java_is_asked_for_on_a_new_host_or_without_a_working_java() {
        let (dir, mut d) = data("AutomaticJavaDownload=false\nJavaPath=/usr/bin/java\nLanguage=en_US\nApplicationTheme=dark\nIconTheme=flat\n");
        let plan = pages(&mut d.global, &FACTS);
        assert_eq!(plan.pages, [Page::Java]);
        // Same host, Java works, never asked (a JavaPath turns AutomaticJavaSwitch off by default).
        assert_eq!(pages(&mut d.global, &FACTS).pages, [Page::AutoJava]);
        d.global.set("UserAskedAboutAutomaticJavaDownload", true).unwrap();
        assert!(!plan.default_theme && !plan.default_icons);
        assert!(cfg(&dir).contains("LastHostname=box\n"), "{}", cfg(&dir));
        // Same host, Java works: nothing; the host name is not written again.
        assert_eq!(pages(&mut d.global, &FACTS).pages, []);
        // Same host, Java gone.
        assert_eq!(pages(&mut d.global, &Facts { java_resolves: false, ..FACTS }).pages, [Page::Java]);
        // IgnoreJavaWizard: never, and the host name is not recorded.
        d.global.set("IgnoreJavaWizard", true).unwrap();
        assert_eq!(pages(&mut d.global, &Facts { host_name: "other", java_resolves: false, ..FACTS }).pages, []);
        assert!(cfg(&dir).contains("LastHostname=box\n"));
    }

    #[test]
    fn the_automatic_java_question_is_asked_once() {
        let (_dir, mut d) = data("AutomaticJavaDownload=false\nAutomaticJavaSwitch=false\nIgnoreJavaWizard=true\nJavaPath=/usr/bin/java\nLanguage=en_US\nApplicationTheme=dark\nIconTheme=flat\n");
        assert_eq!(pages(&mut d.global, &FACTS).pages, [Page::AutoJava]);
        // Not in a build without the downloader.
        assert_eq!(pages(&mut d.global, &Facts { java_downloader: false, ..FACTS }).pages, []);
        // "Disable Auto-Download": only remembered as asked.
        save_auto_java(&mut d.global, false).unwrap();
        assert!(!d.global.get("AutomaticJavaDownload").unwrap().to_bool());
        assert_eq!(pages(&mut d.global, &FACTS).pages, []);
        // "Enable Auto-Download"
        save_auto_java(&mut d.global, true).unwrap();
        assert!(d.global.get("AutomaticJavaSwitch").unwrap().to_bool() && d.global.get("AutomaticJavaDownload").unwrap().to_bool());
    }

    #[test]
    fn every_page_in_prism_order() {
        let (_dir, mut d) = data("AutomaticJavaDownload=false\nPastebinURL=https://paste.example/\nIconTheme=gone\n");
        let plan = pages(&mut d.global, &Facts { supports_msa: true, java_resolves: false, ..FACTS });
        assert_eq!(plan.pages, [Page::Language, Page::Java, Page::Paste, Page::Theme, Page::Login]);
        assert!(plan.default_theme && plan.default_icons);
    }

    #[test]
    fn invalid_themes_get_defaults_before_the_wizard() {
        let (dir, mut d) = data("Language=en_US\nApplicationTheme=dark\nIconTheme=gone\n");
        let plan = pages(&mut d.global, &FACTS);
        assert_eq!(plan.pages, [Page::Theme]);
        assert!(!plan.default_theme && plan.default_icons);
        write_default_themes(&mut d.global, &plan, true).unwrap();
        assert!(cfg(&dir).contains("IconTheme=flat_white\n") && cfg(&dir).contains("ApplicationTheme=dark\n"));
        write_default_themes(&mut d.global, &Plan { pages: vec![Page::Theme], default_theme: true, default_icons: true }, false).unwrap();
        let theme = if cfg!(target_os = "linux") { "system" } else { "bright" };
        assert!(cfg(&dir).contains("IconTheme=flat\n") && cfg(&dir).contains(&format!("ApplicationTheme={theme}\n")));
    }

    #[test]
    fn the_paste_page_moves_the_old_url() {
        // "Use new default service"
        let (dir, mut d) = data("PastebinURL=https://paste.example\n");
        save_paste(&mut d.global, false).unwrap();
        assert!(!cfg(&dir).contains("Pastebin"), "{}", cfg(&dir));
        // "Keep previous settings": 0x0.st with the old URL as its base…
        d.global.set("PastebinURL", "https://paste.example").unwrap();
        save_paste(&mut d.global, true).unwrap();
        let text = cfg(&dir);
        assert!(!text.contains("PastebinURL") && text.contains("PastebinType=0\n") && text.contains("PastebinCustomAPIBase=https://paste.example\n"), "{text}");
        // …unless it was 0x0.st's own.
        let (dir, mut d) = data("PastebinURL=https://0x0.st\n");
        save_paste(&mut d.global, true).unwrap();
        let text = cfg(&dir);
        assert!(text.contains("PastebinType=0\n") && !text.contains("PastebinCustomAPIBase") && !text.contains("PastebinURL"), "{text}");
    }

    #[test]
    fn java_validation_follows_the_widget() {
        use JavaStatus::*;
        assert_eq!(validate(Good, false, false, 4096), Check::Done(Validation::AllOk));
        assert_eq!(validate(Pending, true, false, 4096), Check::Done(Validation::Bad));
        // Downloads on: going on without a Java is fine.
        for status in [NotSet, DoesNotExist, DoesNotStart, ReturnedInvalidData] {
            assert_eq!(validate(status, true, false, 4096), Check::Done(Validation::JavaBad));
            assert_eq!(validate(status, false, false, 4096), Check::Ask(QUESTION_NO_JAVA));
        }
        assert_eq!(validate(DoesNotStart, false, true, 4096), Check::Ask(QUESTION_32_BIT));
        assert_eq!(validate(DoesNotStart, false, true, 2048), Check::Ask(QUESTION_NO_JAVA));
    }

    #[test]
    fn the_java_page_saves_what_it_was_allowed_to() {
        let (dir, mut d) = data("PermGen=256\n");
        let mut page = JavaPage::initial(&d.global).unwrap();
        assert_eq!((page.auto_detect, page.auto_download, page.min_mem), (true, true, 512));
        page.java_path = "/usr/bin/java".into();
        (page.min_mem, page.max_mem) = (2048, 1024);
        // Bad: only the automatic switches.
        assert!(!save_java(&mut d.global, &page, Validation::Bad).unwrap());
        let text = cfg(&dir);
        assert!(text.contains("AutomaticJavaSwitch=true\n") && text.contains("AutomaticJavaDownload=true\n") && text.contains("UserAskedAboutAutomaticJavaDownload=true\n"));
        assert!(!text.contains("JavaPath") && !text.contains("MinMemAlloc"), "{text}");
        // JavaBad: memory too, in the right order; PermGen reset when not shown.
        assert!(save_java(&mut d.global, &page, Validation::JavaBad).unwrap());
        let text = cfg(&dir);
        assert!(text.contains("MinMemAlloc=1024\n") && text.contains("MaxMemAlloc=2048\n") && !text.contains("PermGen") && !text.contains("JavaPath"), "{text}");
        // AllOk: the path as well.
        page.perm_gen = Some(128);
        page.auto_detect = false;
        page.auto_download = false;
        assert!(save_java(&mut d.global, &page, Validation::AllOk).unwrap());
        let text = cfg(&dir);
        assert!(text.contains("JavaPath=/usr/bin/java\n") && text.contains("PermGen=128\n") && text.contains("AutomaticJavaSwitch=false\n"), "{text}");
    }

    #[test]
    fn memory_thresholds() {
        assert_eq!(memory_level(512, 8192, 8192, true, true).0, Level::Bad);
        assert_eq!(memory_level(512, 7500, 8192, true, true).0, Level::Warning);
        assert_eq!(memory_level(4096, 2048, 8192, true, true), (Level::Warning, "Your maximum memory allocation is smaller than the minimum value"));
        assert_eq!(memory_level(512, 4096, 8192, true, false), (Level::Good, ""));
        assert_eq!(memory_level(512, 4096, 8192, false, false).0, Level::Bad);
        assert_eq!(memory_level(512, 2048, 8192, false, false), (Level::Good, ""));
    }

    #[test]
    fn executables_resolve_like_prism() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!resolves(dir.path(), ""));
        assert!(!resolves(dir.path(), "/no/such/java"));
        assert!(!resolves(dir.path(), "no-such-program-for-bora"));
        std::fs::create_dir(dir.path().join("bin")).unwrap();
        let java = dir.path().join("bin/java");
        std::fs::write(&java, "").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert!(!resolves(dir.path(), "bin/java"), "not executable");
            std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        // Relative paths are relative to the data directory.
        assert!(resolves(dir.path(), "bin/java"));
        assert!(resolves(dir.path(), &java.display().to_string()));
    }
}
