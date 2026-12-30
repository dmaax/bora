//! Launch-time side effects, ported from Prism 12.0.0 launch steps:
//! `CreateGameFolders`, `CheckJava` (+ `JavaChecker`), `ExtractNatives`,
//! `ReconstructAssets`, and `LauncherPartLaunch` (spawn, launch script on stdin,
//! output capture).

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use sha1::{Digest, Sha1};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

/// `CreateGameFolders`: the game root and `server-resource-packs` (MCL-3732).
pub fn create_game_folders(game_root: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(game_root)?;
    std::fs::create_dir_all(game_root.join("server-resource-packs"))
}

/// `CheckJava`: `sha1(<java mtime ms> + <java path>)`, hex.
pub fn java_signature(java_path: &str, mtime_ms: i64) -> String {
    let mut h = Sha1::new();
    h.update(mtime_ms.to_string().as_bytes());
    h.update(java_path.as_bytes());
    hex::encode(h.finalize())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JavaInfo {
    /// "64" or "32" (`JavaArchitecture`)
    pub architecture: String,
    /// `os.arch` (`JavaRealArchitecture`)
    pub real_architecture: String,
    pub version: String,
    pub vendor: String,
}

/// `JavaChecker::finished`: `key=value` lines; lines mentioning `/bedrock/strata`
/// skipped; lines that do not split into exactly two non-empty parts ignored.
pub fn parse_java_check(stdout: &str) -> Option<JavaInfo> {
    let mut m = BTreeMap::new();
    for line in stdout.split('\n') {
        let line = line.trim();
        if line.is_empty() || line.contains("/bedrock/strata") {
            continue;
        }
        let parts: Vec<&str> = line.split('=').filter(|p| !p.is_empty()).collect();
        if parts.len() != 2 {
            continue;
        }
        m.insert(parts[0].to_owned(), parts[1].to_owned());
    }
    let arch = m.get("os.arch")?.clone();
    let is64 = matches!(arch.as_str(), "x86_64" | "amd64" | "aarch64" | "arm64" | "riscv64" | "ppc64le" | "ppc64");
    Some(JavaInfo {
        architecture: if is64 { "64" } else { "32" }.into(),
        real_architecture: arch,
        version: m.get("java.version")?.clone(),
        vendor: m.get("java.vendor")?.clone(),
    })
}

/// `CREATE_NO_WINDOW`: QProcess gives console programs (java.exe, scripts) no
/// console window when the launcher has none, which on Windows `bora.exe`
/// never has (a GUI program).
#[cfg(windows)]
fn no_console(cmd: &mut tokio::process::Command) {
    cmd.creation_flags(0x0800_0000);
}
#[cfg(not(windows))]
fn no_console(_: &mut tokio::process::Command) {}

/// Run `java -jar JavaCheck.jar` with a clean environment (15 s kill timer).
pub async fn check_java(java: &Path, javacheck_jar: &Path, env: &BTreeMap<String, String>) -> Result<JavaInfo, String> {
    let mut cmd = tokio::process::Command::new(java);
    cmd.arg("-jar").arg(javacheck_jar).env_clear().envs(env).stdin(Stdio::null()).kill_on_drop(true);
    no_console(&mut cmd);
    let out = tokio::time::timeout(Duration::from_secs(15), cmd.output())
        .await
        .map_err(|_| "Java checker timed out".to_owned())?
        .map_err(|e| format!("Java checker failed to start: {e}"))?;
    if out.status.code() == Some(1) {
        return Err("Java checker reported an error".into());
    }
    parse_java_check(&String::from_utf8_lossy(&out.stdout)).ok_or_else(|| "Java checker returned invalid data".into())
}

/// Path inside `root` for an archive entry name, or `None` if it would escape
/// (absolute paths, `..`, drive prefixes).
pub fn safe_join(root: &Path, name: &str) -> Option<PathBuf> {
    let rel = Path::new(name);
    let mut out = root.to_path_buf();
    for c in rel.components() {
        match c {
            Component::Normal(p) => out.push(p),
            Component::CurDir => {}
            _ => return None,
        }
    }
    (out != root).then_some(out)
}

/// `ExtractNatives`: every entry of every native jar into `out_dir` (Prism 12.0.0
/// ignores `extract.exclude`), `.jnilib` → `.dylib` when `jnilib_hack`.
pub fn extract_natives(jars: &[PathBuf], out_dir: &Path, jnilib_hack: bool) -> Result<(), String> {
    if jars.is_empty() {
        return Ok(());
    }
    std::fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
    for jar in jars {
        let f = std::fs::File::open(jar).map_err(|e| format!("Couldn't extract native jar '{}': {e}", jar.display()))?;
        let mut z = zip::ZipArchive::new(f).map_err(|e| format!("Couldn't extract native jar '{}': {e}", jar.display()))?;
        for i in 0..z.len() {
            let mut entry = z.by_index(i).map_err(|e| e.to_string())?;
            let mut name = entry.name().to_owned();
            if jnilib_hack && let Some(stem) = name.strip_suffix(".jnilib") {
                name = format!("{stem}.dylib");
            }
            let Some(target) = safe_join(out_dir, &name) else {
                return Err(format!("Refusing to extract '{name}' from '{}': path escapes the natives folder", jar.display()));
            };
            if entry.is_dir() {
                std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
                continue;
            }
            if entry.is_symlink() {
                return Err(format!("Refusing to extract symlink '{name}' from '{}'", jar.display()));
            }
            if let Some(p) = target.parent() {
                std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
            }
            let mut buf = Vec::new();
            entry.read_to_end(&mut buf).map_err(|e| e.to_string())?;
            std::fs::write(&target, buf).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// `ExtractNatives::finalize`: remove the natives folder after the game exits.
pub fn remove_natives(out_dir: &Path) {
    let _ = std::fs::remove_dir_all(out_dir);
}

/// `AssetsUtils::reconstructAssets`: copy objects to `assets/virtual/<id>` (virtual
/// indexes) or the instance `resources/` folder (`map_to_resources`). Existing
/// files are kept. Returns false when the index is missing or invalid.
pub fn reconstruct_assets(data_root: &Path, asset_id: &str, resources_dir: &Path) -> bool {
    let index_path = data_root.join("assets/indexes").join(format!("{asset_id}.json"));
    let Ok(bytes) = std::fs::read(&index_path) else { return false };
    let Ok(serde_json::Value::Object(root)) = serde_json::from_slice::<serde_json::Value>(&bytes) else { return false };
    let flag = |k: &str| root.get(k).and_then(serde_json::Value::as_bool).unwrap_or(false);
    let target = if flag("virtual") {
        data_root.join("assets/virtual").join(asset_id)
    } else if flag("map_to_resources") {
        resources_dir.to_owned()
    } else {
        return true;
    };
    let Some(objects) = root.get("objects").and_then(serde_json::Value::as_object) else { return true };
    for (name, o) in objects {
        let hash = o.get("hash").and_then(serde_json::Value::as_str).unwrap_or("");
        let original = data_root.join("assets/objects").join(hash.get(..2).unwrap_or("")).join(hash);
        if !original.is_file() {
            continue;
        }
        let Some(dest) = safe_join(&target, name) else { continue };
        if dest.exists() {
            continue;
        }
        if let Some(p) = dest.parent() {
            let _ = std::fs::create_dir_all(p);
        }
        let _ = std::fs::copy(&original, &dest);
    }
    true
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GameOutput {
    Stdout(String),
    Stderr(String),
}

pub struct GameProcess {
    pub child: tokio::process::Child,
    pub pid: Option<u32>,
    /// Kept open for the game's lifetime, like QProcess does.
    pub stdin: Option<tokio::process::ChildStdin>,
}

impl GameProcess {
    /// `LauncherPartLaunch::proceed`: `launch`, the game starts.
    pub async fn proceed(&mut self) -> Result<(), String> {
        self.write(b"launch\n").await
    }

    /// `LauncherPartLaunch::abort` while it waits: `abort`, the launcher part exits.
    pub async fn abort(&mut self) {
        let _ = self.write(b"abort\n").await;
    }

    async fn write(&mut self, line: &[u8]) -> Result<(), String> {
        if let Some(s) = self.stdin.as_mut() {
            s.write_all(line).await.map_err(|e| e.to_string())?;
            s.flush().await.map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

/// `LauncherPartLaunch`: spawn `argv` with exactly `env`, write the launch script,
/// then `launch\n` (`proceed()`), and stream stdout/stderr lines.
pub async fn spawn_game(argv: &[String], env: &BTreeMap<String, String>, cwd: &Path, script: &str) -> Result<(GameProcess, mpsc::UnboundedReceiver<GameOutput>), String> {
    let (mut process, output) = spawn_game_held(argv, env, cwd, script).await?;
    process.proceed().await?;
    Ok((process, output))
}

/// `spawn_game` without `launch`: the launcher part waits (`readyForLaunch`)
/// until `GameProcess::proceed` or `abort`.
pub async fn spawn_game_held(argv: &[String], env: &BTreeMap<String, String>, cwd: &Path, script: &str) -> Result<(GameProcess, mpsc::UnboundedReceiver<GameOutput>), String> {
    let (program, args) = argv.split_first().ok_or("empty command")?;
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args).env_clear().envs(env).current_dir(cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    no_console(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| format!("Could not launch Minecraft: {e}"))?;
    let pid = child.id();
    let (tx, rx) = mpsc::unbounded_channel();
    if let Some(out) = child.stdout.take() {
        let tx = tx.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(out).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                let _ = tx.send(GameOutput::Stdout(l));
            }
        });
    }
    if let Some(err) = child.stderr.take() {
        tokio::spawn(async move {
            let mut lines = BufReader::new(err).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                let _ = tx.send(GameOutput::Stderr(l));
            }
        });
    }
    let mut stdin = child.stdin.take();
    if let Some(s) = stdin.as_mut() {
        s.write_all(script.as_bytes()).await.map_err(|e| e.to_string())?;
        s.flush().await.map_err(|e| e.to_string())?;
    }
    Ok((GameProcess { child, pid, stdin }, rx))
}

/// Port of `launch/steps/LaunchCommand.cpp` — the pre-load, pre-launch and
/// post-exit commands. `env` is `createEnvironment`'s map, captured when the
/// launch task was assembled (before components and Java are resolved);
/// `cwd` is the game root.
///
/// Returns the process's output lines (Prism logs them through
/// `LoggedProcess`); a non-zero exit (or a failure to start) aborts the launch
/// with Prism's message.
pub async fn run_launch_command(
    phase: &str,
    command: &str,
    env: &BTreeMap<String, String>,
    cwd: &Path,
) -> Result<Vec<String>, String> {
    // `LaunchCommand::executeTask`: substituteVariables, then program + args.
    let args = crate::cmdline::process(command, env);
    let (program, rest) = args.split_first().ok_or_else(|| format!("{phase} command is empty, skipping."))?;
    let mut lines = vec![format!("Running {phase} command: {}", args.join(" "))];
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(rest).env_clear().envs(env).current_dir(cwd);
    no_console(&mut cmd);
    let output = match cmd.output().await {
        Ok(o) => o,
        // LoggedProcess::on_error → LaunchCommand::onState(FailedToStart), where
        // QProcess::exitCode() is still 0.
        Err(e) => {
            lines.push(format!("The process failed to start: {e}"));
            return Err(format!("{phase} command failed with code 0.\n\n"));
        }
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    lines.extend(stdout.lines().map(str::to_owned));
    let stderr = String::from_utf8_lossy(&output.stderr);
    lines.extend(stderr.lines().map(str::to_owned));
    // a process killed by a signal has no exit code on Unix; Windows always has one
    #[cfg(unix)]
    let code = output
        .status
        .code()
        .or_else(|| {
            use std::os::unix::process::ExitStatusExt;
            output.status.signal()
        })
        .unwrap_or(0);
    #[cfg(not(unix))]
    let code = output.status.code().unwrap_or(0);
    if code == 0 {
        lines.push(format!("{phase} command ran successfully.\n"));
        Ok(lines)
    } else {
        Err(format!("{phase} command failed with code {code}.\n\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn signature_and_check_parsing() {
        // sha1("1700000000000/usr/bin/java")
        assert_eq!(java_signature("/usr/bin/java", 1_700_000_000_000), hex::encode(Sha1::digest(b"1700000000000/usr/bin/java")));
        let i = parse_java_check("os.arch=amd64\njava.version=21.0.5\njava.vendor=Eclipse Adoptium\n/bedrock/strata junk=x\nbad\n").unwrap();
        assert_eq!(i, JavaInfo { architecture: "64".into(), real_architecture: "amd64".into(), version: "21.0.5".into(), vendor: "Eclipse Adoptium".into() });
        assert_eq!(parse_java_check("os.arch=x86\njava.version=1.8.0_51\njava.vendor=Oracle\n").unwrap().architecture, "32");
        assert!(parse_java_check("os.arch=amd64\n").is_none());
    }

    #[test]
    fn safe_paths() {
        let r = Path::new("/n");
        assert_eq!(safe_join(r, "a/b.so"), Some(PathBuf::from("/n/a/b.so")));
        assert_eq!(safe_join(r, "../x"), None);
        assert_eq!(safe_join(r, "/etc/passwd"), None);
        assert_eq!(safe_join(r, "a/../../x"), None);
    }

    fn jar(dir: &Path, name: &str, entries: &[(&str, &[u8])]) -> PathBuf {
        let p = dir.join(name);
        let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
        for (n, b) in entries {
            z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(b).unwrap();
        }
        z.finish().unwrap();
        p
    }

    #[test]
    fn natives_extraction() {
        let d = tempfile::tempdir().unwrap();
        let a = jar(d.path(), "a.jar", &[("liblwjgl.so", b"so"), ("META-INF/MANIFEST.MF", b"m"), ("libx.jnilib", b"j")]);
        let out = d.path().join("natives");
        extract_natives(std::slice::from_ref(&a), &out, true).unwrap();
        assert!(out.join("liblwjgl.so").is_file() && out.join("META-INF/MANIFEST.MF").is_file() && out.join("libx.dylib").is_file());
        let evil = jar(d.path(), "evil.jar", &[("../../escape.so", b"x")]);
        assert!(extract_natives(&[evil], &out, false).is_err());
        assert!(!d.path().join("escape.so").exists());
        remove_natives(&out);
        assert!(!out.exists());
    }

    #[test]
    fn assets_reconstruction() {
        let d = tempfile::tempdir().unwrap();
        let data = d.path();
        std::fs::create_dir_all(data.join("assets/indexes")).unwrap();
        std::fs::create_dir_all(data.join("assets/objects/ab")).unwrap();
        std::fs::write(data.join("assets/objects/ab/abcd"), b"snd").unwrap();
        std::fs::write(data.join("assets/indexes/pre-1.6.json"), br#"{"map_to_resources":true,"objects":{"sound/a.ogg":{"hash":"abcd","size":3},"missing.ogg":{"hash":"ffff","size":1},"../evil":{"hash":"abcd","size":3}}}"#).unwrap();
        let res = data.join("inst/minecraft/resources");
        assert!(reconstruct_assets(data, "pre-1.6", &res));
        assert_eq!(std::fs::read(res.join("sound/a.ogg")).unwrap(), b"snd");
        assert!(!res.join("missing.ogg").exists() && !data.join("inst/minecraft/evil").exists());
        assert!(!reconstruct_assets(data, "nope", &res));
    }

    #[tokio::test]
    async fn spawn_writes_script_and_streams_output() {
        let env = BTreeMap::from([("PATH".to_string(), std::env::var("PATH").unwrap_or_default()), ("X".to_string(), "y".to_string())]);
        // `sh` reads the script until "launch" and echoes what it got.
        let argv = vec!["sh".to_string(), "-c".to_string(), "while read l; do echo \"got:$l\"; [ \"$l\" = launch ] && break; done; echo \"env:$X\" >&2".to_string()];
        let (mut p, mut rx) = spawn_game(&argv, &env, Path::new("/"), "mainClass A\nparam x\n").await.unwrap();
        let status = p.child.wait().await.unwrap();
        assert!(status.success());
        let mut lines = Vec::new();
        while let Ok(l) = rx.try_recv() {
            lines.push(l);
        }
        // wait a moment for the reader tasks to drain
        tokio::time::sleep(Duration::from_millis(50)).await;
        while let Ok(l) = rx.try_recv() {
            lines.push(l);
        }
        assert!(lines.contains(&GameOutput::Stdout("got:mainClass A".into())));
        assert!(lines.contains(&GameOutput::Stdout("got:launch".into())));
        assert!(lines.contains(&GameOutput::Stderr("env:y".into())));
    }

    // A held launch waits for `launch` or `abort` (LauncherPartLaunch::proceed/abort).
    #[tokio::test]
    async fn held_launch_waits_for_proceed_or_abort() {
        let env = BTreeMap::from([("PATH".to_string(), std::env::var("PATH").unwrap_or_default())]);
        let argv = vec!["sh".to_string(), "-c".to_string(), "while read l; do [ \"$l\" = launch ] && exit 0; [ \"$l\" = abort ] && exit 3; done; exit 9".to_string()];
        for (abort, code) in [(false, 0), (true, 3)] {
            let (mut p, _rx) = spawn_game_held(&argv, &env, Path::new("/"), "mainClass A\n").await.unwrap();
            // still waiting
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert!(p.child.try_wait().unwrap().is_none());
            if abort { p.abort().await } else { p.proceed().await.unwrap() }
            assert_eq!(p.child.wait().await.unwrap().code(), Some(code));
        }
    }

    #[tokio::test]
    async fn launch_command_captures_output_and_uses_env_and_cwd() {
        let dir = tempfile::tempdir().unwrap();
        let env = BTreeMap::from([
            ("INST_DIR".to_string(), dir.path().display().to_string()),
            ("PATH".to_string(), std::env::var("PATH").unwrap_or_default()),
        ]);
        // Variable substitution, environment passing and working directory.
        let lines = run_launch_command("Pre-Launch", "sh -c 'echo in:${INST_DIR}; pwd'", &env, dir.path()).await.unwrap();
        assert!(lines[0].starts_with("Running Pre-Launch command: sh -c "));
        assert!(lines.contains(&format!("in:{}", dir.path().display())));
        assert!(lines.contains(&dir.path().display().to_string()));
        assert!(lines.last().unwrap().starts_with("Pre-Launch command ran successfully."));

        // A failing command aborts the launch with Prism's message.
        let err = run_launch_command("Pre-Launch", "false", &env, dir.path()).await.unwrap_err();
        assert_eq!(err, "Pre-Launch command failed with code 1.\n\n");

        // So does one that cannot start (LoggedProcess::FailedToStart; exit
        // code is still the default 0).
        let err = run_launch_command("Post-Launch", "no-such-program-xyz", &env, dir.path()).await.unwrap_err();
        assert_eq!(err, "Post-Launch command failed with code 0.\n\n");
    }
}
