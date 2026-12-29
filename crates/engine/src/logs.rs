//! The log files of an instance: port of `ui/pages/instance/OtherLogsPage.cpp`
//! (`getPaths`, `reload`, `on_btnDelete_clicked`, `on_btnClean_clicked`) over
//! `MinecraftInstance::getLogFileSearchPaths` and `GZip::readGzFileByBlocks`.

use std::cmp::Reverse;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context, Result, ensure};
use bora_launch::logparse::{MessageLevel, guess_level};

/// `OtherLogsPage::reload`: bigger files are not shown.
pub const MAX_SIZE: u64 = 1024 * 1024 * 12;

/// What reading a log gave, besides its lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Every line was given (or the handler stopped it).
    Done,
    /// A text to show instead of the log (too big, or a broken gzip file).
    Message(String),
}

fn game_root(dir: Option<&Path>, instance: &str) -> Result<PathBuf> {
    let data = crate::open_data(dir)?;
    Ok(crate::game_root(&crate::find_instance(&data.path, &data.global, instance)?))
}

/// `QDir::entryList({"*.log", "*.log.gz"[, "*.txt"]}, Files | Readable, Time)`:
/// name filters are case-insensitive; the newest first, then by name.
fn entries(dir: &Path, txt: bool) -> Vec<String> {
    let Ok(read) = fs::read_dir(dir) else { return Vec::new() };
    let mut found: Vec<(SystemTime, String)> = read
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let lower = name.to_lowercase();
            let wanted = lower.ends_with(".log") || lower.ends_with(".log.gz") || (txt && lower.ends_with(".txt"));
            // metadata follows links, like QDir::Files; opening is the Readable check
            let info = fs::metadata(e.path()).ok().filter(|m| m.is_file())?;
            (wanted && fs::File::open(e.path()).is_ok()).then(|| (info.modified().unwrap_or(SystemTime::UNIX_EPOCH), name))
        })
        .collect();
    found.sort_by(|a, b| Reverse(a.0).cmp(&Reverse(b.0)).then_with(|| a.1.cmp(&b.1)));
    found.into_iter().map(|(_, n)| n).collect()
}

/// `OtherLogsPage::getPaths`: the logs under `crash-reports/`, `logs/` and the
/// game folder itself (no `.txt` there), relative to the game folder.
pub fn paths(dir: Option<&Path>, instance: &str) -> Result<Vec<String>> {
    let root = game_root(dir, instance)?;
    let mut out = Vec::new();
    for (sub, txt) in [("crash-reports", true), ("logs", true), ("", false)] {
        let prefix = if sub.is_empty() { String::new() } else { format!("{sub}/") };
        out.extend(entries(&root.join(sub), txt).into_iter().map(|n| format!("{prefix}{n}")));
    }
    Ok(out)
}

/// One of the listed files: nothing else can be read or deleted.
fn file(dir: Option<&Path>, instance: &str, name: &str) -> Result<PathBuf> {
    ensure!(paths(dir, instance)?.iter().any(|p| p == name), "{name} is not a log of this instance");
    Ok(game_root(dir, instance)?.join(name))
}

/// `OtherLogsPage::reload`: each non-empty line with the level
/// `LogParser::guessLevel` gives it; `line` returns true to stop (the log
/// model overflowed).
pub fn read(dir: Option<&Path>, instance: &str, name: &str, mut line: impl FnMut(bora_api::MessageLevel, String) -> bool) -> Result<Outcome> {
    let path = file(dir, instance, name)?;
    let shown = path.display();
    let f = fs::File::open(&path).with_context(|| format!("Unable to open {name} for reading"))?;
    if f.metadata()?.len() > MAX_SIZE {
        return Ok(Outcome::Message(format!("The file ({shown}) is too big. You may want to open it in a viewer optimized for large files.")));
    }
    let gz = path.to_string_lossy().ends_with(".gz");
    let mut reader: Box<dyn BufRead> = if gz { Box::new(BufReader::new(flate2::read::MultiGzDecoder::new(f))) } else { Box::new(BufReader::new(f)) };
    let mut last = MessageLevel::Unknown;
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        match reader.read_until(b'\n', &mut buffer) {
            Ok(0) => return Ok(Outcome::Done),
            Ok(_) => {}
            Err(e) if gz => return Ok(Outcome::Message(format!("The file ({shown}) encountered an error when reading: {e}."))),
            Err(e) => return Err(e.into()),
        }
        let mut text = String::from_utf8_lossy(&buffer).into_owned();
        for end in ['\n', '\r'] {
            if text.ends_with(end) {
                text.pop();
            }
        }
        if text.is_empty() {
            continue;
        }
        let level = guess_level(&text, last);
        last = level;
        if line(crate::api_level(level), text) {
            return Ok(Outcome::Done);
        }
    }
}

/// `on_btnDelete_clicked`: to the trash, or deleted when there is none.
pub fn delete(dir: Option<&Path>, instance: &str, name: &str) -> Result<()> {
    remove(&file(dir, instance, name)?).with_context(|| format!("Unable to delete {name}"))
}

fn remove(path: &Path) -> Result<()> {
    // Tests must not fill the user's trash.
    if !cfg!(test) && trash::delete(path).is_ok() {
        return Ok(());
    }
    Ok(fs::remove_file(path)?)
}

/// `on_btnClean_clicked`: every log; returns those that could not be deleted.
pub fn delete_all(dir: Option<&Path>, instance: &str) -> Result<Vec<String>> {
    let root = game_root(dir, instance)?;
    Ok(paths(dir, instance)?.into_iter().filter(|p| remove(&root.join(p)).is_err()).collect())
}

/// Reads all of `bytes` as a gzip stream: `GZip::unzip`.
pub fn gunzip(bytes: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    flate2::read::MultiGzDecoder::new(bytes).read_to_end(&mut out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn gzip(data: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(data).unwrap();
        e.finish().unwrap()
    }

    #[test]
    fn gzip_round_trip() {
        // Port of GZipTest::test_Through: buffers of Fibonacci lengths (up to
        // 10 MiB) of random bytes come back unchanged.
        let size = 10 * 1024 * 1024;
        // xorshift: any bytes that do not compress well will do
        let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
        let random: Vec<u8> = (0..size)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect();
        let (mut prev, mut cur) = (1, 1);
        while cur < size {
            let copy = &random[..cur];
            assert_eq!(gunzip(&gzip(copy)).unwrap(), copy);
            (prev, cur) = (cur, prev + cur);
        }
    }

    fn instance() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("instances/a");
        fs::create_dir_all(root.join("minecraft/logs")).unwrap();
        fs::create_dir_all(root.join("minecraft/crash-reports")).unwrap();
        fs::write(root.join("instance.cfg"), "[General]\nConfigVersion=1.3\nInstanceType=OneSix\nname=A\n").unwrap();
        fs::write(root.join("mmc-pack.json"), r#"{"formatVersion":1,"components":[]}"#).unwrap();
        (dir, root.join("minecraft"))
    }

    fn touch(path: &Path, data: &[u8], age: u64) {
        fs::write(path, data).unwrap();
        let time = SystemTime::now() - std::time::Duration::from_secs(age);
        fs::File::options().write(true).open(path).unwrap().set_modified(time).unwrap();
    }

    #[test]
    fn paths_like_prism_lists_them() {
        let (dir, game) = instance();
        touch(&game.join("logs/latest.log"), b"", 0);
        touch(&game.join("logs/2024-01-01-1.log.gz"), b"", 100);
        touch(&game.join("logs/notes.TXT"), b"", 50);
        touch(&game.join("logs/debug.xml"), b"", 0);
        touch(&game.join("crash-reports/crash-2024.txt"), b"", 10);
        touch(&game.join("options.txt"), b"", 0);
        touch(&game.join("hs_err_pid1.log"), b"", 0);
        fs::create_dir(game.join("logs/folder.log")).unwrap();
        let found = paths(Some(dir.path()), "a").unwrap();
        assert_eq!(found, ["crash-reports/crash-2024.txt", "logs/latest.log", "logs/notes.TXT", "logs/2024-01-01-1.log.gz", "hs_err_pid1.log"]);
    }

    #[test]
    fn reads_plain_and_gzipped_logs() {
        let (dir, game) = instance();
        // Prism's own test log: the levels come from LogParser::guessLevel.
        let log = fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/prism-src/TestLogs/vanilla-1.21.5.text.log")).unwrap();
        touch(&game.join("logs/latest.log"), &log, 0);
        touch(&game.join("logs/old.log.gz"), &gzip(&log), 0);
        let lines = |name: &str| {
            let mut out = Vec::new();
            assert_eq!(read(Some(dir.path()), "a", name, |l, t| { out.push((l, t)); false }).unwrap(), Outcome::Done);
            out
        };
        let plain = lines("logs/latest.log");
        let expected: Vec<_> = String::from_utf8_lossy(&log).lines().map(|l| l.trim_end_matches('\r').to_owned()).filter(|l| !l.is_empty()).collect();
        assert_eq!(plain.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>(), expected);
        assert!(plain.iter().any(|(l, _)| *l == bora_api::MessageLevel::Warning));
        assert_eq!(lines("logs/old.log.gz"), plain);

        // The handler stops the reading (LogModel::isOverFlow).
        let mut count = 0;
        read(Some(dir.path()), "a", "logs/latest.log", |_, _| { count += 1; count == 3 }).unwrap();
        assert_eq!(count, 3);

        touch(&game.join("logs/broken.log.gz"), b"\x1f\x8bnot gzip", 0);
        assert!(matches!(read(Some(dir.path()), "a", "logs/broken.log.gz", |_, _| false).unwrap(), Outcome::Message(m) if m.contains("encountered an error when reading")));
        assert!(read(Some(dir.path()), "a", "../instance.cfg", |_, _| false).is_err());
    }

    #[test]
    fn delete_one_and_all() {
        let (dir, game) = instance();
        touch(&game.join("logs/a.log"), b"a", 0);
        touch(&game.join("logs/b.log"), b"b", 0);
        touch(&game.join("crash-reports/c.txt"), b"c", 0);
        let d = Some(dir.path());
        assert!(delete(d, "a", "options.txt").is_err());
        delete(d, "a", "logs/a.log").unwrap();
        assert!(!game.join("logs/a.log").exists());
        assert_eq!(delete_all(d, "a").unwrap(), Vec::<String>::new());
        assert!(paths(d, "a").unwrap().is_empty());
    }
}
