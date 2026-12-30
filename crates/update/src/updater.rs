//! The `bora-updater` program (`PrismUpdaterApp`,
//! `updater/prismupdater/PrismUpdater.cpp`), without its Qt dialogs: what
//! Prism asks in a dialog is an option here (`--ignore-lock`), and errors go
//! to stderr and the logs (D-047).
//!
//! Exit codes as Prism's: 0 done / no update, 1 failed, 2 aborted, 10 the
//! unpacked updater could not be started, 100 an update is available
//! (`--check-only`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::assets::{Platform, valid_assets};
use crate::fetch::Fetcher;
use crate::install::{self, UpdateLog};
use crate::markers::{self, CHANGELOG, DOWNLOAD_DIR, LOCK, Lock};
use crate::release::{self, CurrentVersion, Release};
use crate::settings::{UpdateSettings, now};
use crate::signature::{PublicKey, SIGNATURE_SUFFIX};
use crate::source::ReleaseSource;
use crate::{Error, LAUNCHER_BINARY, UPDATER_BINARY};

pub const EXIT_OK: i32 = 0;
pub const EXIT_FAILED: i32 = 1;
pub const EXIT_ABORTED: i32 = 2;
pub const EXIT_NO_NEW_UPDATER: i32 = 10;
pub const EXIT_UPDATE_AVAILABLE: i32 = 100;

/// The command line (`PrismUpdaterApp`'s `QCommandLineParser` options).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    /// `-d, --dir`
    pub dir: Option<PathBuf>,
    /// `-V, --bora-version` (Prism: `--prism-version`)
    pub version: Option<String>,
    /// `-I, --install-version`
    pub install_version: Option<String>,
    /// `-U, --update-url`
    pub update_url: Option<String>,
    /// `-c, --check-only`
    pub check_only: bool,
    /// `-p, --pre-release`
    pub pre_release: bool,
    /// `-F, --force`
    pub force: bool,
    /// `-l, --list`
    pub list: bool,
    /// `--debug`
    pub debug: bool,
    /// Bora: go on although an update lock is present (Prism asks).
    pub ignore_lock: bool,
}

impl Options {
    /// `-x value`, `--long value`, `--long=value` (after the program name);
    /// `Err` with the message for unknown options or missing values.
    /// `--help` and `--version` are the caller's.
    pub fn parse(args: &[String]) -> Result<Options, String> {
        let mut o = Options::default();
        let mut i = 1;
        while i < args.len() {
            let arg = &args[i];
            let (name, inline) = match arg.split_once('=') {
                Some((n, v)) if n.starts_with("--") => (n.to_owned(), Some(v.to_owned())),
                _ => (arg.clone(), None),
            };
            let value = |i: &mut usize| -> Result<String, String> {
                if let Some(v) = &inline {
                    return Ok(v.clone());
                }
                *i += 1;
                args.get(*i).cloned().ok_or_else(|| format!("Missing value after '{arg}'."))
            };
            match name.as_str() {
                "-d" | "--dir" => o.dir = Some(PathBuf::from(value(&mut i)?)),
                "-V" | "--bora-version" => o.version = Some(value(&mut i)?),
                "-I" | "--install-version" => o.install_version = Some(value(&mut i)?),
                "-U" | "--update-url" => o.update_url = Some(value(&mut i)?),
                "-c" | "--check-only" => o.check_only = true,
                "-p" | "--pre-release" => o.pre_release = true,
                "-F" | "--force" => o.force = true,
                "-l" | "--list" => o.list = true,
                "--debug" => o.debug = true,
                "--ignore-lock" => o.ignore_lock = true,
                _ => return Err(format!("Unknown option '{arg}'.")),
            }
            i += 1;
        }
        Ok(o)
    }
}

/// `--help`.
pub const HELP: &str = "Usage: bora-updater [options]
An auto-updater for Bora

Options:
  -d, --dir <directory>                Use a custom path as application root (use '.' for current directory).
  -V, --bora-version <version>         Use this version as the installed launcher version.
  -I, --install-version <version name> Install a specific version.
  -U, --update-url <url>               Update from the specified repo (owner/repo, GitHub URL or releases API URL).
  -c, --check-only                     Only check if an update is needed. Exit status 100 if true, 0 if false (or non 0 if there was an error).
  -p, --pre-release                    Allow updating to pre-release releases
  -F, --force                          Force an update, even if one is not needed.
  -l, --list                           List available releases.
  --debug                              Log debug to console.
  --ignore-lock                        Update although an update lock file is present.
  -h, --help                           Displays help on commandline options.
  -v, --version                        Displays version information.
";

/// Starting other programs (the unpacked updater, the launcher, an
/// installer); tests record instead.
pub trait Spawner: Send + Sync {
    fn spawn_detached(&self, program: &Path, args: &[String], cwd: Option<&Path>) -> std::io::Result<()>;
}

/// `QProcess::startDetached`.
pub struct RealSpawner;

impl Spawner for RealSpawner {
    fn spawn_detached(&self, program: &Path, args: &[String], cwd: Option<&Path>) -> std::io::Result<()> {
        let mut cmd = std::process::Command::new(program);
        cmd.args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        if let Some(cwd) = cwd {
            cmd.current_dir(cwd);
        }
        cmd.spawn().map(drop)
    }
}

/// What the updater knows about where it runs.
pub struct Context {
    /// The installation root (where `bora` and `bora-updater` are).
    pub root: PathBuf,
    /// The data dir.
    pub data: PathBuf,
    pub portable: bool,
    /// `$APPIMAGE` when running from an AppImage.
    pub appimage: Option<PathBuf>,
    pub flatpak: bool,
    pub platform: Platform,
    /// The running launcher's version (this binary's, unless `--bora-version`).
    pub version: String,
    pub git_commit: String,
    /// `BORA_UPDATE_PUBKEY`; without one nothing is installed (D-047a).
    pub key: Option<PublicKey>,
    /// `BORA_UPDATE_URL`.
    pub built_in_source: Option<String>,
    pub spawner: Box<dyn Spawner>,
    /// `moveAndFinishUpdate` waits 2 s for the old updater to exit.
    pub finish_delay: Duration,
}

impl Context {
    /// `PrismUpdaterApp`'s constructor, for the binary at `exe`: the root is
    /// its folder (where the launcher looks for `portable.txt`, D-047); the
    /// data dir is `--dir`, `BORA_DATA_DIR`, `UserData`, the root if
    /// portable, or `default_data`.
    pub fn detect(exe: &Path, opts: &Options, default_data: PathBuf, env: &dyn Fn(&str) -> Option<String>) -> Self {
        let root = exe.parent().map(Path::to_owned).unwrap_or_default();
        let user_data = root.join("UserData");
        let portable_txt = root.join("portable.txt").exists();
        let (data, portable) = if let Some(dir) = &opts.dir {
            (dir.clone(), user_data.is_dir() || portable_txt)
        } else if let Some(dir) = env("BORA_DATA_DIR").filter(|d| !d.is_empty()) {
            (PathBuf::from(dir), portable_txt)
        } else if user_data.is_dir() {
            (user_data, true)
        } else if portable_txt {
            (root.clone(), true)
        } else {
            (default_data, false)
        };
        let data = std::path::absolute(&data).unwrap_or(data);
        // binPath.startsWith("/tmp/.mount_")
        let appimage_mount = root.to_string_lossy().starts_with("/tmp/.mount_");
        let appimage = appimage_mount.then(|| env("APPIMAGE").filter(|a| !a.is_empty()).map(PathBuf::from)).flatten();
        let flatpak = env("FLATPAK_ID").is_some_and(|v| !v.is_empty()) || Path::new("/.flatpak-info").exists();
        Context {
            platform: Platform::current(portable, appimage_mount),
            root,
            data,
            portable,
            appimage,
            flatpak,
            version: env!("CARGO_PKG_VERSION").to_owned(),
            git_commit: option_env!("BORA_GIT_COMMIT").unwrap_or_default().to_owned(),
            key: PublicKey::embedded(),
            built_in_source: ReleaseSource::built_in(),
            spawner: Box::new(RealSpawner),
            finish_delay: Duration::from_secs(2),
        }
    }
}

/// What a run printed and how it ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub code: i32,
    /// For stdout (`--check-only`, `--list`).
    pub stdout: String,
    /// Why it failed (`fail`/`abort`: `qCritical`), for stderr.
    pub error: Option<String>,
}

impl Outcome {
    fn code(code: i32) -> Self {
        Outcome { code, stdout: String::new(), error: None }
    }
}

/// The `--check-only` answer: `Name:`, `Version:` (the tag), `TimeStamp:`,
/// then the release notes.
pub fn check_output(r: &Release) -> String {
    format!("Name: {}\nVersion: {}\nTimeStamp: {}\n{}\n", r.name, r.tag_name, r.created_at, r.body)
}

/// The source to use: `--update-url`, else `update_url` in `bora_update.cfg`,
/// else the built-in one.
pub fn source(ctx: &Context, opts: &Options) -> Result<ReleaseSource, Error> {
    let chosen = opts.update_url.clone().or_else(|| UpdateSettings::load(&ctx.data).update_url()).or_else(|| ctx.built_in_source.clone());
    match chosen {
        Some(s) => ReleaseSource::parse(&s),
        None => Err(Error::Source("no update source is configured for this build (D-047)".into())),
    }
}

/// The whole run (`PrismUpdaterApp` from construction to `exit`).
pub async fn run(ctx: &Context, opts: &Options, log: &UpdateLog) -> Outcome {
    let say = |msg: &str| log.log(msg);
    if let Some(target) = install::read_unpack_marker(&ctx.root) {
        // we are the updater of an unpacked release
        tokio::time::sleep(ctx.finish_delay).await;
        let ok = install::finish(&ctx.root, &target, &ctx.data, log);
        let exe = target.join(LAUNCHER_BINARY);
        if let Err(e) = ctx.spawner.spawn_detached(&exe, &[], Some(&target)) {
            say(&format!("Failed to start {}: {e}", exe.display()));
        }
        return Outcome::code(if ok { EXIT_OK } else { EXIT_FAILED });
    }
    match run_checked(ctx, opts, log).await {
        Ok(o) => o,
        Err((code, e)) => {
            let msg = e.to_string();
            if opts.check_only || opts.list {
                // not an update attempt: the update log stays as it was
                (log.debug)(&msg);
            } else {
                say(&msg);
            }
            Outcome { code, stdout: String::new(), error: Some(msg) }
        }
    }
}

type Failure = (i32, Error);

fn fail(e: Error) -> Failure {
    (EXIT_FAILED, e)
}

async fn run_checked(ctx: &Context, opts: &Options, log: &UpdateLog) -> Result<Outcome, Failure> {
    if cfg!(target_os = "macos") {
        return Err(fail(Error::Refused("The updater does not support installations on MacOS".into())));
    }
    if !ctx.root.join(LAUNCHER_BINARY).is_file() {
        return Err(fail(Error::Refused("Unsupported Installation: the updater can not find the main executable.".into())));
    }
    let source = source(ctx, opts).map_err(fail)?;
    (log.debug)(&format!("Fetching release list from {}", source.api_url));
    let fetcher = Fetcher::new().map_err(fail)?;
    let releases = fetcher.releases(&source).await.map_err(fail)?;
    (log.debug)(&format!("found {} releases", releases.len()));
    if opts.list {
        return Ok(Outcome { stdout: release::list_text(&releases), ..Outcome::code(EXIT_OK) });
    }
    let version = opts.version.clone().unwrap_or_else(|| ctx.version.clone());
    let current = CurrentVersion::parse(&version).ok_or_else(|| fail(Error::Format(format!("'{version}' is not a version"))))?;
    let Some(latest) = release::latest(&releases, opts.pre_release) else {
        return Ok(Outcome::code(EXIT_OK));
    };
    (log.debug)(&format!("Latest release {}", latest.tag_name));
    let need = release::need_update(&current, latest);
    if opts.check_only {
        return Ok(if need { Outcome { stdout: check_output(latest), ..Outcome::code(EXIT_UPDATE_AVAILABLE) } } else { Outcome::code(EXIT_OK) });
    }
    if ctx.flatpak {
        return Err(fail(Error::Refused("Actions outside of checking if an update is available are not supported when running the flatpak version of Bora.".into())));
    }
    if !(need || opts.force || opts.install_version.is_some()) {
        return Ok(Outcome::code(EXIT_OK));
    }
    let chosen = match &opts.install_version {
        Some(v) => {
            let wanted = release::tag_version(v);
            releases
                .iter()
                .find(|r| r.version == wanted)
                .ok_or_else(|| fail(Error::Refused(format!("No release for version! Can not find a release for specified version {v}"))))?
        }
        None => latest,
    };
    perform_update(ctx, opts, log, &fetcher, chosen, &version).await
}

/// `performUpdate` → `downloadAsset` → `performInstall`, with the signature
/// check (D-047a) between download and install.
async fn perform_update(ctx: &Context, opts: &Options, log: &UpdateLog, fetcher: &Fetcher, chosen: &Release, version: &str) -> Result<Outcome, Failure> {
    // D-047a: never install unverified
    let Some(key) = &ctx.key else {
        return Err(fail(Error::Refused("This build has no update signing key; updates are refused.".into())));
    };
    let lock_path = markers::path(&ctx.data, LOCK);
    if lock_path.exists() && !opts.ignore_lock {
        let lock = Lock::read(&lock_path).unwrap_or_default();
        return Err((
            EXIT_ABORTED,
            Error::Refused(format!(
                "Update already in progress: the lock file {} is present (from {} to {}, target {}). Check the update log at {}; run with --ignore-lock to go on anyway.",
                lock_path.display(),
                lock.from,
                lock.to,
                lock.target,
                log.path().display()
            )),
        ));
    }
    log.clear();
    log.log(&format!("Updating to {}", chosen.tag_name));
    let valid = valid_assets(&chosen.assets, &ctx.platform);
    let asset = match valid.as_slice() {
        [] => {
            return Err(fail(Error::Refused(format!(
                "Release {} has no valid assets for this platform: {} portable: {}",
                chosen.tag_name,
                ctx.platform.artifact,
                if ctx.portable { "yes" } else { "no" }
            ))));
        }
        // Prism asks which one (SelectReleaseAssetDialog); the first is taken
        [first, ..] => *first,
    };
    let sig_name = format!("{}{SIGNATURE_SUFFIX}", asset.name);
    let Some(sig_asset) = chosen.assets.iter().find(|a| a.name == sig_name) else {
        return Err(fail(Error::Signature(format!("the release has no signature {sig_name}"))));
    };
    log.log(&format!("will install {}", asset.name));
    let dir = ctx.data.join(DOWNLOAD_DIR);
    let _ = std::fs::remove_dir_all(&dir);
    let file = fetcher.asset(asset, &dir).await.map_err(fail)?;
    let signature = fetcher.text(&sig_asset.browser_download_url).await.map_err(fail)?;
    let trusted = key.verify_file(&file, &asset.name, &signature).map_err(|e| {
        let _ = std::fs::remove_file(&file);
        fail(e)
    })?;
    log.log(&format!("Signature verified ({trusted})"));
    let result = perform_install(ctx, log, chosen, &file, version);
    // an installer that was started still needs its file
    let installer_running = result.as_ref().is_ok_and(|o| o.code == EXIT_OK) && ctx.appimage.is_none() && !is_archive(&file);
    if !installer_running {
        let _ = std::fs::remove_dir_all(&dir);
    }
    result
}

fn is_archive(file: &Path) -> bool {
    let name = file.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    name.ends_with(".zip") || name.ends_with(".tar.gz")
}

/// `performInstall`.
fn perform_install(ctx: &Context, log: &UpdateLog, chosen: &Release, file: &Path, version: &str) -> Result<Outcome, Failure> {
    let lock_path = markers::path(&ctx.data, LOCK);
    if let Err(e) = std::fs::write(markers::path(&ctx.data, CHANGELOG), &chosen.body) {
        log.log(&format!("Failed to write changelog: {e}"));
    }
    log.log(&format!("Updating from {version} to {}", chosen.tag_name));

    if let Some(appimage) = &ctx.appimage {
        let r = install::replace_appimage(file, appimage, log);
        let ok = r.is_ok();
        let _ = std::fs::copy(log.path(), markers::path(&ctx.data, if ok { markers::SUCCESS } else { markers::FAIL }));
        r.map_err(fail)?;
        if let Err(e) = ctx.spawner.spawn_detached(appimage, &[], None) {
            log.log(&format!("Failed to start {}: {e}", appimage.display()));
        }
        return Ok(Outcome::code(EXIT_OK));
    }

    if ctx.portable || is_archive(file) {
        let lock = Lock { timestamp: Some(now()), from: version.to_owned(), to: chosen.tag_name.clone(), target: ctx.root.display().to_string(), data_path: ctx.data.display().to_string() };
        lock.write(&lock_path).map_err(fail)?;
        log.log(&format!("Updating portable install at {}", ctx.root.display()));
        return unpack_and_install(ctx, log, file, version);
    }
    log.log(&format!("Running installer file at {}", file.display()));
    let started = ctx.spawner.spawn_detached(file, &[], None);
    log.log(&format!("Process start result: {}", if started.is_ok() { "yes" } else { "no" }));
    started.map(|_| Outcome::code(EXIT_OK)).map_err(|e| fail(e.into()))
}

/// `unpackAndInstall`: backup, unpack, hand over to the unpacked updater.
/// Bora restores the backup when unpacking or the hand-over fails.
fn unpack_and_install(ctx: &Context, log: &UpdateLog, archive: &Path, version: &str) -> Result<Outcome, Failure> {
    log.log("Backing up install");
    let rollback = |backup: &Path, why: Error| {
        install::restore_backup(backup, &ctx.root, log);
        let _ = std::fs::copy(log.path(), markers::path(&ctx.data, markers::FAIL));
        let _ = std::fs::remove_file(markers::path(&ctx.data, LOCK));
        why
    };
    let backup = install::backup_app_dir(&ctx.root, &ctx.data, version, &ctx.git_commit, log).map_err(|e| {
        let _ = std::fs::remove_file(markers::path(&ctx.data, LOCK));
        fail(e)
    })?;
    let release = install::unpack_archive(archive, &ctx.data, log).map_err(|e| fail(rollback(&backup, e)))?;
    let new_updater = release.join(UPDATER_BINARY);
    if !new_updater.is_file() {
        return Err(fail(rollback(&backup, Error::Refused(format!("the release has no {UPDATER_BINARY}")))));
    }
    install::write_unpack_marker(&release, &ctx.root).map_err(|e| fail(rollback(&backup, e)))?;
    log.log(&format!("Starting new updater at '{}'", new_updater.display()));
    let args = vec!["-d".to_owned(), ctx.data.display().to_string()];
    if let Err(e) = ctx.spawner.spawn_detached(&new_updater, &args, Some(&release)) {
        log.log(&format!("Failed to launch '{}' {e}", new_updater.display()));
        let _ = rollback(&backup, e.into());
        return Ok(Outcome::code(EXIT_NO_NEW_UPDATER));
    }
    Ok(Outcome::code(EXIT_OK))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        std::iter::once("bora-updater").chain(list.iter().copied()).map(String::from).collect()
    }

    #[test]
    fn prisms_options() {
        let o = Options::parse(&args(&["--check-only", "--dir", "/data", "--debug", "--pre-release"])).unwrap();
        assert_eq!(o, Options { check_only: true, dir: Some("/data".into()), debug: true, pre_release: true, ..Default::default() });
        let o = Options::parse(&args(&["-d", "/d", "-I", "v1.0.1", "-U", "x", "--update-url=someone/bora", "-F", "-l", "-V", "1.0.0", "--ignore-lock"])).unwrap();
        assert_eq!(o.install_version.as_deref(), Some("v1.0.1"));
        assert_eq!(o.update_url.as_deref(), Some("someone/bora"));
        assert_eq!(o.version.as_deref(), Some("1.0.0"));
        assert!(o.force && o.list && o.ignore_lock);
        assert!(Options::parse(&args(&["--dir"])).is_err());
        assert!(Options::parse(&args(&["--select-ui"])).is_err());
    }

    #[test]
    fn detects_portable_and_data() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("app");
        std::fs::create_dir_all(&root).unwrap();
        let exe = root.join(UPDATER_BINARY);
        let none = |_: &str| None;
        let ctx = Context::detect(&exe, &Options::default(), dir.path().join("home"), &none);
        assert_eq!((ctx.data.clone(), ctx.portable), (dir.path().join("home"), false));
        std::fs::write(root.join("portable.txt"), "").unwrap();
        let ctx = Context::detect(&exe, &Options::default(), dir.path().join("home"), &none);
        assert_eq!((ctx.data.clone(), ctx.portable), (root.clone(), true));
        std::fs::create_dir_all(root.join("UserData")).unwrap();
        let ctx = Context::detect(&exe, &Options::default(), dir.path().join("home"), &none);
        assert_eq!(ctx.data, root.join("UserData"));
        let elsewhere = dir.path().join("elsewhere");
        let env = |k: &str| (k == "BORA_DATA_DIR").then(|| elsewhere.display().to_string());
        let ctx = Context::detect(&exe, &Options::default(), dir.path().join("home"), &env);
        assert_eq!((ctx.data, ctx.portable), (elsewhere.clone(), true));
        let cmd = dir.path().join("cmd");
        let ctx = Context::detect(&exe, &Options { dir: Some(cmd.clone()), ..Default::default() }, dir.path().join("home"), &none);
        assert_eq!(ctx.data, cmd);
        assert!(ctx.appimage.is_none() && !ctx.platform.appimage);
    }
}
