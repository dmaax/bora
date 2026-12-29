//! Using the data of an existing Prism Launcher, PolyMC or MultiMC install
//! (MIG-01 … MIG-04).
//!
//! * [`detect`]: where those launchers keep their data on this machine — the
//!   locations of `Application.cpp` (`AppDataLocation/..`, the
//!   `<APP>_DATA_DIR` variable, portable `UserData/` and `portable.txt`), plus
//!   Flatpak and folders the user points at. A folder counts when it holds the
//!   launcher's config file, as in `Application::handleDataMigration`.
//! * [`preview`]: what is there (instances with sizes, the settings file,
//!   accounts, Java installs). Nothing is written.
//! * [`migrate`]: copies the data into our own data dir, with the filter of
//!   `handleDataMigration` (`DataMigrationTask.cpp`); the other dir is only read.
//! * [`open_in_place`]: uses the other dir as ours (D-034): a [`backup`] of its
//!   config and JSON files first, then [`bora_paths::LOCATION_FILE`].
//!
//! Every function takes its roots as arguments, so tests never see the real
//! home directory.

use std::path::{Path, PathBuf};

pub use bora_paths::Os;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Launcher {
    Prism,
    PolyMc,
    MultiMc,
}

impl Launcher {
    /// In the order a data dir is recognised: a Prism dir migrated from
    /// PolyMC still has `polymc.cfg`.
    pub const ALL: [Launcher; 3] = [Launcher::Prism, Launcher::PolyMc, Launcher::MultiMc];

    pub fn name(self) -> &'static str {
        match self {
            Launcher::Prism => "Prism Launcher",
            Launcher::PolyMc => "PolyMC",
            Launcher::MultiMc => "MultiMC",
        }
    }

    /// `BuildConfig.LAUNCHER_CONFIGFILE` and the `configFile` arguments of
    /// `handleDataMigration`.
    pub fn config_file(self) -> &'static str {
        match self {
            Launcher::Prism => "prismlauncher.cfg",
            Launcher::PolyMc => "polymc.cfg",
            Launcher::MultiMc => "multimc.cfg",
        }
    }

    fn slug(self) -> &'static str {
        match self {
            Launcher::Prism => "prism",
            Launcher::PolyMc => "polymc",
            Launcher::MultiMc => "multimc",
        }
    }
}

/// How a data dir was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Location {
    /// The platform's data location (`AppDataLocation/..`).
    Standard,
    Flatpak,
    /// `PRISMLAUNCHER_DATA_DIR` / `POLYMC_DATA_DIR`.
    Environment,
    /// A launcher folder with `portable.txt` or `UserData/`.
    Portable,
    /// A folder the user chose.
    Chosen,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    pub launcher: Launcher,
    /// The data dir.
    pub path: PathBuf,
    pub location: Location,
    /// Its config file.
    pub config: PathBuf,
}

/// The machine, injected.
pub struct Roots<'a> {
    pub os: Os,
    pub env: &'a dyn Fn(&str) -> Option<String>,
    pub home: &'a Path,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{} is our own data folder", .0.display())]
    Same(PathBuf),
    #[error("{} already has launcher data (prismlauncher.cfg): it cannot be migrated into", .0.display())]
    TargetHasData(PathBuf),
    #[error("{}: {source}", .path.display())]
    Io { path: PathBuf, source: std::io::Error },
}

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> Error + '_ {
    move |source| Error::Io { path: path.to_owned(), source }
}

/// The places to look, most likely first.
pub fn candidates(roots: &Roots) -> Vec<(PathBuf, Location)> {
    let env = |k: &str| (roots.env)(k).filter(|v| !v.is_empty());
    let mut out = Vec::new();
    for var in ["PRISMLAUNCHER_DATA_DIR", "POLYMC_DATA_DIR"] {
        if let Some(dir) = env(var) {
            out.push((PathBuf::from(dir), Location::Environment));
        }
    }
    // `AppDataLocation/../../PolyMC` and `…/multimc` in `Application.cpp`.
    for app in ["PrismLauncher", "PolyMC", "multimc"] {
        out.push((bora_paths::persistent_data_path(roots.os, app, roots.env, roots.home), Location::Standard));
    }
    if roots.os == Os::Linux {
        let flatpak = roots.home.join(".var/app");
        out.push((flatpak.join("org.prismlauncher.PrismLauncher/data/PrismLauncher"), Location::Flatpak));
        out.push((flatpak.join("org.polymc.PolyMC/data/PolyMC"), Location::Flatpak));
    }
    out
}

/// The install in `path`: a data dir, or a launcher folder whose data is
/// next to it (`portable.txt`) or in `UserData/` (not on macOS, as in
/// `Application.cpp`).
pub fn inspect(path: &Path, location: Location, os: Os) -> Option<Install> {
    let found = |dir: &Path, location| {
        Launcher::ALL.into_iter().find_map(|launcher| {
            let config = dir.join(launcher.config_file());
            config.is_file().then(|| Install { launcher, path: dir.to_owned(), location, config })
        })
    };
    let portable = |l: Location| if l == Location::Chosen { Location::Portable } else { l };
    if os != Os::MacOs {
        let user_data = path.join("UserData");
        if user_data.is_dir()
            && let Some(install) = found(&user_data, portable(location))
        {
            return Some(install);
        }
        if path.join("portable.txt").is_file() {
            return found(path, portable(location));
        }
    }
    found(path, location)
}

/// The installs among the [`candidates`] and the `chosen` folders, each
/// once; `own` (our data dir) is left out.
pub fn detect(roots: &Roots, chosen: &[PathBuf], own: &Path) -> Vec<Install> {
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_owned());
    let own = real(own);
    let mut out: Vec<Install> = Vec::new();
    let all = candidates(roots).into_iter().chain(chosen.iter().map(|p| (p.clone(), Location::Chosen)));
    for (path, location) in all {
        let Some(install) = inspect(&path, location, roots.os) else { continue };
        let at = real(&install.path);
        if at != own && !out.iter().any(|i| real(&i.path) == at) {
            out.push(install);
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstancePreview {
    pub id: String,
    pub name: String,
    /// Bytes in its folder (links not followed).
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    pub instances: Vec<InstancePreview>,
    pub settings: PathBuf,
    /// Accounts in `accounts.json`; `None` without one.
    pub accounts: Option<usize>,
    /// Java installs the launcher downloaded (`JavaDir`), and `JavaPath`.
    pub javas: Vec<String>,
}

impl Preview {
    pub fn size(&self) -> u64 {
        self.instances.iter().map(|i| i.size).sum()
    }
}

/// The settings file, read with the rules of the Prism settings code.
struct Settings(Option<bora_config::IniFile>);

impl Settings {
    fn load(install: &Install) -> Settings {
        Settings(bora_config::IniFile::load_file(&install.config, bora_config::Flavor::native()).ok())
    }

    fn get(&self, key: &str, default: &str) -> String {
        self.0.as_ref().and_then(|ini| ini.get(key)).map(|v| v.to_qstring()).filter(|v| !v.is_empty()).unwrap_or_else(|| default.to_owned())
    }

    /// `InstanceDir` and `AdditionalInstanceDirs`.
    fn instance_roots(&self, data: &Path) -> Vec<PathBuf> {
        bora_instance::discovery::roots(data, &self.get("InstanceDir", "instances"), &self.get("AdditionalInstanceDirs", "[]"))
    }
}

fn size_of(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return 0 };
    if !meta.is_dir() {
        return if meta.is_file() { meta.len() } else { 0 };
    }
    std::fs::read_dir(path).into_iter().flatten().flatten().map(|e| size_of(&e.path())).sum()
}

/// MIG-03: what migrating would bring along. Only reads.
pub fn preview(install: &Install) -> Preview {
    let settings = Settings::load(install);
    let instances = bora_instance::discovery::discover(&settings.instance_roots(&install.path))
        .into_iter()
        .map(|d| {
            let ini = bora_config::IniFile::load_file(&d.path.join("instance.cfg"), bora_config::Flavor::native()).ok();
            let name = ini.as_ref().and_then(|i| i.get("name")).map(|v| v.to_qstring()).filter(|n| !n.is_empty()).unwrap_or_else(|| d.id.clone());
            InstancePreview { size: size_of(&d.path), id: d.id, name }
        })
        .collect();
    let accounts = std::fs::read(install.path.join("accounts.json")).ok().map(|data| {
        let json: serde_json::Value = serde_json::from_slice(&data).unwrap_or_default();
        json.get("accounts").and_then(|a| a.as_array()).map_or(0, Vec::len)
    });
    let java_dir = install.path.join(settings.get("JavaDir", "java"));
    let mut javas: Vec<String> = std::fs::read_dir(&java_dir).into_iter().flatten().flatten().filter(|e| e.path().is_dir()).map(|e| e.path().display().to_string()).collect();
    javas.sort();
    let java_path = settings.get("JavaPath", "");
    if !java_path.is_empty() && !javas.iter().any(|j| java_path.starts_with(j.as_str())) {
        javas.push(java_path);
    }
    Preview { instances, settings: install.config.clone(), accounts, javas }
}

/// The filter of `handleDataMigration`, on `/`-separated relative paths.
fn migrated(install: &Install, path: &str) -> bool {
    const FOLDERS: [&str; 8] = ["logs/", "accounts/", "assets/", "icons/", "instances/", "libraries/", "mods/", "themes/"];
    path == install.launcher.config_file()
        || path == Launcher::Prism.config_file()
        || path == "accounts.json"
        || FOLDERS.iter().any(|f| path.starts_with(f))
}

/// The files below `dir`, links followed (`FS::copy`'s default) but never in
/// a circle, broken links left out.
fn files(dir: &Path, base: &Path, parents: &mut Vec<PathBuf>, out: &mut Vec<String>) -> Result<(), Error> {
    let real = dir.canonicalize().map_err(io(dir))?;
    if parents.contains(&real) {
        return Ok(());
    }
    parents.push(real);
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir).map_err(io(dir))?.filter_map(Result::ok).map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        let Ok(meta) = std::fs::metadata(&path) else { continue };
        if meta.is_dir() {
            files(&path, base, parents, out)?;
        } else if meta.is_file() {
            let rel = path.strip_prefix(base).unwrap_or(&path);
            out.push(rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/"));
        }
    }
    parents.pop();
    Ok(())
}

/// MIG-02, "migrate": `DataMigrationTask` from `install` into `target`.
/// Like Prism, a target that already has a `prismlauncher.cfg` is refused.
/// The config files are copied last, so a failed copy can be repeated.
/// Without a `prismlauncher.cfg` in the source, the old config file is also
/// copied to that name, which Prism's `INISettingsObject` does on its next
/// start. Returns the files copied; `progress` gets done and total.
pub fn migrate(install: &Install, target: &Path, progress: &mut dyn FnMut(usize, usize)) -> Result<usize, Error> {
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_owned());
    if real(target) == real(&install.path) {
        return Err(Error::Same(target.to_owned()));
    }
    if target.join(Launcher::Prism.config_file()).exists() {
        return Err(Error::TargetHasData(target.to_owned()));
    }
    let mut all = Vec::new();
    files(&install.path, &install.path, &mut Vec::new(), &mut all)?;
    let (configs, mut todo): (Vec<String>, Vec<String>) = all.into_iter().filter(|f| migrated(install, f)).partition(|f| !f.contains('/'));
    todo.extend(configs);
    let total = todo.len();
    for (done, rel) in todo.iter().enumerate() {
        let (from, to) = (install.path.join(rel), target.join(rel));
        std::fs::create_dir_all(to.parent().unwrap_or(target)).map_err(io(&to))?;
        std::fs::copy(&from, &to).map_err(io(&from))?;
        progress(done + 1, total);
    }
    let prism = target.join(Launcher::Prism.config_file());
    if !prism.exists() && target.join(install.launcher.config_file()).exists() {
        std::fs::copy(target.join(install.launcher.config_file()), &prism).map_err(io(&prism))?;
    }
    Ok(total)
}

/// Files [`backup`] saves, relative to the data dir.
fn backed_up(install: &Install) -> Vec<PathBuf> {
    let wanted = |p: &Path| p.is_file() && p.extension().is_some_and(|e| e == "cfg" || e == "json");
    let top = |dir: &Path| -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| wanted(p)).collect();
        v.sort();
        v
    };
    let mut out = top(&install.path);
    for root in Settings::load(install).instance_roots(&install.path) {
        out.extend(top(&root));
        for found in bora_instance::discovery::discover(std::slice::from_ref(&root)) {
            out.extend(top(&found.path));
        }
    }
    out
}

/// MIG-04: a copy of the data dir's config and JSON files (its own, those
/// of the instance folders and of every instance) in a new
/// `<backups>/<launcher>-<local time>` folder, with the original paths below
/// it; files outside the data dir go below `external/`. Returns the folder.
pub fn backup(install: &Install, backups: &Path) -> Result<PathBuf, Error> {
    let stamp = jiff::Timestamp::now().to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%Y%m%d-%H%M%S").to_string();
    let base = backups.join(format!("{}-{stamp}", install.launcher.slug()));
    let folder = (0..).map(|n| if n == 0 { base.clone() } else { PathBuf::from(format!("{}-{n}", base.display())) }).find(|p| !p.exists()).unwrap_or(base);
    std::fs::create_dir_all(&folder).map_err(io(&folder))?;
    let mut listed = format!("{}\n", install.path.display());
    for file in backed_up(install) {
        let rel = match file.strip_prefix(&install.path) {
            Ok(rel) => rel.to_owned(),
            Err(_) => Path::new("external").join(file.components().filter(|c| matches!(c, std::path::Component::Normal(_))).collect::<PathBuf>()),
        };
        let to = folder.join(&rel);
        std::fs::create_dir_all(to.parent().unwrap_or(&folder)).map_err(io(&to))?;
        std::fs::copy(&file, &to).map_err(io(&file))?;
        listed += &format!("{}\n", rel.display());
    }
    // Where it came from, and what is in it.
    std::fs::write(folder.join("backup.txt"), listed).map_err(io(&folder))?;
    Ok(folder)
}

/// MIG-02, "open in place": after a [`backup`] into `backups`, `own` (our
/// persistent data dir) names the install's dir, which is then used as ours
/// on the next start. As Prism's `INISettingsObject` would, an old config
/// file is copied to `prismlauncher.cfg` when there is none. Returns the
/// backup folder.
pub fn open_in_place(install: &Install, own: &Path, backups: &Path) -> Result<PathBuf, Error> {
    let saved = backup(install, backups)?;
    let prism = install.path.join(Launcher::Prism.config_file());
    if !prism.exists() {
        std::fs::copy(&install.config, &prism).map_err(io(&prism))?;
    }
    std::fs::create_dir_all(own).map_err(io(own))?;
    let location = own.join(bora_paths::LOCATION_FILE);
    bora_config::fsx::atomic_write(&location, format!("{}\n", install.path.display()).as_bytes()).map_err(io(&location))?;
    Ok(saved)
}

/// The dir opened in place, if any.
pub fn opened_in_place(own: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(own.join(bora_paths::LOCATION_FILE)).ok()?;
    Some(PathBuf::from(text.trim())).filter(|p| p.is_absolute())
}

/// Uses our own data dir again from the next start.
pub fn close_in_place(own: &Path) -> Result<(), Error> {
    let location = own.join(bora_paths::LOCATION_FILE);
    match std::fs::remove_file(&location) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(io(&location)(e)),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn write(path: &Path, data: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, data).unwrap();
    }

    /// A data dir as each launcher leaves it.
    fn fake(dir: &Path, launcher: Launcher) {
        write(&dir.join(launcher.config_file()), "[General]\nConfigVersion=1.3\nUnknownGlobal=1\n");
        write(&dir.join("accounts.json"), r#"{"accounts":[{"type":"MSA"},{"type":"Offline"}],"formatVersion":3}"#);
        write(&dir.join("instances/instgroups.json"), r#"{"formatVersion":"1","groups":{}}"#);
        write(&dir.join("instances/One/instance.cfg"), "[General]\nname=First one\nUnknownKey=x\n");
        write(&dir.join("instances/One/mmc-pack.json"), "{}");
        write(&dir.join("instances/One/.minecraft/options.txt"), "12345");
        write(&dir.join("instances/Two/instance.cfg"), "[General]\n");
        write(&dir.join("java/java-runtime-delta/bin/java"), "");
        write(&dir.join("meta/index.json"), "{}");
        write(&dir.join("logs/old.log"), "log");
        write(&dir.join("unknown-file.txt"), "u");
    }

    fn roots<'a>(home: &'a Path, env: &'a dyn Fn(&str) -> Option<String>, os: Os) -> Roots<'a> {
        Roots { os, env, home }
    }

    #[test]
    fn finds_each_launcher_where_it_lives() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let vars: HashMap<&str, String> = [("PRISMLAUNCHER_DATA_DIR", tmp.path().join("env-prism").display().to_string())].into();
        let env = |k: &str| vars.get(k).cloned();
        fake(&home.join(".local/share/PrismLauncher"), Launcher::Prism);
        fake(&home.join(".local/share/multimc"), Launcher::MultiMc);
        fake(&home.join(".var/app/org.prismlauncher.PrismLauncher/data/PrismLauncher"), Launcher::Prism);
        fake(&home.join(".var/app/org.polymc.PolyMC/data/PolyMC"), Launcher::PolyMc);
        fake(&tmp.path().join("env-prism"), Launcher::Prism);
        // Portable: next to the launcher, or in UserData.
        fake(&tmp.path().join("portable"), Launcher::Prism);
        write(&tmp.path().join("portable/portable.txt"), "");
        fake(&tmp.path().join("windows/UserData"), Launcher::Prism);
        // Something that is not a launcher.
        std::fs::create_dir_all(tmp.path().join("nothing")).unwrap();
        // Our own dir is never offered.
        let own = home.join(".local/share/Bora");
        fake(&own, Launcher::Prism);

        let chosen = [tmp.path().join("portable"), tmp.path().join("windows"), tmp.path().join("nothing"), home.join(".local/share/multimc")];
        let found = detect(&roots(&home, &env, Os::Linux), &chosen, &own);
        let seen: Vec<(Launcher, Location, String)> = found
            .iter()
            .map(|i| (i.launcher, i.location, i.path.strip_prefix(tmp.path()).unwrap().display().to_string()))
            .collect();
        assert_eq!(
            seen,
            [
                (Launcher::Prism, Location::Environment, "env-prism".into()),
                (Launcher::Prism, Location::Standard, "home/.local/share/PrismLauncher".into()),
                (Launcher::MultiMc, Location::Standard, "home/.local/share/multimc".into()),
                (Launcher::Prism, Location::Flatpak, "home/.var/app/org.prismlauncher.PrismLauncher/data/PrismLauncher".into()),
                (Launcher::PolyMc, Location::Flatpak, "home/.var/app/org.polymc.PolyMC/data/PolyMC".into()),
                (Launcher::Prism, Location::Portable, "portable".into()),
                (Launcher::Prism, Location::Portable, "windows/UserData".into()),
            ]
        );
        assert_eq!(found[2].config, home.join(".local/share/multimc/multimc.cfg"));
    }

    #[test]
    fn platform_locations() {
        let home = Path::new("/u");
        let none = |_: &str| None;
        let paths = |os| candidates(&roots(home, &none, os)).into_iter().map(|(p, _)| p.display().to_string()).collect::<Vec<_>>();
        assert_eq!(paths(Os::MacOs), ["/u/Library/Application Support/PrismLauncher", "/u/Library/Application Support/PolyMC", "/u/Library/Application Support/multimc"]);
        assert_eq!(paths(Os::Windows), ["/u/AppData/Roaming/PrismLauncher", "/u/AppData/Roaming/PolyMC", "/u/AppData/Roaming/multimc"]);
        assert_eq!(paths(Os::Linux).len(), 5);
        // macOS has no portable mode.
        let tmp = tempfile::tempdir().unwrap();
        fake(&tmp.path().join("UserData"), Launcher::Prism);
        assert!(inspect(tmp.path(), Location::Chosen, Os::MacOs).is_none());
        assert!(inspect(tmp.path(), Location::Chosen, Os::Windows).is_some());
    }

    /// Every file below `dir` with its bytes.
    fn snapshot(dir: &Path) -> Vec<(String, Vec<u8>)> {
        let mut all = Vec::new();
        files(dir, dir, &mut Vec::new(), &mut all).unwrap();
        all.into_iter().map(|f| (f.clone(), std::fs::read(dir.join(&f)).unwrap())).collect()
    }

    #[test]
    fn preview_reads_without_writing() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("PolyMC");
        fake(&dir, Launcher::PolyMc);
        let before = snapshot(&dir);
        let install = inspect(&dir, Location::Chosen, Os::Linux).unwrap();
        assert_eq!(install.launcher, Launcher::PolyMc);
        let p = preview(&install);
        assert_eq!(p.instances, [InstancePreview { id: "One".into(), name: "First one".into(), size: 38 + 2 + 5 }, InstancePreview { id: "Two".into(), name: "Two".into(), size: 10 }]);
        assert_eq!(p.size(), 55);
        assert_eq!(p.settings, dir.join("polymc.cfg"));
        assert_eq!(p.accounts, Some(2));
        assert_eq!(p.javas, [dir.join("java/java-runtime-delta").display().to_string()]);
        assert_eq!(snapshot(&dir), before);
        // Instances elsewhere, as the settings say.
        write(&dir.join("polymc.cfg"), &format!("[General]\nInstanceDir={}\n", tmp.path().join("elsewhere").display()));
        write(&tmp.path().join("elsewhere/Far/instance.cfg"), "");
        assert_eq!(preview(&install).instances.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["Far"]);
        std::fs::remove_file(dir.join("accounts.json")).unwrap();
        assert_eq!(preview(&install).accounts, None);
    }

    #[test]
    fn migrating_copies_what_prism_copies_and_leaves_the_source() {
        let tmp = tempfile::tempdir().unwrap();
        let (dir, ours) = (tmp.path().join("multimc"), tmp.path().join("ours"));
        fake(&dir, Launcher::MultiMc);
        let before = snapshot(&dir);
        let install = inspect(&dir, Location::Chosen, Os::Linux).unwrap();
        let mut seen = Vec::new();
        let copied = migrate(&install, &ours, &mut |d, t| seen.push((d, t))).unwrap();
        let got: Vec<String> = snapshot(&ours).into_iter().map(|(f, _)| f).collect();
        assert_eq!(got, ["accounts.json", "instances/One/.minecraft/options.txt", "instances/One/instance.cfg", "instances/One/mmc-pack.json", "instances/Two/instance.cfg", "instances/instgroups.json", "logs/old.log", "multimc.cfg", "prismlauncher.cfg"]);
        assert_eq!(copied, 8);
        assert_eq!(seen.last(), Some(&(8, 8)));
        // Byte for byte, unknown keys and all.
        assert_eq!(std::fs::read(ours.join("instances/One/instance.cfg")).unwrap(), std::fs::read(dir.join("instances/One/instance.cfg")).unwrap());
        assert_eq!(std::fs::read(ours.join("prismlauncher.cfg")).unwrap(), std::fs::read(dir.join("multimc.cfg")).unwrap());
        assert_eq!(snapshot(&dir), before);
        // Once there is data, Prism refuses as well.
        assert!(matches!(migrate(&install, &ours, &mut |_, _| {}), Err(Error::TargetHasData(_))));
        assert!(matches!(migrate(&install, &dir, &mut |_, _| {}), Err(Error::Same(_))));
    }

    #[test]
    fn opening_in_place_backs_up_first() {
        let tmp = tempfile::tempdir().unwrap();
        let (dir, own, backups) = (tmp.path().join("PolyMC"), tmp.path().join("own"), tmp.path().join("own/backups"));
        fake(&dir, Launcher::PolyMc);
        let before = snapshot(&dir);
        let install = inspect(&dir, Location::Chosen, Os::Linux).unwrap();
        let saved = open_in_place(&install, &own, &backups).unwrap();
        assert!(saved.starts_with(&backups) && saved.file_name().unwrap().to_string_lossy().starts_with("polymc-"));
        let kept: Vec<String> = snapshot(&saved).into_iter().map(|(f, _)| f).collect();
        assert_eq!(kept, ["accounts.json", "backup.txt", "instances/One/instance.cfg", "instances/One/mmc-pack.json", "instances/Two/instance.cfg", "instances/instgroups.json", "polymc.cfg"]);
        for (file, data) in &before {
            if let Ok(copy) = std::fs::read(saved.join(file)) {
                assert_eq!(&copy, data, "{file}");
            }
        }
        // The only change to the other dir: what Prism itself would copy.
        let after = snapshot(&dir);
        assert_eq!(after.len(), before.len() + 1);
        assert_eq!(std::fs::read(dir.join("prismlauncher.cfg")).unwrap(), std::fs::read(dir.join("polymc.cfg")).unwrap());
        assert_eq!(opened_in_place(&own), Some(dir.clone()));
        // And the data dir resolution follows it.
        let read = |p: &Path| std::fs::read_to_string(p).ok();
        let resolved = bora_paths::follow_location(bora_paths::DataDir { path: own.clone(), adjusted_by: bora_paths::AdjustedBy::PersistentDataPath, portable: false }, &read);
        assert_eq!(resolved.path, dir);
        // A second backup does not replace the first.
        assert_ne!(backup(&install, &backups).unwrap(), saved);
        close_in_place(&own).unwrap();
        close_in_place(&own).unwrap();
        assert_eq!(opened_in_place(&own), None);
    }
}
