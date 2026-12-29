//! The launch lifecycle around the pipeline of `crate::launch`:
//!
//! * the running instances (`Application::launch`/`kill`, `addRunningInstance`,
//!   `BaseInstance::isRunning`/`canLaunch`, `LaunchTask::init`) — several can
//!   run at once, each with its own kill switch;
//! * the status bar (`MinecraftInstance::getStatusbarDescription`,
//!   `MainWindow::updateStatusCenter`, `InstanceList::getTotalPlayTime`,
//!   `MMCTime.cpp`'s `Time::prettifyDuration`);
//! * the memory checks (`minecraft/launch/EnsureAvailableMemory.cpp`,
//!   `HardwareInfo::availableRamMiB`/`totalRamMiB`,
//!   `JavaSettingsWidget::updateThresholds`);
//! * the profilers of the launch menu (`MinecraftInstance::populateLaunchMenu`,
//!   `tools/{Generic,J}Profiler.cpp`, `tools/JVisualVM.cpp`).

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

use anyhow::Result;
use bora_config::{Flavor, InstanceSettings, SettingsFile};
use tokio_util::sync::CancellationToken;

/// One running instance.
#[derive(Debug, Clone)]
pub struct RunningInstance {
    /// `Application::kill` → `LaunchController::abort`.
    pub kill: CancellationToken,
    /// When the launch started (`LaunchTask::init` → `setRunning(true)`).
    pub started: Instant,
}

/// The instances whose launch task runs (`BaseInstance::m_isRunning`), and
/// their count (`Application::m_runningInstances`).
#[derive(Debug, Default)]
pub struct Running {
    by_id: BTreeMap<String, RunningInstance>,
}

impl Running {
    /// `Application::launch` with `canLaunch()`: `None` when the instance is
    /// already running (Prism shows its console instead).
    pub fn start(&mut self, id: &str) -> Option<CancellationToken> {
        if self.by_id.contains_key(id) {
            return None;
        }
        let kill = CancellationToken::new();
        self.by_id.insert(id.to_owned(), RunningInstance { kill: kill.clone(), started: Instant::now() });
        Some(kill)
    }

    /// `Application::kill`: `false` when the instance is not running.
    pub fn kill(&self, id: &str) -> bool {
        match self.by_id.get(id) {
            Some(r) => {
                r.kill.cancel();
                true
            }
            None => false,
        }
    }

    /// `controllerFinished` → `subRunningInstance`.
    pub fn finish(&mut self, id: &str) {
        self.by_id.remove(id);
    }

    pub fn is_running(&self, id: &str) -> bool {
        self.by_id.contains_key(id)
    }

    pub fn get(&self, id: &str) -> Option<&RunningInstance> {
        self.by_id.get(id)
    }

    /// `m_runningInstances`
    pub fn count(&self) -> usize {
        self.by_id.len()
    }

    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.by_id.keys().map(String::as_str)
    }
}

/// `Time::prettifyDuration` (MMCTime.cpp).
pub fn prettify_duration(duration: i64, no_days: bool) -> String {
    let seconds = duration % 60;
    let duration = duration / 60;
    let minutes = duration % 60;
    let duration = duration / 60;
    let hours = if no_days { duration } else { duration % 24 };
    let days = if no_days { 0 } else { duration / 24 };
    if hours == 0 && days == 0 {
        return format!("{minutes}min {seconds}s");
    }
    if days == 0 {
        return format!("{hours}h {minutes}min");
    }
    format!("{days}d {hours}h {minutes}min")
}

/// What the status bar says about one instance, besides its settings.
#[derive(Debug, Clone, Copy, Default)]
pub struct Live {
    /// Seconds played in the running session (`m_timeStarted.secsTo(now)`), `None` = not running.
    pub running_for: Option<i64>,
    /// `BaseInstance::hasCrashed`: the last launch task failed.
    pub crashed: bool,
}

/// The values `getStatusbarDescription` reads, from the instance's files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Played {
    pub minecraft: String,
    pub show_game_time: bool,
    pub without_days: bool,
    /// `lastLaunchTime`, milliseconds since 1970.
    pub last_launch: i64,
    pub last_time_played: i64,
    pub total_time_played: i64,
    pub count_game_time: bool,
}

/// The settings and the Minecraft version of an instance.
pub fn played(dir: Option<&Path>, id: &str) -> Result<Played> {
    let data = crate::open_data(dir)?;
    let root = crate::find_instance(&data.path, &data.global, id)?;
    played_in(&data, &root)
}

/// `QVariant::toLongLong` (`Var::to_int` is `toInt`, 32 bits).
pub(crate) fn to_long(value: &bora_config::Var) -> i64 {
    match value {
        bora_config::Var::Int(i) => *i,
        other => other.to_qstring().trim().parse().unwrap_or(0),
    }
}

fn played_in(data: &crate::Data, root: &Path) -> Result<Played> {
    let inst = InstanceSettings::new(SettingsFile::load(&root.join("instance.cfg"), Flavor::native())?);
    let get = |id: &str| inst.get(id, &data.global);
    let long = |id: &str| get(id).map(|v| to_long(&v));
    // PackProfile::getComponentVersion: the component's cached version.
    let pack = std::fs::read(root.join("mmc-pack.json")).ok().and_then(|b| bora_instance::pack::PackProfileFile::parse(&b).ok());
    let minecraft = pack
        .and_then(|p| p.components.into_iter().find(|c| c.uid == "net.minecraft"))
        .map(|c| if c.cached_version.is_empty() { c.version } else { c.cached_version })
        .unwrap_or_default();
    Ok(Played {
        minecraft,
        show_game_time: get("ShowGameTime")?.to_bool(),
        without_days: data.global.get("ShowGameTimeWithoutDays")?.to_bool(),
        last_launch: long("lastLaunchTime")?,
        last_time_played: long("lastTimePlayed")?,
        total_time_played: long("totalTimePlayed")?,
        count_game_time: get("CountGameTime")?.to_bool(),
    })
}

/// Local time for the status bar (`QLocale().toString(t, QLocale::ShortFormat)`;
/// here one form for every language, D-046b).
fn short_time(milliseconds: i64) -> String {
    let time = jiff::Timestamp::from_millisecond(milliseconds).unwrap_or_default();
    time.to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%Y-%m-%d %H:%M").to_string()
}

/// `MinecraftInstance::getStatusbarDescription`. Prism collects a "broken"
/// trait but never shows it; neither do we.
pub fn describe(played: &Played, live: Live) -> String {
    let mut description = format!("Minecraft {}", played.minecraft);
    // BaseInstance::lastTimePlayed/totalTimePlayed count the running session.
    let last_time_played = live.running_for.unwrap_or(played.last_time_played);
    let total_time_played = played.total_time_played + live.running_for.unwrap_or(0);
    if played.show_game_time {
        if last_time_played > 0 && played.last_launch > 0 {
            description.push_str(&format!(", last played on {} for {}", short_time(played.last_launch), prettify_duration(last_time_played, played.without_days)));
        }
        if total_time_played > 0 {
            description.push_str(&format!(", total played for {}", prettify_duration(total_time_played, played.without_days)));
        }
    }
    if live.crashed {
        description.push_str(", has crashed.");
    }
    description
}

/// The status bar's left label for the selected instance ("No instance selected" without one).
pub fn status_description(dir: Option<&Path>, id: Option<&str>, live: Live) -> String {
    let Some(id) = id else { return "No instance selected".into() };
    match played(dir, id) {
        Ok(p) => describe(&p, live),
        Err(_) => "Unknown instance type".into(),
    }
}

/// `MainWindow::updateStatusCenter`: "Total playtime: …", `None` when
/// `ShowGlobalGameTime` is off. Prism keeps the old text while the total is
/// 0 (the label starts as "Total playtime: 0s").
pub fn status_center(dir: Option<&Path>, running_for: &dyn Fn(&str) -> Option<i64>) -> Result<Option<String>> {
    let data = crate::open_data(dir)?;
    if !data.global.get("ShowGlobalGameTime")?.to_bool() {
        return Ok(None);
    }
    let get = |id: &str| data.global.get(id).map(|v| v.to_qstring());
    let roots = bora_instance::discovery::roots(&data.path, &get("InstanceDir")?, &get("AdditionalInstanceDirs")?);
    // InstanceList::updateTotalPlayTime
    let mut total = 0;
    for found in bora_instance::discovery::discover(&roots) {
        let Ok(p) = played_in(&data, &found.path) else { continue };
        if p.count_game_time {
            total += p.total_time_played + running_for(&found.id).unwrap_or(0);
        }
    }
    let text = if total > 0 { prettify_duration(total, data.global.get("ShowGameTimeWithoutDays")?.to_bool()) } else { "0s".into() };
    Ok(Some(format!("Total playtime: {text}")))
}

/// `/proc/meminfo` in MiB, 0 when it cannot be read (HardwareInfo.cpp, Linux).
fn meminfo_mib(field: &str) -> u64 {
    std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|s| s.lines().find_map(|l| l.strip_prefix(field)?.strip_prefix(':').map(str::to_owned)))
        .and_then(|rest| rest.split_whitespace().next()?.parse::<u64>().ok())
        .map(|kib| kib / 1024)
        .unwrap_or(0)
}

/// `HardwareInfo::availableRamMiB`
pub fn available_ram_mib() -> u64 {
    meminfo_mib("MemAvailable")
}

/// `HardwareInfo::totalRamMiB`
pub fn total_ram_mib() -> u64 {
    meminfo_mib("MemTotal")
}

/// `EnsureAvailableMemory::executeTask` (not macOS): the warning to show,
/// `None` when there is enough free memory or it cannot be read.
pub fn low_memory_warning(min: u64, max: u64, available: u64, total: u64) -> Option<String> {
    if available == 0 {
        return None;
    }
    let max = min.max(max);
    (max as f64 * 0.7 > available as f64).then(|| {
        format!(
            "There might not be enough free RAM to launch this instance with the current memory settings.\n\n\
             Maximum allocated: {max} MiB\nFree: {available} MiB (out of {total} MiB total)\n\n\
             Launch anyway? This may cause slowdowns in the game and your system."
        )
    })
}

/// The title of `low_memory_warning`'s question.
pub const LOW_MEMORY_TITLE: &str = "Low free memory";
/// The log line (and failure) of `EnsureAvailableMemory`.
pub const LOW_MEMORY_MESSAGE: &str = "Not enough RAM available to launch this instance";

/// `JavaSettingsWidget::updateThresholds`: the notice under the memory
/// settings, and whether it is red (else the warning colour).
pub fn memory_notice(min: u64, max: u64, total: u64) -> Option<(&'static str, bool)> {
    if max >= total {
        Some(("Your maximum memory allocation exceeds your system memory capacity.", true))
    } else if max * 10 > total * 9 {
        Some(("Your maximum memory allocation is close to your system memory capacity.", false))
    } else if max < min {
        Some(("Your maximum memory allocation is below the minimum memory allocation.", false))
    } else {
        None
    }
}

/// The profilers (`Application::m_profilers`, a `QMap` by key).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profiler {
    Generic,
    JProfiler,
    JVisualVM,
}

impl Profiler {
    pub const ALL: [Profiler; 3] = [Profiler::Generic, Profiler::JProfiler, Profiler::JVisualVM];

    /// The value of the instance's `Profiler` setting.
    pub fn key(self) -> &'static str {
        match self {
            Profiler::Generic => "generic",
            Profiler::JProfiler => "jprofiler",
            Profiler::JVisualVM => "jvisualvm",
        }
    }

    /// `BaseProfilerFactory::name`
    pub fn name(self) -> &'static str {
        match self {
            Profiler::Generic => "Generic",
            Profiler::JProfiler => "JProfiler",
            Profiler::JVisualVM => "VisualVM",
        }
    }

    pub fn from_key(key: &str) -> Option<Profiler> {
        Profiler::ALL.into_iter().find(|p| p.key() == key)
    }

    /// `BaseProfilerFactory::check` against the launcher's settings.
    pub fn check(self, data: &Path, global: &bora_config::GlobalSettings) -> Result<(), &'static str> {
        let get = |id: &str| global.get(id).map(|v| v.to_qstring()).unwrap_or_default();
        match self {
            Profiler::Generic => Ok(()),
            Profiler::JProfiler => crate::tools::check_jprofiler(&get("JProfilerPath"), data),
            Profiler::JVisualVM => crate::tools::check_jvisualvm(&get("JVisualVMPath"), data),
        }
    }
}

/// One profiler entry of the launch menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfilerChoice {
    /// "" = "No Profiler".
    pub key: &'static str,
    pub name: &'static str,
    pub enabled: bool,
    pub checked: bool,
}

/// `MinecraftInstance::populateLaunchMenu`'s "Profilers" section: "No
/// Profiler", then each profiler (disabled when its check fails), the one of
/// the `Profiler` setting checked.
pub fn profiler_menu(dir: Option<&Path>, id: &str) -> Result<Vec<ProfilerChoice>> {
    let data = crate::open_data(dir)?;
    let root = crate::find_instance(&data.path, &data.global, id)?;
    let inst = InstanceSettings::new(SettingsFile::load(&root.join("instance.cfg"), Flavor::native())?);
    let current = inst.get("Profiler", &data.global)?.to_qstring();
    let mut out = vec![ProfilerChoice { key: "", name: "No Profiler", enabled: true, checked: true }];
    for p in Profiler::ALL {
        out.push(ProfilerChoice { key: p.key(), name: p.name(), enabled: p.check(&data.path, &data.global).is_ok(), checked: current == p.key() });
    }
    // Qt's exclusive group: the last checked action wins.
    if let Some(last) = out.iter().rposition(|c| c.checked)
        && last > 0
    {
        out[0].checked = false;
    }
    Ok(out)
}

/// The `QActionGroup::triggered` of the profilers: `Profiler` is set.
pub fn set_profiler(dir: Option<&Path>, id: &str, key: &str) -> Result<()> {
    let mut data = crate::open_data(dir)?;
    let root = crate::find_instance(&data.path, &data.global, id)?;
    let mut inst = InstanceSettings::new(SettingsFile::load(&root.join("instance.cfg"), Flavor::native())?);
    inst.set("Profiler", key, &mut data.global)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prettify_duration_like_mmctime() {
        assert_eq!(prettify_duration(0, false), "0min 0s");
        assert_eq!(prettify_duration(59, false), "0min 59s");
        assert_eq!(prettify_duration(3599, false), "59min 59s");
        assert_eq!(prettify_duration(3600, false), "1h 0min");
        assert_eq!(prettify_duration(86_399, false), "23h 59min");
        assert_eq!(prettify_duration(90_061, false), "1d 1h 1min");
        assert_eq!(prettify_duration(90_061, true), "25h 1min");
    }

    #[test]
    fn running_instances_are_tracked_one_by_one() {
        let mut running = Running::default();
        let a = running.start("a").unwrap();
        let b = running.start("b").unwrap();
        // canLaunch: not while it runs
        assert!(running.start("a").is_none());
        assert_eq!(running.count(), 2);
        assert!(running.kill("b"));
        assert!(b.is_cancelled() && !a.is_cancelled());
        // Application::kill of an instance that is not running
        assert!(!running.kill("c"));
        running.finish("b");
        assert!(!running.is_running("b") && running.is_running("a"));
        assert_eq!(running.ids().collect::<Vec<_>>(), ["a"]);
        assert!(running.start("b").is_some());
    }

    fn played(show: bool) -> Played {
        Played { minecraft: "1.21.4".into(), show_game_time: show, without_days: false, last_launch: 0, last_time_played: 0, total_time_played: 0, count_game_time: true }
    }

    #[test]
    fn status_bar_description() {
        assert_eq!(describe(&played(true), Live::default()), "Minecraft 1.21.4");
        assert_eq!(describe(&played(true), Live { crashed: true, ..Live::default() }), "Minecraft 1.21.4, has crashed.");
        // lastTimePlayed without lastLaunchTime: only the total
        let p = Played { total_time_played: 3700, last_time_played: 61, ..played(true) };
        assert_eq!(describe(&p, Live::default()), "Minecraft 1.21.4, total played for 1h 1min");
        let p = Played { last_launch: 1_700_000_000_000, ..p };
        let text = describe(&p, Live::default());
        assert!(text.starts_with("Minecraft 1.21.4, last played on 2023-11-") && text.ends_with(" for 1min 1s, total played for 1h 1min"), "{text}");
        // ShowGameTime off
        assert_eq!(describe(&Played { show_game_time: false, ..p.clone() }, Live { crashed: true, running_for: Some(5) }), "Minecraft 1.21.4, has crashed.");
        // running: the session counts
        let text = describe(&p, Live { running_for: Some(10), crashed: false });
        assert!(text.ends_with(" for 0min 10s, total played for 1h 1min"), "{text}");
        assert!(describe(&p, Live { running_for: Some(3600), crashed: false }).ends_with("total played for 2h 1min"));
    }

    // EnsureAvailableMemory: 70 % of the larger of min and max against the free memory.
    #[test]
    fn low_memory_threshold() {
        assert_eq!(low_memory_warning(512, 4096, 0, 8000), None);
        assert_eq!(low_memory_warning(512, 4096, 2868, 8000), None);
        let text = low_memory_warning(512, 4096, 2867, 8000).unwrap();
        assert_eq!(
            text,
            "There might not be enough free RAM to launch this instance with the current memory settings.\n\n\
             Maximum allocated: 4096 MiB\nFree: 2867 MiB (out of 8000 MiB total)\n\n\
             Launch anyway? This may cause slowdowns in the game and your system."
        );
        // min larger than max
        assert!(low_memory_warning(8192, 1024, 4000, 16000).unwrap().contains("Maximum allocated: 8192 MiB"));
    }

    #[test]
    fn memory_notices() {
        assert!(memory_notice(512, 16000, 16000).unwrap().1);
        assert_eq!(memory_notice(512, 14401, 16000), Some(("Your maximum memory allocation is close to your system memory capacity.", false)));
        assert_eq!(memory_notice(512, 14400, 16000), None);
        assert_eq!(memory_notice(4096, 1024, 16000).unwrap().0, "Your maximum memory allocation is below the minimum memory allocation.");
    }

    // LauncherPartLaunch's QRegularExpression(".*Setting user.+", CaseInsensitive), as QStringList::filter uses it.
    #[test]
    fn setting_user_line() {
        assert!(crate::is_setting_user("[12:00:01] [main/INFO]: Setting user: Player"));
        assert!(crate::is_setting_user("SETTING USER x"));
        assert!(!crate::is_setting_user("Setting user"));
        assert!(!crate::is_setting_user("Setting up user"));
    }

    #[test]
    fn meminfo_is_read() {
        if Path::new("/proc/meminfo").exists() {
            assert!(total_ram_mib() > 0 && available_ram_mib() <= total_ram_mib());
        }
    }

    #[test]
    fn profiler_menu_and_setting() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("instances/a");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("instance.cfg"), "name=A\nlastLaunchTime=1798568855373\nlastTimePlayed=21\n").unwrap();
        std::fs::write(root.join("mmc-pack.json"), r#"{"formatVersion":1,"components":[{"uid":"net.minecraft","version":"1.21.4"}]}"#).unwrap();
        std::fs::write(dir.path().join("prismlauncher.cfg"), "[General]\nConfigVersion=1.3\nJVisualVMPath=\n").unwrap();
        let data = Some(dir.path());
        let menu = profiler_menu(data, "a").unwrap();
        let names: Vec<_> = menu.iter().map(|c| (c.name, c.enabled, c.checked)).collect();
        assert_eq!(names, [("No Profiler", true, true), ("Generic", true, false), ("JProfiler", false, false), ("VisualVM", false, false)]);
        set_profiler(data, "a", "generic").unwrap();
        let menu = profiler_menu(data, "a").unwrap();
        assert_eq!(menu.iter().filter(|c| c.checked).map(|c| c.key).collect::<Vec<_>>(), ["generic"]);
        assert!(std::fs::read_to_string(root.join("instance.cfg")).unwrap().contains("Profiler=generic"));
        // lastLaunchTime does not fit in 32 bits (`value<qint64>()`).
        let text = status_description(data, Some("a"), Live::default());
        assert!(text.starts_with("Minecraft 1.21.4, last played on 2026-12-") && text.ends_with(" for 0min 21s"), "{text}");
        assert_eq!(status_description(data, None, Live::default()), "No instance selected");
        assert_eq!(status_center(data, &|_| None).unwrap().as_deref(), Some("Total playtime: 0s"));
        assert_eq!(status_center(data, &|_| Some(75)).unwrap().as_deref(), Some("Total playtime: 1min 15s"));
    }
}
