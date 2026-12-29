//! The launcher's own log: port of the logger set up in `Application.cpp`
//! (`logs/<name>-0.log` … `-4.log`, rotated at each start, old files in the
//! data folder moved into `logs/`) and of `appDebugOutput` with
//! `g_defaultLogFormat`. Prism names the files after `LAUNCHER_NAME`
//! (`PrismLauncher-0.log`); ours are named after the product (`Bora-0.log`, D-046).

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use anyhow::{Context, Result};

/// The file name prefix: the product name (D-012, D-046).
pub const LOG_NAME: &str = "Bora";

/// `QtMsgType`, as the log writes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Debug,
    Info,
    Warning,
    Critical,
    Fatal,
}

impl Level {
    /// `%{if-debug}Debug:%{endif}` …
    fn label(self) -> &'static str {
        match self {
            Level::Debug => "Debug:",
            Level::Info => "Info:",
            Level::Warning => "Warning:",
            Level::Critical => "Critical:",
            Level::Fatal => "Fatal:",
        }
    }
}

/// `logs/<name>-<i>.log`
pub fn log_path(data: &Path, i: u32) -> PathBuf {
    data.join("logs").join(format!("{LOG_NAME}-{i}.log"))
}

/// The rotation of `Application`'s constructor: `<name>-<i>.log` left in the
/// data folder by old versions move into `logs/`, then `-3` → `-4` … `-0` →
/// `-1` (the oldest is overwritten). `FS::move` failures are ignored, as in Prism.
pub fn rotate(data: &Path) {
    let logs = data.join("logs");
    if std::fs::create_dir_all(&logs).is_ok() {
        for i in 0..=4 {
            let old = data.join(format!("{LOG_NAME}-{i}.log"));
            if old.exists() {
                let _ = std::fs::rename(&old, log_path(data, i));
            }
        }
    }
    for i in (1..=4).rev() {
        let from = log_path(data, i - 1);
        if from.exists() {
            let _ = std::fs::rename(&from, log_path(data, i));
        }
    }
}

struct Log {
    file: File,
    started: Instant,
}

static LOG: Mutex<Option<Log>> = Mutex::new(None);

/// Rotates the logs and opens `logs/<name>-0.log` (truncated). An error is
/// Prism's fatal "The launcher data folder is not writable!".
pub fn init(data: &Path) -> Result<PathBuf> {
    rotate(data);
    let path = log_path(data, 0);
    let file = File::create(&path).with_context(|| {
        format!(
            "The launcher couldn't create a log file - {}.\n\nMake sure you have write permissions to the data folder.\n({})\n\nThe launcher cannot continue until you fix this problem.",
            path.display(),
            data.display()
        )
    })?;
    *LOG.lock().unwrap_or_else(|e| e.into_inner()) = Some(Log { file, started: Instant::now() });
    write(Level::Info, "<> Log initialized.");
    Ok(path)
}

/// One line as `g_defaultLogFormat` writes it, without the function and line
/// Qt adds in debug builds: `%{time process} <Level>: <message>`.
pub fn format_line(seconds: f64, level: Level, message: &str) -> String {
    format!("{seconds:.3} {} {message}", level.label())
}

/// `appDebugOutput`: a line in the log file (flushed), and on stderr. Does
/// nothing before `init`.
pub fn write(level: Level, message: &str) {
    let mut log = LOG.lock().unwrap_or_else(|e| e.into_inner());
    let Some(log) = log.as_mut() else { return };
    let line = format_line(log.started.elapsed().as_secs_f64(), level, message);
    let _ = writeln!(log.file, "{line}");
    let _ = log.file.flush();
    eprintln!("{line}");
}

pub fn info(message: &str) {
    write(Level::Info, message);
}

pub fn warning(message: &str) {
    write(Level::Warning, message);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_keeps_five_logs() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        // A log an old version left in the data folder.
        std::fs::write(data.join("Bora-2.log"), "old 2").unwrap();
        rotate(data);
        assert_eq!(std::fs::read_to_string(log_path(data, 3)).unwrap(), "old 2");
        for start in 0..7 {
            rotate(data);
            std::fs::write(log_path(data, 0), format!("run {start}")).unwrap();
        }
        let kept: Vec<String> = (0..=4).map(|i| std::fs::read_to_string(log_path(data, i)).unwrap()).collect();
        assert_eq!(kept, ["run 6", "run 5", "run 4", "run 3", "run 2"]);
        assert!(!log_path(data, 5).exists());
        assert!(!data.join("Bora-2.log").exists());
    }

    #[test]
    fn line_format() {
        assert_eq!(format_line(0.0123, Level::Info, "<> Log initialized."), "0.012 Info: <> Log initialized.");
        assert_eq!(format_line(12.5, Level::Warning, "x"), "12.500 Warning: x");
        assert_eq!(format_line(1.0, Level::Critical, "y"), "1.000 Critical: y");
    }

    #[test]
    fn init_writes_the_first_line() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("logs")).unwrap();
        std::fs::write(log_path(dir.path(), 0), "previous").unwrap();
        let path = init(dir.path()).unwrap();
        info("hello");
        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].ends_with(" Info: <> Log initialized.") && lines[1].ends_with(" Info: hello"), "{text}");
        assert_eq!(std::fs::read_to_string(log_path(dir.path(), 1)).unwrap(), "previous");
    }
}
