//! Composition root: the launch pipeline over the core crates (the same
//! order as Prism 12.0.0's `MinecraftInstance::createLaunchTask`), driven by
//! `bora-api` commands and reporting through `bora-api` events.
//!
//! `launch` is the full pipeline as one async function: settings → instance
//! discovery → meta load + resolution → Java check → game file update →
//! natives/assets/jar mods → spawn → parsed console lines → exit bookkeeping.
//! The CLI (`apps/cli`) and the GUI (`apps/gui`) are both thin front-ends.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use bora_config::{DynamicDefaults, Flavor, GlobalSettings, InstanceSettings, SettingsFile};
use bora_gamefiles::meta_files::{MetaFiles, NetMode, DEFAULT_META_URL};
use bora_gamefiles::plan::{plan_asset_index, plan_fml_libs, plan_libraries};
use bora_gamefiles::run::Updater;
use bora_instance::pack::PackProfileFile;
use bora_launch::env::{create_environment, create_launch_environment, PerformanceHost};
use bora_launch::logparse::{guess_level, LogParser, MessageLevel, ParsedItem};
use bora_launch::runtime::{self, GameOutput};
use bora_launch::{Branding, HelperJars, HostFacts, InstanceInfo, LaunchContext, LaunchMode, LaunchSettings, MinecraftTarget, Platform, RealFs};
use bora_meta::resolve::{DirSource, ResolveError, Resolver};
use bora_meta::{instance_profile, RuntimeContext};
use bora_net::job::{build_client, Proxy};
use bora_net::{JobConfig, MetaCache, NetJob};
use tokio::sync::Mutex;

pub mod account;
pub use account::Player;
pub mod applog;
pub mod lifecycle;
pub mod java;
pub mod blocked;
pub mod logs;
pub mod components;
pub mod create;
pub mod export;
pub mod flame;
pub mod folders;
pub mod ftb;
pub mod groups;
pub mod icons;
pub mod instances;
pub mod import;
pub mod manage;
pub mod migration;
pub mod mods;
pub mod resources;
pub mod packs;
pub mod paste;
pub mod screenshots;
pub mod servers;
pub mod settings;
pub mod setup_wizard;
pub mod themes;
pub mod tools;
pub mod translations;
pub mod technic;
pub mod atlauncher;
pub mod shortcuts;
pub mod skins;
pub mod worlds;

const NAME: &str = "Bora"; // product name, D-012
const DISPLAY_NAME: &str = "Bora";
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Everything the launch pipeline needs from its caller.
#[derive(Debug, Clone)]
pub struct LaunchOptions {
    /// Data-dir override (`-d`, portable detection otherwise).
    pub dir: Option<PathBuf>,
    pub instance: String,
    pub player: Player,
    pub net_offline: bool,
    pub jars: Option<PathBuf>,
    /// The address of a server to join, instead of what the settings say.
    pub join_server: Option<String>,
    /// A world to join (`--world`), when there is no server to join.
    pub join_world: Option<String>,
    /// Cancelled: the game is killed (`Application::kill`).
    pub kill: Option<CancellationToken>,
}

pub use tokio_util::sync::CancellationToken;

/// The buttons of a `Question`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Buttons {
    /// Yes and No; `default_yes` is the default button.
    YesNo { default_yes: bool },
    /// One "&Launch" button (the profiler's "Waiting." box).
    Launch,
    /// One OK button: an error.
    Ok,
}

/// A modal message box of the launch (`CustomMessageBox`, `QMessageBox`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub instance: String,
    pub title: String,
    pub text: String,
    pub buttons: Buttons,
    /// A check box under the text (`QMessageBox::setCheckBox`).
    pub checkbox: Option<String>,
}

/// A dialog that asks for a name (`ChooseOfflineNameDialog` for the demo's
/// player, `ProfileSetupDialog` at launch).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextQuestion {
    pub instance: String,
    pub title: String,
    pub message: String,
    /// What the text field starts with.
    pub text: String,
}

/// What was answered: Yes (or the only button), and the check box.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Answer {
    pub yes: bool,
    pub checked: bool,
}

/// Where the pipeline reports progress and console lines (CLI: stdout/stderr
/// with `[launcher]` prefixes; GUI: `bora-api` events).
pub trait EventSink: Send + Sync {
    fn launcher_line(&self, text: String);
    fn game_line(&self, instance: &str, line: bora_api::LogLine);
    /// The launch task failed (`LaunchTask::emitFailed` → `setCrashed(true)`).
    fn crashed(&self, instance: &str);
    /// A message box. Without a window to show it in (the CLI), the answer is
    /// Yes, the check box unchecked (D-046a).
    fn ask(&self, _question: Question) -> tokio::sync::oneshot::Receiver<Answer> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let _ = tx.send(Answer { yes: true, checked: false });
        rx
    }
    /// A name to enter; `None` = cancelled. Without a window (the CLI) the
    /// answer is the text it starts with (D-046a).
    fn ask_text(&self, question: TextQuestion) -> tokio::sync::oneshot::Receiver<Option<String>> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let _ = tx.send(Some(question.text).filter(|t| !t.is_empty()));
        rx
    }
    /// `CloseAfterLaunch`: the game logged "Setting user" (`APPLICATION->closeAllWindows()`).
    fn close_windows(&self, _instance: &str) {}
    /// `CloseAfterLaunch`: the game exited (`APPLICATION->showMainWindow()`).
    fn show_main_window(&self, _instance: &str) {}
    /// `QuitAfterGameStop`: the launch task ended well (`APPLICATION->quit()`).
    fn quit(&self, _instance: &str) {}
}

impl EventSink for std::sync::Arc<dyn EventSink> {
    fn launcher_line(&self, text: String) { (**self).launcher_line(text) }
    fn game_line(&self, instance: &str, line: bora_api::LogLine) { (**self).game_line(instance, line) }
    fn crashed(&self, instance: &str) { (**self).crashed(instance) }
    fn ask(&self, question: Question) -> tokio::sync::oneshot::Receiver<Answer> { (**self).ask(question) }
    fn ask_text(&self, question: TextQuestion) -> tokio::sync::oneshot::Receiver<Option<String>> { (**self).ask_text(question) }
    fn close_windows(&self, instance: &str) { (**self).close_windows(instance) }
    fn show_main_window(&self, instance: &str) { (**self).show_main_window(instance) }
    fn quit(&self, instance: &str) { (**self).quit(instance) }
}

/// A question's answer; a sink that went away answers No.
async fn ask(sink: &dyn EventSink, question: Question) -> Answer {
    sink.ask(question).await.unwrap_or_default()
}

/// `LauncherPartLaunch`'s `CloseAfterLaunch` trigger: a game line matching
/// `.*Setting user.+` (case-insensitive).
pub fn is_setting_user(line: &str) -> bool {
    let lower = line.to_lowercase();
    lower.find("setting user").is_some_and(|at| lower.len() > at + "setting user".len())
}

fn total_ram_mib() -> u64 {
    std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("MemTotal:")).and_then(|l| l.split_whitespace().nth(1)).and_then(|k| k.parse::<u64>().ok()))
        .map(|kib| kib / 1024)
        .unwrap_or(8192)
}

fn find_executable(name: &str) -> Option<PathBuf> {
    let p = Path::new(name);
    if p.components().count() > 1 {
        return p.is_file().then(|| p.to_owned());
    }
    std::env::var_os("PATH").and_then(|paths| std::env::split_paths(&paths).map(|d| d.join(name)).find(|c| c.is_file()))
}

fn helper_jars(arg: Option<&Path>) -> Result<HelperJars> {
    let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_owned)).unwrap_or_default();
    let candidates: Vec<PathBuf> = arg
        .map(|p| vec![p.to_owned()])
        .unwrap_or_else(|| vec![exe_dir.join("jars"), exe_dir.join("../java"), exe_dir.join("../share/bora"), exe_dir.join("../../target/java")]);
    for c in candidates {
        if c.join("NewLaunch.jar").is_file() {
            return Ok(HelperJars { new_launch: c.join("NewLaunch.jar"), new_launch_legacy: c.join("NewLaunchLegacy.jar") });
        }
    }
    bail!("NewLaunch.jar not found (build it with java/build.sh, or pass --jars DIR)")
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn proxy_from(global: &GlobalSettings) -> Proxy {
    let s = |id: &str| global.get(id).map(|v| v.to_qstring()).unwrap_or_default();
    let port = global.get("ProxyPort").map(|v| v.to_int()).unwrap_or(8080) as u16;
    match s("ProxyType").as_str() {
        "SOCKS5" => Proxy::Socks5 { host: s("ProxyAddr"), port, user: s("ProxyUser"), pass: s("ProxyPass") },
        "HTTP" => Proxy::Http { host: s("ProxyAddr"), port, user: s("ProxyUser"), pass: s("ProxyPass") },
        "Default" => Proxy::System,
        _ => Proxy::None,
    }
}

struct Data {
    path: PathBuf,
    adjusted_by: bora_paths::AdjustedBy,
    global: GlobalSettings,
}

/// Resolve the data directory and load the global settings.
fn open_data(dir: Option<&Path>) -> Result<Data> {
    let cwd = std::env::current_dir()?;
    let env = |k: &str| std::env::var(k).ok();
    let exe_dir = std::env::current_exe()?.parent().map(Path::to_owned).unwrap_or_default();
    let home = PathBuf::from(env("HOME").unwrap_or_default());
    let read = |p: &Path| std::fs::read_to_string(p).ok();
    let data_dir = bora_paths::follow_location(
        bora_paths::resolve(&bora_paths::Inputs {
            os: bora_paths::Os::current(),
            app_name: NAME,
            dir_arg: dir,
            root_path: &exe_dir,
            cwd: &cwd,
            env: &env,
            exists: &|p: &Path| p.exists(),
            home: &home,
        }),
        &read,
    );
    let path = bora_paths::canonical(&data_dir.path).unwrap_or(data_dir.path.clone());
    std::fs::create_dir_all(&path)?;
    let global_file = SettingsFile::load(&path.join("prismlauncher.cfg"), Flavor::native())?;
    let java_unset = global_file.ini().get("JavaPath").map(|v| v.to_qstring().is_empty()).unwrap_or(true);
    let global = GlobalSettings::new(
        global_file,
        DynamicDefaults {
            console_font: "Monospace".into(),
            console_font_size: 11,
            max_mem_alloc: DynamicDefaults::max_jvm_mem_for(total_ram_mib()),
            downloads_dir: home.join("Downloads").display().to_string(),
            auto_java: java_unset,
            // JVisualVMFactory::registerSettings
            jvisualvm_path: ["jvisualvm", "visualvm"]
                .iter()
                .find_map(|name| tools::find_executable(name, std::env::var_os("PATH").as_deref()))
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
        },
    );
    Ok(Data { path, adjusted_by: data_dir.adjusted_by, global })
}

fn user_agent(global: &GlobalSettings) -> Result<String> {
    let ua = global.get("UserAgentOverride")?.to_qstring();
    Ok(if ua.is_empty() { format!("{NAME}/{VERSION}") } else { ua.replace("$LAUNCHER_VER", VERSION) })
}

fn job_config(global: &GlobalSettings) -> Result<JobConfig> {
    Ok(JobConfig {
        concurrency: global.get("NumberOfConcurrentDownloads")?.to_int().max(1) as usize,
        retry_limit: global.get("NetworkRetryLimit")?.to_int().max(0) as usize,
        transfer_timeout: Duration::from_secs(global.get("RequestTimeout")?.to_int().max(1) as u64),
        user_agent: user_agent(global)?,
    })
}

/// The instance's root directory.
fn find_instance(data: &Path, global: &GlobalSettings, id: &str) -> Result<PathBuf> {
    let roots = bora_instance::discovery::roots(data, &global.get("InstanceDir")?.to_qstring(), &global.get("AdditionalInstanceDirs")?.to_qstring());
    let found = bora_instance::discovery::discover(&roots).into_iter().find(|d| d.id == id).ok_or_else(|| anyhow!("instance '{id}' not found in {roots:?}"))?;
    Ok(bora_paths::canonical(&found.path)?)
}

/// Loads the metadata of all components and resolves their dependencies.
async fn resolve_components(pack: &mut PackProfileFile, patches: &Path, data: &Path, meta: &MetaFiles, mode: NetMode) -> Result<()> {
    let fetch = async |uid: &str, version: &str| {
        if patches.join(format!("{uid}.json")).exists() {
            return Ok(());
        }
        meta.load_version(uid, version, mode).await.map(|_| ()).with_context(|| format!("loading meta for {uid}:{version}"))
    };
    if mode == NetMode::Online {
        for c in &pack.components {
            fetch(&c.uid, &c.version).await?;
        }
    }
    let source = DirSource { patches_dir: patches.to_owned(), meta_root: data.join("meta") };
    loop {
        let mut attempt = pack.clone();
        match (Resolver { source: &source }).resolve(&mut attempt, false) {
            Ok(()) => {
                *pack = attempt;
                return Ok(());
            }
            Err(ResolveError::LoadFailed(missing)) => {
                for (uid, version) in missing {
                    fetch(&uid, &version).await?;
                }
            }
            Err(e) => bail!("{e}"),
        }
    }
}

/// `MinecraftInstance::createUpdateTask` after `FoldersTask`: `LibrariesTask`,
/// `LegacyFMLLibrariesTask` and `AssetUpdateTask`, for a resolved profile.
#[allow(clippy::too_many_arguments)]
async fn update_game_files(
    built: &instance_profile::InstanceProfile,
    ctx: &RuntimeContext,
    inst_root: &Path,
    data: &Path,
    global: &GlobalSettings,
    job: &Arc<NetJob>,
    cache: &Arc<Mutex<MetaCache>>,
    say: &(dyn Fn(String) + Sync),
) -> Result<()> {
    let profile = &built.profile;
    let game_root = game_root(inst_root);
    let updater = Updater { job: job.clone(), cache: cache.clone(), cancel: CancellationToken::new() };
    say("Downloading required library files...".into());
    updater.libraries(&plan_libraries(profile, ctx, inst_root)).await?;
    let mc = built.components.iter().find(|c| c.uid == "net.minecraft").map(|c| c.version.clone()).unwrap_or_default();
    let has_forge = built.components.iter().any(|c| c.uid == "net.minecraftforge");
    let fml = plan_fml_libs(profile, &mc, has_forge, &game_root, |p| p.exists());
    let fml_base = Some(global.get("LegacyFMLLibsURLOverride")?.to_qstring()).filter(|s| !s.is_empty()).unwrap_or_else(|| bora_gamefiles::fmllibs::DEFAULT_BASE_URL.into());
    updater.fml_libs(&fml, &fml_base, &game_root).await?;
    if let Some(idx) = plan_asset_index(profile, data) {
        say(format!("Updating assets index {}...", idx.id));
        let res_base = Some(global.get("ResourceURLOverride")?.to_qstring()).filter(|s| !s.is_empty()).unwrap_or_else(|| bora_gamefiles::assets::DEFAULT_RESOURCE_BASE.into());
        updater.assets(&idx, data, &res_base).await?;
    }
    cache.lock().await.save()?;
    Ok(())
}

/// The game directory inside an instance.
pub fn game_root(instance: &Path) -> PathBuf {
    let (old, new) = (instance.join(".minecraft"), instance.join("minecraft"));
    if old.exists() && !new.exists() { old } else { new }
}

/// `LaunchTask::censorPrivateInfo` for everything the launch reports.
struct Censored {
    inner: Arc<dyn EventSink>,
    filter: BTreeMap<String, &'static str>,
}

impl EventSink for Censored {
    fn launcher_line(&self, text: String) {
        self.inner.launcher_line(bora_launch::session::censor(&self.filter, text));
    }
    fn game_line(&self, instance: &str, mut line: bora_api::LogLine) {
        line.text = bora_launch::session::censor(&self.filter, line.text);
        self.inner.game_line(instance, line);
    }
    fn crashed(&self, instance: &str) {
        self.inner.crashed(instance);
    }
    fn ask(&self, mut question: Question) -> tokio::sync::oneshot::Receiver<Answer> {
        question.text = bora_launch::session::censor(&self.filter, question.text);
        self.inner.ask(question)
    }
    fn close_windows(&self, instance: &str) {
        self.inner.close_windows(instance);
    }
    fn show_main_window(&self, instance: &str) {
        self.inner.show_main_window(instance);
    }
    fn quit(&self, instance: &str) {
        self.inner.quit(instance);
    }
}

/// One launch: `LaunchController` (login, settings) then the launch task.
/// A failure of the launch task marks the instance crashed (`sink.crashed`),
/// one before it (the controller's) does not.
pub async fn launch(opts: LaunchOptions, sink: std::sync::Arc<dyn EventSink>) -> Result<i32> {
    let task = std::sync::atomic::AtomicBool::new(false);
    let instance = opts.instance.clone();
    let result = launch_steps(opts, sink.clone(), &task).await;
    if result.is_err() && task.load(std::sync::atomic::Ordering::Relaxed) {
        sink.crashed(&instance);
    }
    result
}

async fn launch_steps(opts: LaunchOptions, sink: std::sync::Arc<dyn EventSink>, task: &std::sync::atomic::AtomicBool) -> Result<i32> {
    let Data { path: data, adjusted_by, mut global } = open_data(opts.dir.as_deref())?;
    sink.launcher_line(format!("data directory: {} ({adjusted_by:?})", data.display()));
    let inst_root = find_instance(&data, &global, &opts.instance)?;
    let mut inst = InstanceSettings::new(SettingsFile::load(&inst_root.join("instance.cfg"), Flavor::native())?);
    // BaseInstance's constructor: a negative totalTimePlayed is reset, and
    // every instance gets a uuid (`QUuid::createUuid().toString(Id128)`) on
    // load, saved immediately.
    if inst.get("totalTimePlayed", &global)?.to_int() < 0 {
        inst.reset("totalTimePlayed", &mut global)?;
    }
    if inst.get("uuid", &global)?.to_qstring().is_empty() {
        let uuid = bora_config::create_instance_uuid().map_err(|e| anyhow!("system RNG unavailable: {e}"))?;
        inst.set("uuid", uuid, &mut global)?;
    }
    // LaunchController::login
    let instance_account = inst.get("InstanceAccountId", &global)?.to_qstring();
    let session = account::session(&opts.player, &instance_account, opts.net_offline, &data, &mut global, &*sink, &opts.instance).await?;
    let sink: Arc<dyn EventSink> = Arc::new(Censored { inner: sink, filter: session.censor_filter() });
    let mode = match session.launch_mode {
        LaunchMode::Normal => "online",
        LaunchMode::Offline => "offline",
        LaunchMode::Demo => "demo",
    };
    sink.launcher_line(format!("Launched instance in {mode} mode"));
    // LaunchController::launchInstance → BaseInstance::reloadSettings: every
    // registered setting is re-set to its resolved value before the launch
    // task is created, materialising inherited globals and defaults into
    // instance.cfg (passthroughs into prismlauncher.cfg).
    inst.reload(&mut global)?;
    // createLaunchTask: the launch task's steps run from here.
    task.store(true, std::sync::atomic::Ordering::Relaxed);
    let close_after_launch = inst.get("CloseAfterLaunch", &global)?.to_bool();
    let quit_after_game_stop = inst.get("QuitAfterGameStop", &global)?.to_bool();
    let name = inst.get("name", &global)?.to_qstring();
    sink.launcher_line(format!("instance: {name} ({})", inst_root.display()));

    // Network
    let job_cfg = job_config(&global)?;
    let cache = Arc::new(Mutex::new(MetaCache::with_prism_bases(&data)));
    cache.lock().await.load();
    let job = Arc::new(NetJob::new(build_client(&proxy_from(&global)).map_err(|e| anyhow!("{e}"))?, job_cfg, Some(cache.clone())));
    let meta_url = Some(global.get("MetaURLOverride")?.to_qstring()).filter(|s| !s.is_empty()).unwrap_or_else(|| DEFAULT_META_URL.to_owned());
    let meta = MetaFiles::new(&meta_url, data.join("meta"), job.clone(), cache.clone());
    let mode = if opts.net_offline || session.launch_mode == LaunchMode::Offline { NetMode::Offline } else { NetMode::Online };

    // MinecraftInstance::createLaunchTask saves the icon before the steps run
    // (a game folder that does not exist yet gets none: oracle scenario
    // dot-minecraft has `.minecraft/icon.png`, the scenarios without a game
    // folder before the launch have no icon.png).
    let game_root = game_root(&inst_root);
    icons::save_for_launch(&data.join(global.get("IconsDir")?.to_qstring()), &inst.get("iconKey", &global)?.to_qstring(), &game_root);

    // Game folders (CreateGameFolders)
    runtime::create_game_folders(&game_root)?;

    // Components: load meta (verified against the index chain) and resolve
    let pack_path = inst_root.join("mmc-pack.json");
    let original = std::fs::read(&pack_path).context("reading mmc-pack.json")?;
    let mut pack = PackProfileFile::parse(&original)?;

    // Everything the launch commands need. Prism captures their environment in
    // `LaunchCommand`'s constructor — i.e. while `createLaunchTask` assembles
    // the steps, before components are resolved and before CheckJava runs —
    // so all three commands (pre-load, pre-launch, post-exit) see the same
    // early environment, built from the stored settings and the components as
    // loaded from mmc-pack.json (org.lwjgl is only added by resolution, which
    // runs as a later launch step).
    let instance_early = InstanceInfo { id: opts.instance.clone(), name: name.clone(), root: inst_root.clone(), data_root: data.clone(), has_lwjgl2: pack.components.iter().any(|c| c.uid == "org.lwjgl") };
    let early_settings = LaunchSettings::from_settings(&inst, &global)?;
    let early_runtime = RuntimeContext { java_architecture: String::new(), java_real_architecture: String::new(), system: RuntimeContext::current_system().into() };
    let early_profile = bora_meta::LaunchProfile::default();
    let fs = RealFs;
    let host = HostFacts {
        platform: Platform::current(),
        xrandr_available: find_executable("xrandr").is_some(),
        detected_openal: String::new(),
        detected_glfw: String::new(),
        detected_sdl: String::new(),
        screen_available_size: None,
        fs: &fs,
    };
    let branding = Branding { name: NAME.into(), display_name: DISPLAY_NAME.into(), version: VERSION.into() };
    let early_ctx = LaunchContext { instance: &instance_early, settings: &early_settings, profile: &early_profile, runtime: &early_runtime, host: &host, branding: &branding };
    let raw: BTreeMap<String, String> = std::env::vars().collect();
    let command_env = create_environment(&early_ctx, &raw);

    // Pre-Load command (LaunchCommand "Pre-Load", before the metadata is loaded)
    if !early_settings.pre_load_command.is_empty() {
        for l in runtime::run_launch_command("Pre-Load", &early_settings.pre_load_command, &command_env, &game_root).await.map_err(|e| anyhow!(e))? {
            sink.launcher_line(l);
        }
    }
    resolve_components(&mut pack, &inst_root.join("patches"), &data, &meta, mode).await?;
    let resolved = pack.to_bytes();
    if resolved != original {
        bora_config::fsx::atomic_write(&pack_path, &resolved)?;
    }

    // Java (AutoInstallJava); what it needs does not depend on the architecture
    let needs = instance_profile::build(&inst_root, &data.join("meta"), &early_runtime)?;
    let choice = java::Choice { data: &data, profile: &needs.profile, meta: &meta, job: &job, mode, jars: opts.jars.as_deref(), sink: &sink };
    choice.apply(&mut inst, &mut global).await?;

    // Java (CheckJava)
    let java_setting = inst.get("JavaPath", &global)?.to_qstring();
    if java_setting.is_empty() {
        bail!("No Java was found for this instance. Install one, or choose it in the instance's Java settings.");
    }
    let java = find_executable(&java_setting).ok_or_else(|| anyhow!("The Java binary \"{java_setting}\" couldn't be found."))?;
    sink.launcher_line(format!("Java path is: {}", java.display()));
    let mtime = std::fs::metadata(&java)?.modified()?.duration_since(std::time::UNIX_EPOCH)?.as_millis() as i64;
    let signature = runtime::java_signature(&java_setting, mtime);
    macro_rules! stored {
        ($id:expr) => {
            inst.get($id, &global).map(|v| v.to_qstring()).unwrap_or_default()
        };
    }
    if signature != stored!("JavaSignature") || ["JavaVersion", "JavaArchitecture", "JavaRealArchitecture", "JavaVendor"].iter().any(|k| stored!(*k).is_empty()) {
        sink.launcher_line("Checking Java version...".into());
        let jars = helper_jars(opts.jars.as_deref())?;
        let checker = jars.new_launch.with_file_name("JavaCheck.jar");
        let clean = bora_launch::env::clean_environment(&std::env::vars().collect(), Platform::current());
        let info = runtime::check_java(&java, &checker, &clean).await.map_err(|e| anyhow!(e))?;
        for (k, v) in [("JavaVersion", info.version), ("JavaArchitecture", info.architecture), ("JavaRealArchitecture", info.real_architecture), ("JavaVendor", info.vendor), ("JavaSignature", signature)] {
            inst.set(k, v, &mut global)?;
        }
    }
    sink.launcher_line(format!("Java is version {}, using {}-bit architecture, from {}.", stored!("JavaVersion"), stored!("JavaArchitecture"), stored!("JavaVendor")));
    let ctx = RuntimeContext { java_architecture: stored!("JavaArchitecture"), java_real_architecture: stored!("JavaRealArchitecture"), system: RuntimeContext::current_system().into() };

    // Profile + game file update
    let built = instance_profile::build(&inst_root, &data.join("meta"), &ctx)?;
    let profile = &built.profile;
    // The game context runs after resolution: org.lwjgl (LWJGL 2) has been
    // added as a component by then, and `-DLWJGL_DISABLE_XRANDR` depends on it.
    let instance = InstanceInfo { has_lwjgl2: built.components.iter().any(|c| c.uid == "org.lwjgl"), ..instance_early.clone() };
    if let Some(java_major) = Some(bora_launch::JavaVersion::parse(&stored!("JavaVersion")).major)
        && !profile.compatible_java_majors.is_empty()
        && !profile.compatible_java_majors.contains(&(java_major as i64))
        && !inst.get("IgnoreJavaCompatibility", &global)?.to_bool()
    {
        bail!("This instance is not compatible with Java version {}. Compatible majors: {:?}", stored!("JavaVersion"), profile.compatible_java_majors);
    }

    // Pre-Launch command (LaunchCommand "Pre-Launch", after the Java checks)
    if !early_settings.pre_launch_command.is_empty() {
        for l in runtime::run_launch_command("Pre-Launch", &early_settings.pre_launch_command, &command_env, &game_root).await.map_err(|e| anyhow!(e))? {
            sink.launcher_line(l);
        }
    }
    if mode == NetMode::Online {
        update_game_files(&built, &ctx, &inst_root, &data, &global, &job, &cache, &|line| sink.launcher_line(line)).await?;
    }

    // EnsureAvailableMemory (Prism runs it after ModMinecraftJar; nothing is
    // built yet here, so an abort has nothing to clean up).
    let memory = |id: &str| inst.get(id, &global).map(|v| v.to_int().max(0) as u64);
    if let Some(text) = lifecycle::low_memory_warning(memory("MinMemAlloc")?, memory("MaxMemAlloc")?, lifecycle::available_ram_mib(), lifecycle::total_ram_mib()) {
        let abort = inst.get("LowMemWarning", &global)?.to_bool()
            && !ask(&*sink, Question { instance: opts.instance.clone(), title: lifecycle::LOW_MEMORY_TITLE.into(), text, buttons: Buttons::YesNo { default_yes: false }, checkbox: None }).await.yes;
        let level = if abort { bora_api::MessageLevel::Fatal } else { bora_api::MessageLevel::Warning };
        sink.game_line(&opts.instance, bora_api::LogLine { text: lifecycle::LOW_MEMORY_MESSAGE.into(), level });
        if abort {
            bail!(lifecycle::LOW_MEMORY_MESSAGE);
        }
    }

    // Natives + assets
    let (_, natives) = profile.library_files(&ctx, &data, &instance.local_library_path(), &game_root.join("bin"), true);
    let java_major = bora_launch::JavaVersion::parse(&stored!("JavaVersion")).major;
    runtime::extract_natives(&natives, &instance.native_path(), java_major >= 8).map_err(|e| anyhow!(e))?;
    if !runtime::reconstruct_assets(&data, &profile.minecraft_assets().id, &game_root.join("resources")) {
        sink.launcher_line("Failed to reconstruct Minecraft assets.".into());
    }

    // ModMinecraftJar: build the jar-modded minecraft.jar. Placed with Prism's
    // step (after the update tasks); the classpath above already points at
    // <game>/bin/minecraft.jar when the profile has jar mods.
    let mut bin_jar_built = false;
    if !profile.jar_mods.is_empty() {
        let jarmods = profile.jar_mod_files(&ctx, &data, &inst_root.join("jarmods"));
        let source = profile.main_jar_file(&ctx, &data, &instance.local_library_path()).ok_or_else(|| anyhow!("no main jar to mod"))?;
        bora_launch::jarmods::mod_minecraft_jar(&source, &game_root.join("bin"), &jarmods).map_err(|e| anyhow!("{e}"))?;
        bin_jar_built = true;
    }

    // Command line
    let settings = LaunchSettings::from_settings(&inst, &global)?;
    let c = LaunchContext { instance: &instance, settings: &settings, profile, runtime: &ctx, host: &host, branding: &branding };
    let chosen = opts.join_server.as_deref().map(|address| MinecraftTarget::parse(address, false));
    let chosen = chosen.or_else(|| opts.join_world.as_deref().map(|world| MinecraftTarget::parse(world, true)));
    let target = chosen.or_else(|| settings.join_server_on_launch.then(|| {
        if !settings.join_server_on_launch_address.is_empty() {
            MinecraftTarget::parse(&settings.join_server_on_launch_address, false)
        } else {
            MinecraftTarget::parse(&settings.join_world_on_launch, true)
        }
    }));
    let game_env = create_launch_environment(&c, &raw, &PerformanceHost::default());
    let jars = helper_jars(opts.jars.as_deref())?;
    let mut argv = bora_launch::process_invocation(&c, &jars, &game_env);
    argv[if settings.wrapper_command.trim().is_empty() { 0 } else { bora_launch::cmdline::split_args(settings.wrapper_command.trim()).len() }] = java.display().to_string();
    let script = bora_launch::launch_script(&c, Some(&session), target.as_ref());
    sink.launcher_line(format!("Java arguments:\n  {}", bora_launch::java_arguments(&c).join(" ")));

    let record_game_time = inst.get("RecordGameTime", &global)?.to_bool();
    let kill = opts.kill.clone().unwrap_or_default();
    // finalizeSteps also runs when a step fails: ExtractNatives::finalize, then ModMinecraftJar::finalize.
    let finalize = || {
        runtime::remove_natives(&instance.native_path());
        if bin_jar_built {
            bora_launch::jarmods::remove_modded_jar(&game_root.join("bin"));
        }
    };
    if kill.is_cancelled() {
        finalize();
        bail!("the launch was aborted");
    }
    // LauncherPartLaunch: the launch script is written, the process waits for
    // `launch` (`readyForLaunch` → `LaunchController::readyForLaunch`).
    let (mut process, mut output) = match runtime::spawn_game_held(&argv, &game_env, &game_root, &script).await {
        Ok(x) => x,
        Err(e) => {
            finalize();
            return Err(anyhow!("{e}"));
        }
    };
    let pid = process.pid.unwrap_or_default();
    sink.launcher_line(format!("Minecraft process ID: {pid}"));
    // LaunchTask::onLogLine(s): stdout and stderr each get their own log4j
    // parser; plain lines keep their level guess state in one shared console
    // model (`previousLevel`). Parsed lines go to the sink (CLI prints them,
    // GUI feeds them into the console model).
    let sink2 = sink.clone();
    let instance_id = opts.instance.clone();
    let printer = tokio::spawn(async move {
        let sink = sink2;
        let mut stdout_parser = LogParser::new();
        let mut stderr_parser = LogParser::new();
        let mut last = MessageLevel::Unknown;
        let mut close_pending = close_after_launch;
        while let Some(line) = output.recv().await {
            if close_pending && is_setting_user(match &line {
                GameOutput::Stdout(l) | GameOutput::Stderr(l) => l,
            }) {
                close_pending = false;
                sink.close_windows(&instance_id);
            }
            let (parser, _to_stderr) = match line {
                GameOutput::Stdout(l) => {
                    stdout_parser.append_line(&l);
                    (&mut stdout_parser, false)
                }
                GameOutput::Stderr(l) => {
                    stderr_parser.append_line(&l);
                    (&mut stderr_parser, true)
                }
            };
            match parser.parse_available() {
                Ok(items) => {
                    for item in items {
                        match item {
                            ParsedItem::Entry(e) => {
                                last = e.level;
                                sink.game_line(&instance_id, bora_api::LogLine { text: e.format(), level: api_level(e.level) });
                            }
                            ParsedItem::Plain(mut msg) => {
                                let mut level = MessageLevel::take_from_line(&mut msg);
                                if level == MessageLevel::Unknown {
                                    level = guess_level(&msg, last);
                                }
                                sink.game_line(&instance_id, bora_api::LogLine { text: msg, level: api_level(level) });
                                last = level;
                            }
                        }
                    }
                }
                Err(e) => sink.launcher_line(format!("[Log4j Parse Error] Failed to parse log4j log event: {e}")),
            }
        }
    });
    // LaunchController::readyForLaunch: the profiler, then `proceed()`.
    let profiler = lifecycle::Profiler::from_key(&inst.get("Profiler", &global)?.to_qstring());
    let proceed = match profiler {
        None => Ok(()),
        Some(profiler) => {
            let outcome = tokio::select! {
                o = start_profiler(profiler, pid, &data, &global, &opts.instance, &*sink) => o,
                _ = kill.cancelled() => Err(None),
            };
            match outcome {
                Ok(disable) => {
                    if disable {
                        inst.set("Profiler", "", &mut global)?;
                    }
                    Ok(())
                }
                Err(e) => Err(e),
            }
        }
    };
    if let Err(message) = proceed {
        // LaunchTask::abort → LauncherPartLaunch::abort: `abort` while it waits.
        process.abort().await;
        let _ = tokio::time::timeout(Duration::from_secs(10), process.child.wait()).await;
        let _ = process.child.kill().await;
        drain(printer).await;
        finalize();
        bail!(message.unwrap_or_else(|| "the launch was aborted".into()));
    }
    process.proceed().await.map_err(|e| anyhow!(e))?;
    // BaseInstance::setMinecraftRunning(true) — gated on RecordGameTime — runs
    // in LauncherPartLaunch::proceed, when `launch` is written.
    if record_game_time {
        inst.set("lastLaunchTime", now_ms(), &mut global)?;
    }
    let started = std::time::Instant::now();

    let status = tokio::select! {
        s = process.child.wait() => s?,
        _ = tokio::signal::ctrl_c() => {
            sink.launcher_line("interrupted, killing the game".into());
            process.child.kill().await?;
            process.child.wait().await?
        }
        _ = kill.cancelled() => {
            sink.launcher_line("killing the game".into());
            process.child.kill().await?;
            process.child.wait().await?
        }
    };
    drain(printer).await;
    // LoggedProcess::on_exit: "Process exited with code %1." for a normal exit,
    // "Process crashed." when the process died to a signal (no exit code).
    let code = status.code();
    match code {
        Some(c) => sink.launcher_line(format!("Process exited with code {c}.")),
        None => sink.launcher_line("Process crashed.".into()),
    }
    // LauncherPartLaunch::on_state(Finished) shows the main window again; a
    // crash (Crashed/Aborted) does not.
    if close_after_launch && code.is_some() {
        sink.show_main_window(&opts.instance);
    }
    // setMinecraftRunning(false): play-time bookkeeping at process exit, same
    // gate as above.
    if record_game_time {
        let played = started.elapsed().as_secs() as i64;
        let total = inst.get("totalTimePlayed", &global)?.to_int();
        inst.set("totalTimePlayed", total + played, &mut global)?;
        inst.set("lastTimePlayed", played, &mut global)?;
    }
    // LauncherPartLaunch::onState(Finished/Crashed): a non-zero exit code (or a
    // signal) fails the launch task — the Post-Launch step then never runs,
    // while finalizeSteps (natives, jar mods) still do.
    let crashed = code.is_none_or(|c| c != 0);
    let mut command_error = None;
    if !crashed && !early_settings.post_exit_command.is_empty() {
        match runtime::run_launch_command("Post-Launch", &early_settings.post_exit_command, &command_env, &game_root).await {
            Ok(lines) => lines.iter().for_each(|l| sink.launcher_line(l.clone())),
            Err(e) => command_error = Some(e),
        }
    }
    finalize();
    if let Some(e) = command_error {
        bail!("{e}");
    }
    if crashed {
        // LaunchTask::emitFailed marks the instance crashed (`launch`).
        bail!("Game crashed.");
    }
    // QuitAfterGameStop: the last step, reached when every other one succeeded.
    if quit_after_game_stop {
        sink.quit(&opts.instance);
    }
    Ok(code.unwrap_or(0))
}

/// The last lines of the game's output. A child the game left behind may
/// keep its pipes open; Prism's `QProcess` reports the exit without waiting
/// for them, so the output is only waited for a moment.
async fn drain(printer: tokio::task::JoinHandle<()>) {
    let abort = printer.abort_handle();
    if tokio::time::timeout(Duration::from_secs(2), printer).await.is_err() {
        abort.abort();
    }
}

/// `LaunchController::readyForLaunch` with a profiler: its check, its
/// process, and the "Waiting." box. `Ok(true)` = "Disable profiler on next
/// launch" was checked; `Err` = the launch fails with this message (`None`: killed).
async fn start_profiler(profiler: lifecycle::Profiler, pid: u32, data: &Path, global: &GlobalSettings, instance: &str, sink: &dyn EventSink) -> std::result::Result<bool, Option<String>> {
    let error = |title: &str, text: String| Question { instance: instance.to_owned(), title: title.into(), text, buttons: Buttons::Ok, checkbox: None };
    const FAILED: &str = "Profiler startup failed!";
    if let Err(e) = profiler.check(data, global) {
        sink.launcher_line(format!("Profiler check for {} failed: {e}", profiler.name()));
        ask(sink, error("Error!", format!("Profiler check for {} failed: {e}", profiler.name()))).await;
        return Err(Some(FAILED.into()));
    }
    let get = |id: &str| global.get(id).map(|v| v.to_qstring()).unwrap_or_default();
    // beginProfilingImpl: readyToLaunch once the profiler's process started.
    // Prism waits forever when it cannot start (no errorOccurred handler);
    // here that is abortLaunch with the error (D-046b).
    let started = |argv: Vec<String>| -> std::result::Result<(), String> {
        let mut child = std::process::Command::new(&argv[0]).args(&argv[1..]).current_dir(data).spawn().map_err(|e| e.to_string())?;
        std::thread::spawn(move || child.wait());
        Ok(())
    };
    let ready = match profiler {
        lifecycle::Profiler::Generic => Ok(format!("Started process: {pid}")),
        lifecycle::Profiler::JProfiler => {
            let port = global.get("JProfilerPort").map(|v| v.to_int()).unwrap_or(42042);
            started(tools::jprofiler_command(&data.join(get("JProfilerPath")), pid, port)).map(|()| format!("Listening on port: {port}"))
        }
        lifecycle::Profiler::JVisualVM => started(tools::jvisualvm_command(&get("JVisualVMPath"), pid)).map(|()| "VisualVM started".to_owned()),
    };
    match ready {
        Ok(message) => {
            let text = format!("The game launch is delayed until you press the button. This is the right time to setup the profiler, as the profiler server is running now.\n\n{message}");
            let answer = ask(sink, Question { instance: instance.to_owned(), title: "Waiting.".into(), text, buttons: Buttons::Launch, checkbox: Some("Disable profiler on next launch".into()) }).await;
            Ok(answer.checked)
        }
        Err(message) => {
            ask(sink, error("Error", format!("Couldn't start the profiler: {message}"))).await;
            Err(Some(FAILED.into()))
        }
    }
}


/// Map `bora-launch`'s parser level onto the `bora-api` wire level.
fn api_level(l: bora_launch::logparse::MessageLevel) -> bora_api::MessageLevel {
    use bora_launch::logparse::MessageLevel as L;
    match l {
        L::Unknown => bora_api::MessageLevel::Unknown,
        L::StdOut => bora_api::MessageLevel::StdOut,
        L::StdErr => bora_api::MessageLevel::StdErr,
        L::Launcher => bora_api::MessageLevel::Launcher,
        L::Trace => bora_api::MessageLevel::Trace,
        L::Debug => bora_api::MessageLevel::Debug,
        L::Info => bora_api::MessageLevel::Info,
        L::Message => bora_api::MessageLevel::Message,
        L::Warning => bora_api::MessageLevel::Warning,
        L::Error => bora_api::MessageLevel::Error,
        L::Fatal => bora_api::MessageLevel::Fatal,
    }
}

/// Run one launch end-to-end (the CLI's `main`).
pub async fn run_launch(opts: LaunchOptions) -> anyhow::Result<i32> {
    let sink: std::sync::Arc<dyn EventSink> = std::sync::Arc::new(CliSink);
    launch(opts, sink).await
}

/// The CLI's reporting: `[launcher]`-prefixed lines on stdout, game lines to
/// their natural stream.
struct CliSink;

impl EventSink for CliSink {
    fn launcher_line(&self, text: String) {
        println!("[launcher] {text}");
    }
    fn game_line(&self, _instance: &str, line: bora_api::LogLine) {
        let text = line.text;
        match line.level {
            bora_api::MessageLevel::Error | bora_api::MessageLevel::Fatal => eprintln!("{text}"),
            _ => println!("{text}"),
        }
    }
    fn crashed(&self, _instance: &str) {}
}
