//! Launch command construction, ported from Prism Launcher 12.0.0:
//! `MinecraftInstance::{javaArguments, extraArguments, getVariables,
//! createEnvironment, createLaunchEnvironment, processMinecraftArgs,
//! makeProfileVarMapping, createLaunchScript}`, `LauncherPartLaunch::executeTask`,
//! `Commandline::{splitArgs, expandVariables, process}`, `CleanEnviroment`,
//! `JavaVersion`, `MinecraftTarget::parse`, `AuthSession`.
//!
//! Everything here is pure: callers pass the effective settings, the resolved
//! `LaunchProfile`, the session and platform facts, and get back argv, the
//! launch script and environment maps. Spawning lives elsewhere.

pub mod cmdline;
pub mod env;
pub mod jarmods;
pub mod java_version;
pub mod logparse;
pub mod runtime;
pub mod session;
pub mod target;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use bora_meta::{LaunchProfile, RuntimeContext};

pub use java_version::JavaVersion;
pub use session::{AuthSession, LaunchMode};
pub use target::MinecraftTarget;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Linux,
    Windows,
    MacOs,
    FreeBsd,
    OpenBsd,
}

impl Platform {
    pub const fn current() -> Self {
        if cfg!(windows) {
            Platform::Windows
        } else if cfg!(target_os = "macos") {
            Platform::MacOs
        } else if cfg!(target_os = "freebsd") {
            Platform::FreeBsd
        } else if cfg!(target_os = "openbsd") {
            Platform::OpenBsd
        } else {
            Platform::Linux
        }
    }

}

/// Launcher identity used in the launch script and window title.
#[derive(Debug, Clone)]
pub struct Branding {
    /// `BuildConfig.LAUNCHER_NAME` (e.g. "PrismLauncher") → `launcherBrand`.
    pub name: String,
    /// `BuildConfig.LAUNCHER_DISPLAYNAME` (e.g. "Prism Launcher") → window title prefix.
    pub display_name: String,
    /// `printableVersionString()` → `launcherVersion`.
    pub version: String,
}

/// Effective (override-resolved) settings the launch depends on.
#[derive(Debug, Clone, Default)]
pub struct LaunchSettings {
    pub java_path: String,
    pub jvm_args: String,
    pub min_mem: i64,
    pub max_mem: i64,
    pub perm_gen: i64,
    /// `JavaVersion` setting (what the last Java check reported).
    pub java_version: String,
    pub online_fixes: bool,
    pub launch_maximized: bool,
    pub window_width: i64,
    pub window_height: i64,
    /// `Env` JSON object string.
    pub env: String,
    pub wrapper_command: String,
    pub pre_launch_command: String,
    pub post_exit_command: String,
    pub pre_load_command: String,
    pub use_native_openal: bool,
    pub custom_openal_path: String,
    pub use_native_glfw: bool,
    pub custom_glfw_path: String,
    pub use_native_sdl: bool,
    pub custom_sdl_path: String,
    pub enable_mangohud: bool,
    pub use_discrete_gpu: bool,
    pub use_zink: bool,
    pub join_server_on_launch: bool,
    pub join_server_on_launch_address: String,
    pub join_world_on_launch: String,
}

impl LaunchSettings {
    /// Read every value through Prism's override/passthrough rules.
    pub fn from_settings(inst: &bora_config::InstanceSettings, global: &bora_config::GlobalSettings) -> Result<Self, bora_config::SettingsError> {
        let s = |id: &str| inst.get(id, global).map(|v| v.to_qstring());
        let b = |id: &str| inst.get(id, global).map(|v| v.to_bool());
        let i = |id: &str| inst.get(id, global).map(|v| v.to_int());
        Ok(LaunchSettings {
            java_path: s("JavaPath")?,
            jvm_args: s("JvmArgs")?,
            min_mem: i("MinMemAlloc")?,
            max_mem: i("MaxMemAlloc")?,
            perm_gen: i("PermGen")?,
            java_version: s("JavaVersion")?,
            online_fixes: b("OnlineFixes")?,
            launch_maximized: b("LaunchMaximized")?,
            window_width: i("MinecraftWinWidth")?,
            window_height: i("MinecraftWinHeight")?,
            env: s("Env")?,
            wrapper_command: s("WrapperCommand")?,
            pre_launch_command: s("PreLaunchCommand")?,
            post_exit_command: s("PostExitCommand")?,
            pre_load_command: s("PreLoadCommand")?,
            use_native_openal: b("UseNativeOpenAL")?,
            custom_openal_path: s("CustomOpenALPath")?,
            use_native_glfw: b("UseNativeGLFW")?,
            custom_glfw_path: s("CustomGLFWPath")?,
            use_native_sdl: b("UseNativeSDL")?,
            custom_sdl_path: s("CustomSDLPath")?,
            enable_mangohud: b("EnableMangoHud")?,
            use_discrete_gpu: b("UseDiscreteGpu")?,
            use_zink: b("UseZink")?,
            join_server_on_launch: b("JoinServerOnLaunch")?,
            join_server_on_launch_address: s("JoinServerOnLaunchAddress")?,
            join_world_on_launch: s("JoinWorldOnLaunch")?,
        })
    }
}

/// Filesystem probes the launch depends on (injectable for tests).
pub trait HostFs {
    fn exists(&self, p: &Path) -> bool;
    fn read(&self, p: &Path) -> Option<Vec<u8>>;
}

/// The real filesystem.
pub struct RealFs;

impl HostFs for RealFs {
    fn exists(&self, p: &Path) -> bool {
        p.exists()
    }
    fn read(&self, p: &Path) -> Option<Vec<u8>> {
        std::fs::read(p).ok()
    }
}

/// Facts about the host the launch depends on.
pub struct HostFacts<'a> {
    pub platform: Platform,
    /// `QStandardPaths::findExecutable("xrandr")` succeeded.
    pub xrandr_available: bool,
    /// Auto-detected native library paths (`m_detected*Path`), used when the
    /// matching `UseNative*` setting is on and no custom path is set.
    pub detected_openal: String,
    pub detected_glfw: String,
    pub detected_sdl: String,
    /// `QGuiApplication::primaryScreen()->availableSize()` minus frame margins,
    /// used for `LaunchMaximized` on non-legacy versions.
    pub screen_available_size: Option<(i64, i64)>,
    pub fs: &'a dyn HostFs,
}

/// Everything that identifies the instance being launched.
#[derive(Debug, Clone)]
pub struct InstanceInfo {
    pub id: String,
    pub name: String,
    /// Absolute instance root.
    pub root: PathBuf,
    /// Absolute data root (Prism's working directory).
    pub data_root: PathBuf,
    /// `mmc-pack.json` contains `org.lwjgl` (LWJGL 2).
    pub has_lwjgl2: bool,
}

impl InstanceInfo {
    /// `gameRoot()`: `.minecraft` if it exists and `minecraft` does not.
    pub fn game_root(&self, fs: &dyn HostFs) -> PathBuf {
        let mc = self.root.join("minecraft");
        let dot = self.root.join(".minecraft");
        if fs.exists(&dot) && !fs.exists(&mc) { dot } else { mc }
    }
    pub fn native_path(&self) -> PathBuf {
        self.root.join("natives")
    }
    pub fn local_library_path(&self) -> PathBuf {
        self.root.join("libraries")
    }
}

pub struct LaunchContext<'a> {
    pub instance: &'a InstanceInfo,
    pub settings: &'a LaunchSettings,
    /// The resolved profile. For environments built before the components are
    /// loaded (pre-launch / post-exit commands) pass an empty profile.
    pub profile: &'a LaunchProfile,
    pub runtime: &'a RuntimeContext,
    pub host: &'a HostFacts<'a>,
    pub branding: &'a Branding,
}

fn is_legacy(profile: &LaunchProfile) -> bool {
    profile.has_trait("legacyLaunch") || profile.has_trait("alphaLaunch")
}

fn should_apply_online_fixes(c: &LaunchContext<'_>) -> bool {
    c.profile.has_trait("legacyServices") && c.settings.online_fixes
}

/// `replaceTokensIn`: `${key}` (non-greedy); unknown keys become empty.
pub fn replace_tokens(text: &str, with: &BTreeMap<String, String>) -> String {
    use std::sync::OnceLock;
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"\$\{(.+?)\}").expect("token regex"));
    re.replace_all(text, |c: &regex::Captures<'_>| with.get(&c[1]).cloned().unwrap_or_default()).into_owned()
}

/// `AssetsUtils::getAssetsDir(id, resourcesDir)`.
pub fn assets_dir(fs: &dyn HostFs, data_root: &Path, asset_id: &str, resources_dir: &Path) -> PathBuf {
    let virtual_root = data_root.join("assets/virtual").join(asset_id);
    let index = data_root.join("assets/indexes").join(format!("{asset_id}.json"));
    let Some(bytes) = fs.read(&index) else { return virtual_root };
    let Ok(serde_json::Value::Object(o)) = serde_json::from_slice::<serde_json::Value>(&bytes) else { return virtual_root };
    let flag = |k: &str| o.get(k).and_then(serde_json::Value::as_bool).unwrap_or(false);
    if flag("virtual") {
        virtual_root
    } else if flag("map_to_resources") {
        resources_dir.to_owned()
    } else {
        virtual_root
    }
}

/// `makeProfileVarMapping`
pub fn profile_var_mapping(c: &LaunchContext<'_>) -> BTreeMap<String, String> {
    let game_root = c.instance.game_root(c.host.fs);
    let assets = c.profile.minecraft_assets();
    let sep = if c.host.platform == Platform::Windows { ";" } else { ":" };
    BTreeMap::from([
        ("profile_name".into(), c.instance.name.clone()),
        ("version_name".into(), c.profile.minecraft_version.clone()),
        ("version_type".into(), c.profile.minecraft_version_type.clone()),
        ("game_directory".into(), game_root.display().to_string()),
        ("game_assets".into(), assets_dir(c.host.fs, &c.instance.data_root, &assets.id, &game_root.join("resources")).display().to_string()),
        ("assets_root".into(), c.instance.data_root.join("assets").display().to_string()),
        ("assets_index_name".into(), assets.id.clone()),
        ("library_directory".into(), c.instance.data_root.join("libraries").display().to_string()),
        ("classpath_separator".into(), sep.into()),
    ])
}

/// `MinecraftInstance::extraArguments` (BaseInstance part: split `JvmArgs`).
pub fn extra_arguments(c: &LaunchContext<'_>) -> Vec<String> {
    let mut list = cmdline::split_args(&c.settings.jvm_args);
    if !c.profile.jar_mods.is_empty() {
        list.push("-Dfml.ignoreInvalidMinecraftCertificates=true".into());
        list.push("-Dfml.ignorePatchDiscrepancies=true".into());
    }
    if !c.profile.addn_jvm_arguments.is_empty() {
        let map = profile_var_mapping(c);
        list.extend(c.profile.addn_jvm_arguments.iter().map(|a| replace_tokens(a, &map)));
    }
    for agent in &c.profile.agents {
        let mut f = bora_meta::library::ApplicableFiles::default();
        agent.library.applicable_files(c.runtime, &c.instance.data_root, Some(&c.instance.local_library_path()), &mut f);
        if let Some(jar) = f.jar.first() {
            let arg = if agent.argument.is_empty() { String::new() } else { format!("={}", agent.argument) };
            list.push(format!("-javaagent:{}{arg}", jar.display()));
        }
    }
    let pick = |enabled: bool, detected: &str, custom: &str| -> String {
        if !enabled {
            return String::new();
        }
        if custom.is_empty() { detected.to_owned() } else { custom.to_owned() }
    };
    let s = c.settings;
    for (path, prop) in [
        (pick(s.use_native_openal, &c.host.detected_openal, &s.custom_openal_path), "org.lwjgl.openal.libname"),
        (pick(s.use_native_glfw, &c.host.detected_glfw, &s.custom_glfw_path), "org.lwjgl.glfw.libname"),
        (pick(s.use_native_sdl, &c.host.detected_sdl, &s.custom_sdl_path), "org.lwjgl.sdl.libname"),
    ] {
        if !path.is_empty() && c.host.fs.exists(Path::new(&path)) {
            let abs = if Path::new(&path).is_absolute() { PathBuf::from(&path) } else { c.instance.data_root.join(&path) };
            list.push(format!("-D{prop}={}", abs.display()));
        }
    }
    list
}

/// `MinecraftInstance::javaArguments`
pub fn java_arguments(c: &LaunchContext<'_>) -> Vec<String> {
    let mut args = vec!["-Duser.language=en".to_owned()];
    args.extend(extra_arguments(c));
    let title = window_title(c);
    if c.host.platform == Platform::MacOs {
        args.push("-Xdock:icon=icon.png".into());
        args.push(format!("-Xdock:name=\"{title}\""));
        if c.profile.has_trait("FirstThreadOnMacOS") {
            args.push("-XstartOnFirstThread".into());
        }
    }
    if c.host.platform == Platform::Windows {
        args.push("-XX:HeapDumpPath=MojangTricksIntelDriversForPerformance_javaw.exe_minecraft.exe.heapdump".into());
    }
    if c.host.platform == Platform::Linux && c.instance.has_lwjgl2 && !c.host.xrandr_available {
        args.push("-DLWJGL_DISABLE_XRANDR=true".into());
    }
    let (min, max) = (c.settings.min_mem, c.settings.max_mem);
    let (lo, hi) = if min < max { (min, max) } else { (max, min) };
    args.push(format!("-Xms{lo}m"));
    args.push(format!("-Xmx{hi}m"));
    let jv = JavaVersion::parse(&c.settings.java_version);
    if jv.requires_perm_gen() && c.settings.perm_gen != 64 {
        args.push(format!("-XX:PermSize={}m", c.settings.perm_gen));
    }
    if jv.is_modular() && should_apply_online_fixes(c) {
        args.push("--add-opens".into());
        args.push("java.base/java.net=ALL-UNNAMED".into());
    }
    args
}

pub fn window_title(c: &LaunchContext<'_>) -> String {
    format!("{}: {}", c.branding.display_name, c.instance.name)
}

/// `processMinecraftArgs(session, target)`
pub fn minecraft_arguments(c: &LaunchContext<'_>, session: Option<&AuthSession>, target: Option<&MinecraftTarget>) -> Vec<String> {
    let p = c.profile;
    let mut args: Vec<String> = p.minecraft_arguments.split(' ').filter(|s| !s.is_empty()).map(str::to_owned).collect();
    for t in &p.tweakers {
        args.push("--tweakClass".into());
        args.push(t.clone());
    }
    if let Some(t) = target {
        if !t.address.is_empty() {
            if p.has_trait("feature:is_quick_play_multiplayer") {
                args.push("--quickPlayMultiplayer".into());
                args.push(format!("{}:{}", t.address, t.port));
            } else {
                args.extend(["--server".into(), t.address.clone(), "--port".into(), t.port.to_string()]);
            }
        } else if !t.world.is_empty() && p.has_trait("feature:is_quick_play_singleplayer") {
            args.push("--quickPlaySingleplayer".into());
            args.push(t.world.clone());
        }
    }
    let mut map = profile_var_mapping(c);
    if let Some(s) = session {
        map.insert("auth_session".into(), s.session.clone());
        map.insert("auth_access_token".into(), s.access_token.clone());
        map.insert("auth_player_name".into(), s.player_name.clone());
        map.insert("auth_uuid".into(), s.uuid.clone());
        map.insert("user_properties".into(), s.serialize_user_properties());
        map.insert("user_type".into(), s.user_type.clone());
        if s.launch_mode == LaunchMode::Demo {
            args.push("--demo".into());
        }
    }
    args.into_iter().map(|a| replace_tokens(&a, &map)).collect()
}

/// `getLauncher()`
pub fn launcher_kind(profile: &LaunchProfile) -> &'static str {
    if is_legacy(profile) { "legacy" } else { "standard" }
}

/// `createLaunchScript(session, target)`. Traits are written in `LaunchProfile`
/// order (sorted); Prism's order is QSet iteration order and not stable.
pub fn launch_script(c: &LaunchContext<'_>, session: Option<&AuthSession>, target: Option<&MinecraftTarget>) -> String {
    let p = c.profile;
    let mut s = String::new();
    if !p.main_class.is_empty() {
        s += &format!("mainClass {}\n", p.main_class);
    }
    if !p.applet_class.is_empty() {
        s += &format!("appletClass {}\n", p.applet_class);
    }
    if let Some(t) = target {
        if !t.address.is_empty() {
            s += &format!("serverAddress {}\nserverPort {}\n", t.address, t.port);
        } else if !t.world.is_empty() {
            s += &format!("worldName {}\n", t.world);
        }
    }
    for param in minecraft_arguments(c, session, None) {
        s += &format!("param {param}\n");
    }
    let window_params = if c.settings.launch_maximized {
        if !is_legacy(p) {
            let (w, h) = c.host.screen_available_size.unwrap_or((c.settings.window_width, c.settings.window_height));
            format!("{w}x{h}")
        } else {
            "maximized".into()
        }
    } else {
        format!("{}x{}", c.settings.window_width, c.settings.window_height)
    };
    s += &format!("windowTitle {}\n", window_title(c));
    s += &format!("windowParams {window_params}\n");
    s += &format!("launcherBrand {}\n", c.branding.name);
    s += &format!("launcherVersion {}\n", c.branding.version);
    s += &format!("instanceName {}\n", c.instance.name);
    s += &format!("instanceIconKey {}\n", c.instance.name);
    s += "instanceIconPath icon.png\n";
    if let Some(sess) = session {
        s += &format!("userName {}\n", sess.player_name);
        s += &format!("sessionId {}\n", sess.session);
    }
    for t in &p.traits {
        s += &format!("traits {t}\n");
    }
    if should_apply_online_fixes(c) {
        s += "onlineFixes true\n";
    }
    s += &format!("launcher {}\n", launcher_kind(p));
    s
}

/// Jars of the in-JVM launch helper (`Application::getJarPath`).
#[derive(Debug, Clone)]
pub struct HelperJars {
    pub new_launch: PathBuf,
    pub new_launch_legacy: PathBuf,
}

/// The game command (`LauncherPartLaunch::executeTask`), without the wrapper.
/// Returns `(java_path, args)`.
pub fn game_command(c: &LaunchContext<'_>, jars: &HelperJars) -> (String, Vec<String>) {
    let mut args = java_arguments(c);
    let game_root = c.instance.game_root(c.host.fs);
    let (mut classpath, _natives) = c.profile.library_files(c.runtime, &c.instance.data_root, &c.instance.local_library_path(), &game_root.join("bin"), true);
    classpath.insert(0, jars.new_launch.clone());
    if launcher_kind(c.profile) == "legacy" || should_apply_online_fixes(c) {
        classpath.insert(0, jars.new_launch_legacy.clone());
    }
    args.push(format!("-Djava.library.path={}", c.instance.native_path().display()));
    args.push("-cp".into());
    let sep = if c.host.platform == Platform::Windows { ";" } else { ":" };
    args.push(classpath.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(sep));
    args.push("org.prismlauncher.EntryPoint".into());
    (c.settings.java_path.clone(), args)
}

/// Full process invocation including the wrapper command. `env` is the launch
/// environment (used to expand variables in the wrapper command).
pub fn process_invocation(c: &LaunchContext<'_>, jars: &HelperJars, env: &BTreeMap<String, String>) -> Vec<String> {
    let (java, args) = game_command(c, jars);
    let wrapper = c.settings.wrapper_command.trim();
    let mut out = Vec::new();
    if !wrapper.is_empty() {
        out.extend(cmdline::process(wrapper, env));
    }
    out.push(java);
    out.extend(args);
    out
}
