//! Setting catalogs transcribed from Prism 12.0.0:
//! * global: `Application.cpp` (≈ lines 648–915)
//! * instance: `BaseInstance.cpp` (70–140) and `minecraft/MinecraftInstance.cpp` (185–280)
//!
//! `parity_catalog_matches_prism_source` (tests/catalog_parity.rs) re-extracts the
//! `registerSetting/registerOverride/registerPassthrough` calls from the reference
//! source and fails if this file drifts from it.

/// Default value of a setting. Prism defaults are typed `QVariant`s; we keep the
/// type so conversions (`toBool`, `toInt`) match.
#[derive(Debug, Clone, PartialEq)]
pub enum DefaultValue {
    Str(&'static str),
    Int(i64),
    Bool(bool),
    /// Computed at runtime (platform/hardware dependent).
    Dynamic(DynamicDefault),
    /// `registerSetting(id)` without default → invalid QVariant.
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DynamicDefault {
    /// Resolved system monospace family (`QFontInfo`); "Monospace"/"Menlo"/"Courier" requested.
    ConsoleFont,
    /// 10 on Windows, 11 elsewhere.
    ConsoleFontSize,
    /// `SysInfo::defaultMaxJvmMem()`: totalRAM/1.5 if totalRAM < 6 GiB, else 4096.
    MaxMemAlloc,
    /// `QStandardPaths::writableLocation(DownloadLocation)`.
    DownloadsDir,
    /// `JavaPath` empty at startup.
    AutoJava,
    /// `QStandardPaths::findExecutable("jvisualvm")` (tools/JVisualVM.cpp).
    JVisualVMPath,
}

#[derive(Debug, Clone)]
pub struct GlobalSetting {
    /// Config keys; the first is the setting id and the primary key, the rest are
    /// legacy synonyms that are read but never written.
    pub keys: &'static [&'static str],
    pub default: DefaultValue,
}

impl GlobalSetting {
    pub fn id(&self) -> &'static str {
        self.keys[0]
    }
}

macro_rules! g {
    ([$($k:literal),+], $d:expr) => { GlobalSetting { keys: &[$($k),+], default: $d } };
    ($k:literal, $d:expr) => { GlobalSetting { keys: &[$k], default: $d } };
}

use DefaultValue::*;
use DynamicDefault as D;

pub static GLOBAL: &[GlobalSetting] = &[
    g!("IconTheme", Str("")),
    g!("ApplicationTheme", Str("")),
    g!("BackgroundCat", Str("kitteh")),
    g!("LastUsedGroupForNewInstance", Str("")),
    g!("MenuBarInsteadOfToolBar", Bool(false)),
    g!("NumberOfConcurrentTasks", Int(10)),
    g!("NumberOfConcurrentDownloads", Int(6)),
    g!("NetworkRetryLimit", Int(2)),
    g!("RequestTimeout", Int(15)),
    g!("ConsoleFont", Dynamic(D::ConsoleFont)),
    g!("ConsoleFontSize", Dynamic(D::ConsoleFontSize)),
    g!("ConsoleMaxLines", Int(100000)),
    g!("ConsoleOverflowStop", Bool(true)),
    g!("InstanceDir", Str("instances")),
    g!("AdditionalInstanceDirs", Str("[]")),
    g!("LastUsedInstDirForNewInstance", Str("")),
    g!(["CentralModsDir", "ModsDir"], Str("mods")),
    g!("IconsDir", Str("icons")),
    g!("DownloadsDir", Dynamic(D::DownloadsDir)),
    g!("DownloadsDirWatchRecursive", Bool(false)),
    g!("MoveModsFromDownloadsDir", Bool(false)),
    g!("SkinsDir", Str("skins")),
    g!("JavaDir", Str("java")),
    g!("TemplateDir", Str("instance-template")),
    g!("InstanceDirBookmark", Str("")),
    g!("CentralModsDirBookmark", Str("")),
    g!("IconsDirBookmark", Str("")),
    g!("DownloadsDirBookmark", Str("")),
    g!("SkinsDirBookmark", Str("")),
    g!("JavaDirBookmark", Str("")),
    g!("TemplateDirBookmark", Str("")),
    g!("JsonEditor", Str("")),
    g!("Language", Str("")),
    g!("UseSystemLocale", Bool(false)),
    g!("ShowConsole", Bool(false)),
    g!("AutoCloseConsole", Bool(false)),
    g!("ShowConsoleOnError", Bool(true)),
    g!("LogPrePostOutput", Bool(true)),
    g!(["LaunchMaximized", "MCWindowMaximize"], Bool(false)),
    g!(["MinecraftWinWidth", "MCWindowWidth"], Int(854)),
    g!(["MinecraftWinHeight", "MCWindowHeight"], Int(480)),
    g!("ProxyType", Str("None")),
    g!(["ProxyAddr", "ProxyHostName"], Str("127.0.0.1")),
    g!("ProxyPort", Int(8080)),
    g!(["ProxyUser", "ProxyUsername"], Str("")),
    g!(["ProxyPass", "ProxyPassword"], Str("")),
    g!(["MinMemAlloc", "MinMemoryAlloc"], Int(512)),
    g!(["MaxMemAlloc", "MaxMemoryAlloc"], Dynamic(D::MaxMemAlloc)),
    // Present in 12.0.0 (removed later on Prism's main branch).
    g!("PermGen", Int(128)),
    g!("LowMemWarning", Bool(true)),
    g!("JavaPath", Str("")),
    g!("JavaSignature", Str("")),
    g!("JavaArchitecture", Str("")),
    g!("JavaRealArchitecture", Str("")),
    g!("JavaVersion", Str("")),
    g!("JavaVendor", Str("")),
    g!("LastHostname", Str("")),
    g!("PinnedJavaPaths", Str("{}")),
    g!("JvmArgs", Str("")),
    g!("IgnoreJavaCompatibility", Bool(false)),
    g!("IgnoreJavaWizard", Bool(false)),
    g!("AutomaticJavaSwitch", Dynamic(D::AutoJava)),
    g!("AutomaticJavaDownload", Dynamic(D::AutoJava)),
    g!("UserAskedAboutAutomaticJavaDownload", Bool(false)),
    g!("OnlineFixes", Bool(false)),
    g!("UseNativeOpenAL", Bool(false)),
    g!("CustomOpenALPath", Str("")),
    g!("UseNativeGLFW", Bool(false)),
    g!("CustomGLFWPath", Str("")),
    g!("UseNativeSDL", Bool(false)),
    g!("CustomSDLPath", Str("")),
    g!("EnableFeralGamemode", Bool(false)),
    g!("EnableMangoHud", Bool(false)),
    g!("UseDiscreteGpu", Bool(false)),
    g!("UseZink", Bool(false)),
    g!("ShowGameTime", Bool(true)),
    g!("ShowGlobalGameTime", Bool(true)),
    g!("RecordGameTime", Bool(true)),
    g!("ShowGameTimeWithoutDays", Bool(false)),
    g!("ModMetadataDisabled", Bool(false)),
    g!("ModDependenciesDisabled", Bool(false)),
    g!("SkipModpackUpdatePrompt", Bool(false)),
    g!("ShowModIncompat", Bool(false)),
    g!("DownloadGameFilesDuringInstanceCreation", Bool(true)),
    g!("ModUpdateReleaseTypes", Str("[]")),
    g!("LastOfflinePlayerName", Str("")),
    g!("WrapperCommand", Str("")),
    g!(["PreLoadCommand", "PreLoadCmd"], Str("")),
    g!(["PreLaunchCommand", "PreLaunchCmd"], Str("")),
    g!(["PostExitCommand", "PostExitCmd"], Str("")),
    g!("EnableCat", Bool(true)),
    g!("TheCat", Bool(false)),
    g!("CatOpacity", Int(100)),
    g!("CatFit", Str("fit")),
    g!("StatusBarVisible", Bool(true)),
    g!("ToolbarsLocked", Bool(false)),
    g!("InstSortMode", Str("Name")),
    g!("InstRenamingMode", Str("AskEverytime")),
    g!("EditInstanceOnDoubleClick", Bool(false)),
    g!("SelectedInstance", Str("")),
    g!("MainWindowState", Str("")),
    g!("MainWindowGeometry", Str("")),
    g!("ConsoleWindowState", Str("")),
    g!("ConsoleWindowGeometry", Str("")),
    g!("SettingsGeometry", Str("")),
    g!("PagedGeometry", Str("")),
    g!("NewInstanceGeometry", Str("")),
    g!("UpdateDialogGeometry", Str("")),
    g!("NewsGeometry", Str("")),
    g!("ModDownloadGeometry", Str("")),
    g!("RPDownloadGeometry", Str("")),
    g!("TPDownloadGeometry", Str("")),
    g!("ShaderDownloadGeometry", Str("")),
    g!("DataPackDownloadGeometry", Str("")),
    g!("WorldManagementGeometry", Str("")),
    g!("PastebinURL", Str("")),
    // PasteUpload::Type::Mclogs (`TypeValue`: 0x0.st, hastebin, paste.gg, mclo.gs)
    g!("PastebinType", Int(3)),
    g!("PastebinCustomAPIBase", Str("")),
    g!("MetaURLOverride", Str("")),
    g!(["ResourceURLOverride", "ResourceURL"], Str("")),
    g!("LegacyFMLLibsURLOverride", Str("")),
    g!("CloseAfterLaunch", Bool(false)),
    g!("QuitAfterGameStop", Bool(false)),
    g!("Env", Str("{}")),
    g!("WorldTools", Str("{}")),
    g!("MSAClientIDOverride", Str("")),
    g!(["FlameKeyOverride", "CFKeyOverride"], Str("")),
    g!("FallbackMRBlockedMods", Bool(true)),
    g!("ModrinthToken", Str("")),
    g!("UserAgentOverride", Str("")),
    g!("FTBAppInstancesPath", Str("")),
    g!("TechnicClientID", Str("")),
    // tools/JProfiler.cpp, tools/JVisualVM.cpp (registered via profiler factories)
    g!("JProfilerPath", None),
    g!("JProfilerPort", Int(42042)),
    g!("JVisualVMPath", Dynamic(D::JVisualVMPath)),
];

/// Kinds of instance settings.
#[derive(Debug, Clone)]
pub enum InstanceSettingKind {
    /// Plain local setting.
    Local { keys: &'static [&'static str], default: DefaultValue },
    /// `registerOverride(global, gate)`: local value used while `gate` is true,
    /// otherwise the global value; the local default is the global value.
    Override { global: &'static str, gate: &'static str },
    /// `registerPassthrough(global, gate)`: like override, but writes also go to the
    /// global setting. `gate: None` means never overriding.
    Passthrough { global: &'static str, gate: Option<&'static str> },
}

#[derive(Debug, Clone)]
pub struct InstanceSetting {
    pub id: &'static str,
    pub kind: InstanceSettingKind,
}

macro_rules! local {
    ([$($k:literal),+], $d:expr) => {
        InstanceSetting { id: first!($($k),+), kind: InstanceSettingKind::Local { keys: &[$($k),+], default: $d } }
    };
    ($k:literal, $d:expr) => {
        InstanceSetting { id: $k, kind: InstanceSettingKind::Local { keys: &[$k], default: $d } }
    };
}
macro_rules! first {
    ($a:literal $(, $rest:literal)*) => {
        $a
    };
}
macro_rules! over {
    ($g:literal, $gate:literal) => {
        InstanceSetting { id: $g, kind: InstanceSettingKind::Override { global: $g, gate: $gate } }
    };
}
macro_rules! pass {
    ($g:literal, $gate:literal) => {
        InstanceSetting { id: $g, kind: InstanceSettingKind::Passthrough { global: $g, gate: Some($gate) } }
    };
    ($g:literal) => {
        InstanceSetting { id: $g, kind: InstanceSettingKind::Passthrough { global: $g, gate: Option::None } }
    };
}

/// Settings of a Minecraft (`OneSix`) instance, in registration order.
pub static INSTANCE: &[InstanceSetting] = &[
    // BaseInstance
    local!("name", Str("Unnamed Instance")),
    local!("iconKey", Str("default")),
    local!("notes", Str("")),
    local!("lastLaunchTime", Int(0)),
    local!("totalTimePlayed", Int(0)),
    local!("lastTimePlayed", Int(0)),
    local!("linkedInstances", Str("[]")),
    local!("shortcuts", Str("")),
    local!("uuid", Str("")),
    local!("OverrideGameTime", Bool(false)),
    over!("ShowGameTime", "OverrideGameTime"),
    over!("RecordGameTime", "OverrideGameTime"),
    local!("CountGameTime", Bool(true)),
    local!("InstanceType", Str("")),
    local!(["OverrideCommands", "OverrideLaunchCmd"], Bool(false)),
    over!("PreLoadCommand", "OverrideCommands"),
    over!("PreLaunchCommand", "OverrideCommands"),
    over!("WrapperCommand", "OverrideCommands"),
    over!("PostExitCommand", "OverrideCommands"),
    local!("OverrideConsole", Bool(false)),
    over!("ShowConsole", "OverrideConsole"),
    over!("AutoCloseConsole", "OverrideConsole"),
    over!("ShowConsoleOnError", "OverrideConsole"),
    over!("LogPrePostOutput", "OverrideConsole"),
    pass!("ConsoleMaxLines"),
    pass!("ConsoleOverflowStop"),
    local!("ManagedPack", Bool(false)),
    local!("ManagedPackType", Str("")),
    local!("ManagedPackID", Str("")),
    local!("ManagedPackName", Str("")),
    local!("ManagedPackVersionID", Str("")),
    local!("ManagedPackVersionName", Str("")),
    local!("ManagedPackURL", Str("")),
    local!("Profiler", Str("")),
    // MinecraftInstance
    local!("OverrideJavaLocation", Bool(false)),
    local!("OverrideJavaArgs", Bool(false)),
    local!("AutomaticJava", Bool(false)),
    local!("UseLatestMinecraftVersion", Bool(false)),
    local!("UseLatestMinecraftVersionType", Str("release")),
    over!("JavaPath", "OverrideJavaLocation"),
    over!("JvmArgs", "OverrideJavaArgs"),
    over!("IgnoreJavaCompatibility", "OverrideJavaLocation"),
    pass!("JavaSignature", "OverrideJavaLocation"),
    pass!("JavaArchitecture", "OverrideJavaLocation"),
    pass!("JavaRealArchitecture", "OverrideJavaLocation"),
    pass!("JavaVersion", "OverrideJavaLocation"),
    pass!("JavaVendor", "OverrideJavaLocation"),
    local!("OverrideWindow", Bool(false)),
    over!("LaunchMaximized", "OverrideWindow"),
    over!("MinecraftWinWidth", "OverrideWindow"),
    over!("MinecraftWinHeight", "OverrideWindow"),
    local!("OverrideMemory", Bool(false)),
    over!("MinMemAlloc", "OverrideMemory"),
    over!("MaxMemAlloc", "OverrideMemory"),
    over!("PermGen", "OverrideMemory"),
    over!("LowMemWarning", "OverrideMemory"),
    local!("OverrideNativeWorkarounds", Bool(false)),
    over!("UseNativeOpenAL", "OverrideNativeWorkarounds"),
    over!("CustomOpenALPath", "OverrideNativeWorkarounds"),
    over!("UseNativeGLFW", "OverrideNativeWorkarounds"),
    over!("CustomGLFWPath", "OverrideNativeWorkarounds"),
    over!("UseNativeSDL", "OverrideNativeWorkarounds"),
    over!("CustomSDLPath", "OverrideNativeWorkarounds"),
    local!("OverridePerformance", Bool(false)),
    over!("EnableFeralGamemode", "OverridePerformance"),
    over!("EnableMangoHud", "OverridePerformance"),
    over!("UseDiscreteGpu", "OverridePerformance"),
    over!("UseZink", "OverridePerformance"),
    local!("OverrideMiscellaneous", Bool(false)),
    over!("CloseAfterLaunch", "OverrideMiscellaneous"),
    over!("QuitAfterGameStop", "OverrideMiscellaneous"),
    local!("OverrideLegacySettings", Bool(false)),
    over!("OnlineFixes", "OverrideLegacySettings"),
    local!("OverrideEnv", Bool(false)),
    over!("Env", "OverrideEnv"),
    local!("JoinServerOnLaunch", Bool(false)),
    local!("JoinServerOnLaunchAddress", Str("")),
    local!("JoinWorldOnLaunch", Str("")),
    local!("UseAccountForInstance", Bool(false)),
    local!("InstanceAccountId", Str("")),
    local!("ExportName", Str("")),
    local!("ExportVersion", Str("1.0.0")),
    local!("ExportSummary", Str("")),
    local!("ExportAuthor", Str("")),
    local!("ExportOptionalFiles", Bool(true)),
    local!("ExportRecommendedRAM", None),
    local!("GlobalDataPacksEnabled", Bool(false)),
    local!("GlobalDataPacksPath", Str("")),
    local!("OverrideModDownloadLoaders", Bool(false)),
    local!("ModDownloadLoaders", Str("[]")),
];

pub fn global(id: &str) -> Option<&'static GlobalSetting> {
    GLOBAL.iter().find(|s| s.id() == id)
}

pub fn instance(id: &str) -> Option<&'static InstanceSetting> {
    INSTANCE.iter().find(|s| s.id == id)
}
