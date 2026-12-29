//! The launcher's side of updating (`updater/PrismExternalUpdater.cpp`):
//! run `bora-updater --check-only`, read its answer, decide whether to offer
//! the update (skipped versions), start the install, and when to check next.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::settings::UpdateSettings;
use crate::source::ReleaseSource;
use crate::updater::{EXIT_FAILED, EXIT_OK, EXIT_UPDATE_AVAILABLE};
use crate::UPDATER_BINARY;

/// The updater next to the launcher (Prism: `bin/prismlauncher_updater`,
/// the launcher's folder on Linux).
pub fn updater_path(exe_dir: &Path) -> PathBuf {
    exe_dir.join(UPDATER_BINARY)
}

/// `Application::updaterEnabled`: the updater is there and a release source
/// is configured (built in or in `bora_update.cfg`, D-047).
pub fn enabled(exe_dir: &Path, data: &Path) -> bool {
    updater_path(exe_dir).is_file() && (ReleaseSource::built_in().is_some() || UpdateSettings::load(data).update_url().is_some())
}

/// What a check found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckResult {
    /// Exit 0: "You are running the latest version."
    NoUpdate,
    /// Exit 100.
    Available { name: String, tag: String, timestamp: String, notes: String },
    /// Exit 1: "There was an error running the update check." (stderr as details)
    Error { details: String },
    /// Another exit code.
    Unknown { code: i32, stdout: String, stderr: String },
    /// "Update Check Failed": the updater did not start or did not finish.
    Failed { reason: String },
}

/// `StringUtils::splitFirst(s, sep)`.
fn split_first<'a>(s: &'a str, sep: &str) -> (&'a str, &'a str) {
    s.split_once(sep).unwrap_or((s, ""))
}

/// The `switch (exitCode)` of `checkForUpdates`.
pub fn parse(code: i32, stdout: &str, stderr: &str) -> CheckResult {
    match code {
        EXIT_OK => CheckResult::NoUpdate,
        EXIT_FAILED => CheckResult::Error { details: stderr.to_owned() },
        EXIT_UPDATE_AVAILABLE => {
            let (first, rest) = split_first(stdout, "\n");
            let (second, rest) = split_first(rest, "\n");
            let (third, notes) = split_first(rest, "\n");
            let value = |line: &str| split_first(line, ": ").1.trim().to_owned();
            CheckResult::Available { name: value(first), tag: value(second), timestamp: value(third), notes: notes.to_owned() }
        }
        code => CheckResult::Unknown { code, stdout: stdout.to_owned(), stderr: stderr.to_owned() },
    }
}

/// `--check-only --dir <data> --debug [--pre-release]`.
pub fn check_args(data: &Path, allow_beta: bool) -> Vec<String> {
    let mut args = vec!["--check-only".into(), "--dir".into(), data.display().to_string(), "--debug".into()];
    if allow_beta {
        args.push("--pre-release".into());
    }
    args
}

/// `--dir <data> --install-version <tag> [--pre-release]` (`performUpdate`).
pub fn install_args(data: &Path, tag: &str, allow_beta: bool) -> Vec<String> {
    let mut args = vec!["--dir".into(), data.display().to_string(), "--install-version".into(), tag.to_owned()];
    if allow_beta {
        args.push("--pre-release".into());
    }
    args
}

/// Runs the check (blocking: call it off the UI thread). Prism waits 5 s
/// for the start and 60 s for the end.
pub fn run(updater: &Path, data: &Path, allow_beta: bool) -> CheckResult {
    run_with_timeout(updater, &check_args(data, allow_beta), Duration::from_secs(60))
}

fn run_with_timeout(updater: &Path, args: &[String], timeout: Duration) -> CheckResult {
    let child = Command::new(updater).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return CheckResult::Failed { reason: format!("Failed to start after 5 seconds\nReason: {e}.") },
    };
    // read both pipes while waiting, so a chatty updater cannot block on a full pipe
    let out = child.stdout.take().map(|mut s| std::thread::spawn(move || read_all(&mut s)));
    let err = child.stderr.take().map(|mut s| std::thread::spawn(move || read_all(&mut s)));
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if start.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return CheckResult::Failed { reason: format!("Updater failed to close {} seconds", timeout.as_secs()) };
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return CheckResult::Failed { reason: e.to_string() },
        }
    };
    let join = |h: Option<std::thread::JoinHandle<String>>| h.and_then(|h| h.join().ok()).unwrap_or_default();
    let (stdout, stderr) = (join(out), join(err));
    parse(status.code().unwrap_or(-1), &stdout, &stderr)
}

fn read_all(r: &mut impl std::io::Read) -> String {
    let mut buf = Vec::new();
    let _ = r.read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

/// `offerUpdate`'s `shouldSkip`: a skipped version is offered again only
/// when the user asked.
pub fn should_offer(settings: &UpdateSettings, tag: &str, triggered_by_user: bool) -> bool {
    triggered_by_user || !settings.skipped(tag)
}

/// The update dialog's buttons (`UpdateAvailableDialog::ResultCode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// "Skip This Version"
    Skip,
    /// "Remind Me Later"
    Later,
    /// "Install Update"
    Install,
}

/// `offerUpdate` after the dialog: Skip remembers the tag, anything else forgets it.
pub fn apply_choice(settings: &mut UpdateSettings, tag: &str, choice: Choice) {
    settings.set_skipped(tag, choice == Choice::Skip);
}

/// `resetAutoCheckTimer`: how long until the next automatic check; `None`
/// when automatic checks are off or the interval is 0 ("On Launch").
pub fn next_check_in(settings: &UpdateSettings, now: jiff::civil::DateTime) -> Option<Duration> {
    let interval = settings.update_interval();
    if !settings.auto_check() || interval <= 0 {
        return None;
    }
    let Some(last) = settings.last_check() else { return Some(Duration::ZERO) };
    let since = last.duration_until(now).as_secs();
    let left = (interval - since).max(0);
    // QTimer takes an int of milliseconds
    Some(Duration::from_millis((left as u64).saturating_mul(1000).min(i32::MAX as u64)))
}

/// The constructor's `if (updateInterval == 0) checkForUpdates(false)`:
/// "On Launch" checks once at start (even with automatic checks off, as Prism).
pub fn check_on_launch(settings: &UpdateSettings) -> bool {
    settings.update_interval() == 0
}

/// "A new version of Bora is available!" and the version line of
/// `UpdateAvailableDialog`.
pub fn dialog_texts(current: &str, available: &str) -> (String, String) {
    (
        "A new version of Bora is available!".into(),
        format!("Version {available} is now available - you have {current} . Would you like to download it now?"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_updaters_answer() {
        assert_eq!(parse(0, "", ""), CheckResult::NoUpdate);
        assert_eq!(parse(1, "", "boom"), CheckResult::Error { details: "boom".into() });
        let got = parse(100, "Name: Bora 1.0.1\nVersion: v1.0.1\nTimeStamp: 2026-12-10T10:00:00Z\n* fixed\n* more\n\n", "");
        assert_eq!(
            got,
            CheckResult::Available { name: "Bora 1.0.1".into(), tag: "v1.0.1".into(), timestamp: "2026-12-10T10:00:00Z".into(), notes: "* fixed\n* more\n\n".into() }
        );
        assert!(matches!(parse(7, "o", "e"), CheckResult::Unknown { code: 7, .. }));
        let data = Path::new("/d");
        assert_eq!(check_args(data, true), ["--check-only", "--dir", "/d", "--debug", "--pre-release"]);
        assert_eq!(install_args(data, "v1", false), ["--dir", "/d", "--install-version", "v1"]);
        assert!(matches!(run(Path::new("/nonexistent/bora-updater"), data, false), CheckResult::Failed { .. }));
    }

    #[test]
    fn skip_and_timer() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = UpdateSettings::load(dir.path());
        assert!(should_offer(&s, "v1", false));
        apply_choice(&mut s, "v1", Choice::Skip);
        assert!(!should_offer(&s, "v1", false));
        assert!(should_offer(&s, "v1", true));
        apply_choice(&mut s, "v1", Choice::Later);
        assert!(should_offer(&s, "v1", false));

        let now: jiff::civil::DateTime = "2026-12-29T12:00:00".parse().unwrap();
        // never checked: now
        assert_eq!(next_check_in(&s, now), Some(Duration::ZERO));
        s.set_last_check("2026-12-29T11:00:00".parse().unwrap());
        assert_eq!(next_check_in(&s, now), Some(Duration::from_secs(23 * 3600)));
        s.set_last_check("2026-12-27T11:00:00".parse().unwrap());
        assert_eq!(next_check_in(&s, now), Some(Duration::ZERO));
        s.set_update_interval(0);
        assert_eq!(next_check_in(&s, now), None);
        assert!(check_on_launch(&s));
        s.set_update_interval(3600);
        s.set_auto_check(false);
        assert_eq!(next_check_in(&s, now), None);
        assert!(!check_on_launch(&s));
        assert_eq!(dialog_texts("1.0.0", "Bora 1.0.1").1, "Version Bora 1.0.1 is now available - you have 1.0.0 . Would you like to download it now?");
    }
}
