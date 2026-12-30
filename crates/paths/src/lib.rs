//! Data directory resolution, ported from Prism 12.0.0 `Application.cpp` (≈ 395–430).
//!
//! Order (first match wins):
//! 1. `--dir <path>` (made absolute against the current directory);
//! 2. `<APPNAME>_DATA_DIR` environment variable (Prism: `PRISMLAUNCHER_DATA_DIR`);
//! 3. otherwise the persistent location — Snap: `$SNAP_USER_COMMON`; else
//!    `AppDataLocation/..` — **unless** (not on macOS) the binary's directory holds
//!    `UserData/` (portable user data) or `portable.txt` (portable root).
//!
//! The function is pure: platform, environment and filesystem probes are injected so
//! every branch is testable on every OS.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Linux,
    Windows,
    MacOs,
}

impl Os {
    pub const fn current() -> Self {
        if cfg!(windows) {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::MacOs
        } else {
            Os::Linux
        }
    }
}

/// Why a data directory was chosen (Prism logs the same reasons).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdjustedBy {
    CommandLine,
    SystemEnvironment,
    PersistentDataPath,
    PortableUserDataPath,
    PortableDataPath,
    /// The persistent location names another data dir ([`follow_location`], D-034).
    OpenedInPlace,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataDir {
    pub path: PathBuf,
    pub adjusted_by: AdjustedBy,
    pub portable: bool,
}

/// Inputs to [`resolve`].
pub struct Inputs<'a> {
    pub os: Os,
    /// Application name as used by Qt (`QCoreApplication::applicationName`), e.g. "PrismLauncher".
    pub app_name: &'a str,
    /// Value of `--dir`, if given.
    pub dir_arg: Option<&'a Path>,
    /// Directory containing the launcher binary (`m_rootPath`).
    pub root_path: &'a Path,
    pub cwd: &'a Path,
    pub env: &'a dyn Fn(&str) -> Option<String>,
    pub exists: &'a dyn Fn(&Path) -> bool,
    pub home: &'a Path,
}

fn absolute(cwd: &Path, p: &Path) -> PathBuf {
    if p.is_absolute() { p.to_owned() } else { cwd.join(p) }
}

fn non_empty(v: Option<String>) -> Option<String> {
    v.filter(|s| !s.is_empty())
}

/// `QStandardPaths::writableLocation(AppDataLocation)` + `/..` for an app whose
/// organization and application names are both `app_name` (Prism's setup).
pub fn persistent_data_path(os: Os, app_name: &str, env: &dyn Fn(&str) -> Option<String>, home: &Path) -> PathBuf {
    match os {
        Os::Linux => {
            let base = non_empty(env("XDG_DATA_HOME")).map(PathBuf::from).unwrap_or_else(|| home.join(".local/share"));
            base.join(app_name)
        }
        Os::Windows => {
            let base = non_empty(env("APPDATA")).map(PathBuf::from).unwrap_or_else(|| home.join("AppData/Roaming"));
            base.join(app_name)
        }
        Os::MacOs => home.join("Library/Application Support").join(app_name),
    }
}

pub fn resolve(i: &Inputs<'_>) -> DataDir {
    if let Some(dir) = i.dir_arg.filter(|d| !d.as_os_str().is_empty()) {
        return DataDir { path: absolute(i.cwd, dir), adjusted_by: AdjustedBy::CommandLine, portable: false };
    }
    let env_name = format!("{}_DATA_DIR", i.app_name.to_uppercase());
    if let Some(v) = non_empty((i.env)(&env_name)) {
        return DataDir { path: absolute(i.cwd, Path::new(&v)), adjusted_by: AdjustedBy::SystemEnvironment, portable: false };
    }
    let snap = i.os == Os::Linux && non_empty((i.env)("SNAP")).is_some();
    let persistent = if snap {
        PathBuf::from(non_empty((i.env)("SNAP_USER_COMMON")).unwrap_or_default())
    } else {
        persistent_data_path(i.os, i.app_name, i.env, i.home)
    };
    if i.os != Os::MacOs {
        let user_data = i.root_path.join("UserData");
        if (i.exists)(&user_data) {
            return DataDir { path: user_data, adjusted_by: AdjustedBy::PortableUserDataPath, portable: true };
        }
        if (i.exists)(&i.root_path.join("portable.txt")) {
            return DataDir { path: i.root_path.to_owned(), adjusted_by: AdjustedBy::PortableDataPath, portable: true };
        }
    }
    DataDir { path: persistent, adjusted_by: AdjustedBy::PersistentDataPath, portable: false }
}

/// D-034: the file in our persistent data dir that names a data dir of
/// another launcher, opened in place (migration, MIG-02). Prism has no such
/// file.
pub const LOCATION_FILE: &str = "data-location.txt";

/// Applies [`LOCATION_FILE`] to the result of [`resolve`]: only the
/// persistent location is redirected (never `--dir`, the environment or a
/// portable install), and only to an absolute path. `read` returns a file's
/// text.
pub fn follow_location(dir: DataDir, read: &dyn Fn(&Path) -> Option<String>) -> DataDir {
    if dir.adjusted_by != AdjustedBy::PersistentDataPath {
        return dir;
    }
    match read(&dir.path.join(LOCATION_FILE)).map(|t| PathBuf::from(t.trim())) {
        Some(path) if path.is_absolute() => DataDir { path, adjusted_by: AdjustedBy::OpenedInPlace, portable: false },
        _ => dir,
    }
}

/// Where existing Prism Launcher data may live on this machine (for migration
/// detection, MIG-01). Includes the Flatpak location on Linux. Order is
/// most-likely-first; callers must check existence.
pub fn prism_install_candidates(os: Os, env: &dyn Fn(&str) -> Option<String>, home: &Path) -> Vec<PathBuf> {
    let mut v = vec![persistent_data_path(os, "PrismLauncher", env, home)];
    if os == Os::Linux {
        v.push(home.join(".var/app/org.prismlauncher.PrismLauncher/data/PrismLauncher"));
    }
    if let Some(d) = non_empty(env("PRISMLAUNCHER_DATA_DIR")) {
        v.insert(0, PathBuf::from(d));
    }
    v
}

/// `canonicalize`, without the `\\?\` prefix Windows gives it for a plain
/// drive path (Qt's `canonicalFilePath` has none): such paths are stored in
/// settings and shortcuts, shown, and handed to Java, and `/` is not a
/// separator in them. Other verbatim paths (UNC, too long) stay as they are.
pub fn canonical(path: &Path) -> std::io::Result<PathBuf> {
    let real = path.canonicalize()?;
    Ok(strip_verbatim(real))
}

fn strip_verbatim(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        let b = rest.as_bytes();
        if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\' && rest.len() < 260 {
            return PathBuf::from(rest);
        }
    }
    path
}

/// Legacy launchers Prism migrates from (`handleDataMigration`): PolyMC and MultiMC,
/// with the config file name that identifies each.
pub fn legacy_install_candidates(os: Os, env: &dyn Fn(&str) -> Option<String>, home: &Path) -> Vec<(PathBuf, &'static str)> {
    vec![
        (persistent_data_path(os, "PolyMC", env, home), "polymc.cfg"),
        (persistent_data_path(os, "multimc", env, home), "multimc.cfg"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    fn run(os: Os, dir: Option<&str>, env: &[(&str, &str)], existing: &[&str]) -> DataDir {
        let env: HashMap<String, String> = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let existing: HashSet<PathBuf> = existing.iter().map(PathBuf::from).collect();
        let envf = move |k: &str| env.get(k).cloned();
        let ex = move |p: &Path| existing.contains(p);
        let dir = dir.map(PathBuf::from);
        resolve(&Inputs {
            os,
            app_name: "PrismLauncher",
            dir_arg: dir.as_deref(),
            root_path: Path::new("/opt/prism"),
            cwd: Path::new("/home/u/work"),
            env: &envf,
            exists: &ex,
            home: Path::new("/home/u"),
        })
    }

    #[test]
    fn command_line_wins_and_is_absolute() {
        let d = run(Os::Linux, Some("data"), &[("PRISMLAUNCHER_DATA_DIR", "/env")], &["/opt/prism/portable.txt"]);
        assert_eq!(d.path, PathBuf::from("/home/u/work/data"));
        assert_eq!(d.adjusted_by, AdjustedBy::CommandLine);
        assert!(!d.portable);
    }

    #[test]
    fn env_beats_portable() {
        let d = run(Os::Linux, None, &[("PRISMLAUNCHER_DATA_DIR", "/env")], &["/opt/prism/portable.txt"]);
        assert_eq!(d.path, PathBuf::from("/env"));
        assert_eq!(d.adjusted_by, AdjustedBy::SystemEnvironment);
    }

    #[test]
    fn portable_user_data_then_portable_txt() {
        let d = run(Os::Windows, None, &[], &["/opt/prism/UserData", "/opt/prism/portable.txt"]);
        assert_eq!(d.path, PathBuf::from("/opt/prism/UserData"));
        let d = run(Os::Linux, None, &[], &["/opt/prism/portable.txt"]);
        assert_eq!((d.path, d.portable), (PathBuf::from("/opt/prism"), true));
    }

    #[test]
    fn macos_ignores_portable() {
        let d = run(Os::MacOs, None, &[], &["/opt/prism/portable.txt"]);
        assert_eq!(d.path, PathBuf::from("/home/u/Library/Application Support/PrismLauncher"));
    }

    // Linux paths: "/srv/prism" is not absolute on a Windows host
    #[cfg(unix)]
    #[test]
    fn location_file_only_redirects_the_persistent_dir() {
        let read = |p: &Path| (p == Path::new("/home/u/.local/share/PrismLauncher/data-location.txt")).then(|| "/srv/prism\n".to_owned());
        let d = follow_location(run(Os::Linux, None, &[], &[]), &read);
        assert_eq!((d.path, d.adjusted_by), (PathBuf::from("/srv/prism"), AdjustedBy::OpenedInPlace));
        let d = follow_location(run(Os::Linux, Some("/x"), &[], &[]), &read);
        assert_eq!(d.path, PathBuf::from("/x"));
        let d = follow_location(run(Os::Linux, None, &[], &["/opt/prism/portable.txt"]), &read);
        assert_eq!(d.path, PathBuf::from("/opt/prism"));
        let relative = |_: &Path| Some("relative/dir".to_owned());
        assert_eq!(follow_location(run(Os::Linux, None, &[], &[]), &relative).adjusted_by, AdjustedBy::PersistentDataPath);
    }

    #[test]
    fn verbatim_drive_paths_lose_their_prefix() {
        assert_eq!(strip_verbatim(PathBuf::from(r"\\?\C:\Users\u\AppData")), PathBuf::from(r"C:\Users\u\AppData"));
        assert_eq!(strip_verbatim(PathBuf::from(r"\\?\UNC\server\share")), PathBuf::from(r"\\?\UNC\server\share"));
        assert_eq!(strip_verbatim(PathBuf::from("/home/u")), PathBuf::from("/home/u"));
        let dir = std::env::temp_dir();
        assert!(!canonical(&dir).unwrap().to_string_lossy().starts_with(r"\\?\"));
    }

    #[test]
    fn platform_defaults() {
        assert_eq!(run(Os::Linux, None, &[], &[]).path, PathBuf::from("/home/u/.local/share/PrismLauncher"));
        assert_eq!(run(Os::Linux, None, &[("XDG_DATA_HOME", "/x")], &[]).path, PathBuf::from("/x/PrismLauncher"));
        assert_eq!(run(Os::Windows, None, &[("APPDATA", "C:/Users/u/AppData/Roaming")], &[]).path, PathBuf::from("C:/Users/u/AppData/Roaming/PrismLauncher"));
        assert_eq!(run(Os::Linux, None, &[("SNAP", "/snap/x"), ("SNAP_USER_COMMON", "/home/u/snap/c")], &[]).path, PathBuf::from("/home/u/snap/c"));
    }
}
