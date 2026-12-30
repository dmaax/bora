//! The launcher's external tools: port of `ui/pages/global/ExternalToolsPage.cpp`
//! (settings `JProfilerPath`, `JVisualVMPath`, `JsonEditor`, `WorldTools`),
//! the `check` functions of `tools/JProfiler.cpp` and `tools/JVisualVM.cpp`,
//! the commands their `beginProfilingImpl` run, and
//! `WorldListPage::launchWorldTool`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use anyhow::{Result, bail};
use serde_json::Value;

/// The page's values.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tools {
    pub jprofiler: String,
    pub jvisualvm: String,
    pub json_editor: String,
    /// `WorldTools`: name and command, by name (a `QVariantMap`).
    pub world_tools: Vec<(String, String)>,
}

/// `Json::toMap`: an object's values as strings; anything else is no tools.
fn world_tools(text: &str) -> Vec<(String, String)> {
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(text) else { return Vec::new() };
    let sorted: BTreeMap<String, String> = map
        .into_iter()
        .map(|(name, value)| {
            // QVariant::toString of a JSON value.
            let text = match value {
                Value::String(s) => s,
                Value::Number(n) => n.to_string(),
                Value::Bool(b) => b.to_string(),
                _ => String::new(),
            };
            (name, text)
        })
        .collect();
    sorted.into_iter().collect()
}

/// `ExternalToolsPage::loadSettings`.
pub fn load(dir: Option<&Path>) -> Result<Tools> {
    let data = crate::open_data(dir)?;
    let get = |id: &str| data.global.get(id).map(|v| v.to_qstring());
    Ok(Tools { jprofiler: get("JProfilerPath")?, jvisualvm: get("JVisualVMPath")?, json_editor: get("JsonEditor")?, world_tools: world_tools(&get("WorldTools")?) })
}

pub(crate) fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata().is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.exists()
    }
}

/// `QStandardPaths::findExecutable`: an absolute path that is executable, or
/// the first executable of that name in `PATH`.
pub fn find_executable(name: &str, path_var: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let candidate = Path::new(name);
    if candidate.is_absolute() {
        return (candidate.is_file() && is_executable(candidate)).then(|| candidate.to_owned());
    }
    if name.is_empty() || name.contains('/') {
        return None;
    }
    std::env::split_paths(path_var?).map(|d| d.join(name)).find(|c| c.is_file() && is_executable(c))
}

/// `ExternalToolsPage::applySettings`. A text editor that is not an
/// executable file is looked up in `PATH`, and kept as typed when not found.
pub fn save(dir: Option<&Path>, tools: &Tools) -> Result<()> {
    let mut data = crate::open_data(dir)?;
    data.global.set("JProfilerPath", tools.jprofiler.as_str())?;
    data.global.set("JVisualVMPath", tools.jvisualvm.as_str())?;
    let mut editor = tools.json_editor.clone();
    let path = data.path.join(&editor);
    if !editor.is_empty()
        && !(path.exists() && is_executable(&path))
        && let Some(found) = find_executable(&editor, std::env::var_os("PATH").as_deref())
    {
        editor = found.display().to_string();
    }
    data.global.set("JsonEditor", editor)?;
    let map: serde_json::Map<String, Value> = tools
        .world_tools
        .iter()
        .map(|(name, command)| (name.trim(), command.trim()))
        .filter(|(name, command)| !name.is_empty() && !command.is_empty())
        .map(|(name, command)| (name.to_owned(), Value::String(command.to_owned())))
        .collect();
    data.global.set("WorldTools", bora_qtjson::to_compact(&Value::Object(map)))?;
    Ok(())
}

/// `QDir::absolutePath` of `path` against `cwd`, cleaned (no `.`, `..`, double separators).
fn absolute(path: &Path, cwd: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in cwd.join(path).components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// `FS::NormalizePath`: relative to the data folder (Prism's working
/// directory) when it starts with it — as text, like Prism — else absolute.
pub fn normalize(path: &str, data: &Path) -> String {
    let current = absolute(Path::new(""), data);
    let new = absolute(Path::new(path), &current);
    // Qt's paths use `/` on Windows too
    let qt = |p: &Path| if cfg!(windows) { p.display().to_string().replace('\\', "/") } else { p.display().to_string() };
    let (current_text, new_text) = (qt(&current), qt(&new));
    if !new_text.starts_with(&current_text) {
        return new_text;
    }
    // QDir::relativeFilePath
    let (from, to): (Vec<_>, Vec<_>) = (current.components().collect(), new.components().collect());
    let common = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let mut rel = PathBuf::new();
    for _ in common..from.len() {
        rel.push("..");
    }
    for part in &to[common..] {
        rel.push(part);
    }
    qt(&rel)
}

/// `JProfilerFactory::check`: the folder of a JProfiler install.
pub fn check_jprofiler(path: &str, data: &Path) -> Result<(), &'static str> {
    if path.is_empty() {
        return Err("Empty path");
    }
    let dir = data.join(path);
    if !dir.is_dir() {
        return Err("Path does not exist");
    }
    let has = |rel: &str| dir.join(rel).exists();
    if !has("bin") || !(has("bin/jprofiler") || has("bin/jprofiler.exe")) || !has("bin/agent.jar") {
        return Err("Invalid JProfiler install");
    }
    Ok(())
}

/// `JVisualVMFactory::check`: an executable whose name contains "visualvm".
pub fn check_jvisualvm(path: &str, data: &Path) -> Result<(), &'static str> {
    if path.is_empty() {
        return Err("Empty path");
    }
    let file = data.join(path);
    let named = file.file_name().is_some_and(|n| n.to_string_lossy().contains("visualvm"));
    if !is_executable(&file) || !named {
        return Err("Invalid path to VisualVM");
    }
    Ok(())
}

/// `on_jsonEditorBrowseBtn_clicked`: the chosen file must exist and be executable.
pub fn check_json_editor(path: &str, data: &Path) -> Result<(), &'static str> {
    let file = data.join(path);
    if file.exists() && is_executable(&file) { Ok(()) } else { Err("The file chosen does not seem to be an executable") }
}

/// `JProfiler::beginProfilingImpl`: `bin/jpenable -d PID --gui -p PORT`.
pub fn jprofiler_command(install: &Path, pid: u32, port: i64) -> Vec<String> {
    let program = if cfg!(windows) { "bin/jpenable.exe" } else { "bin/jpenable" };
    vec![install.join(program).display().to_string(), "-d".into(), pid.to_string(), "--gui".into(), "-p".into(), port.to_string()]
}

/// `JVisualVM::beginProfilingImpl`: `JVisualVMPath --openpid PID`.
pub fn jvisualvm_command(program: &str, pid: u32) -> Vec<String> {
    vec![program.to_owned(), "--openpid".into(), pid.to_string()]
}

/// `Commandline::quoteForSplitCommand`: what the "..." button of a world tool puts in its command.
pub fn quote_for_split_command(input: &str) -> String {
    if !input.contains(' ') {
        return input.to_owned();
    }
    format!("\"{}\"", input.replace('\\', r"\\").replace('"', "\\\""))
}

/// The command a world tool gets from its "..." button: the program, then `${WORLD_PATH}`.
pub fn world_tool_for(program: &str) -> String {
    format!("{} ${{WORLD_PATH}}", quote_for_split_command(program))
}

/// `WorldListPage::launchWorldTool`'s arguments: the command split, with
/// `WORLD_PATH` set to the world's folder.
pub fn world_tool_args(command: &str, world: &Path) -> Result<Vec<String>> {
    let vars = BTreeMap::from([("WORLD_PATH".to_owned(), world.display().to_string())]);
    let args = bora_launch::cmdline::process(command, &vars);
    if args.is_empty() {
        bail!("The tool command is empty.");
    }
    Ok(args)
}

/// Starts a world tool in the world's folder (`QProcess::start`, not waited for).
pub fn launch_world_tool(dir: Option<&Path>, instance: &str, world_folder: &str, command: &str) -> Result<()> {
    let data = crate::open_data(dir)?;
    let root = crate::find_instance(&data.path, &data.global, instance)?;
    let folder = crate::game_root(&root).join("saves").join(world_folder);
    let args = world_tool_args(command, &folder)?;
    let mut child = std::process::Command::new(&args[0])
        .args(&args[1..])
        .current_dir(&folder)
        .spawn()
        .map_err(|e| anyhow::anyhow!("The tool could not be started.\nError: {e}"))?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// The names of the world tools, for the worlds page's menu.
pub fn world_tool_names(dir: Option<&Path>) -> Result<Vec<(String, String)>> {
    let tools = load(dir)?.world_tools;
    let mut seen = BTreeSet::new();
    Ok(tools.into_iter().filter(|(name, _)| !name.is_empty() && seen.insert(name.clone())).collect())
}

#[cfg(test)]
mod tests {
    // the tests that touch files need Unix permissions
    #[cfg(unix)]
    use std::fs;

    use super::*;

    #[cfg(unix)]
    fn executable(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        fs::write(path, "#!/bin/sh\n").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn jprofiler_check_follows_prism() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        assert_eq!(check_jprofiler("", data), Err("Empty path"));
        assert_eq!(check_jprofiler("missing", data), Err("Path does not exist"));
        fs::create_dir_all(data.join("jp/bin")).unwrap();
        assert_eq!(check_jprofiler("jp", data), Err("Invalid JProfiler install"));
        fs::write(data.join("jp/bin/jprofiler"), "").unwrap();
        assert_eq!(check_jprofiler("jp", data), Err("Invalid JProfiler install"));
        fs::write(data.join("jp/bin/agent.jar"), "").unwrap();
        assert_eq!(check_jprofiler("jp", data), Ok(()));
        // Absolute paths too, and the Windows launcher name.
        fs::remove_file(data.join("jp/bin/jprofiler")).unwrap();
        fs::write(data.join("jp/bin/jprofiler.exe"), "").unwrap();
        assert_eq!(check_jprofiler(&data.join("jp").display().to_string(), Path::new("/")), Ok(()));
    }

    #[cfg(unix)]
    #[test]
    fn visualvm_check_follows_prism() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        assert_eq!(check_jvisualvm("", data), Err("Empty path"));
        fs::write(data.join("visualvm"), "").unwrap();
        // Not executable.
        assert_eq!(check_jvisualvm("visualvm", data), Err("Invalid path to VisualVM"));
        executable(&data.join("visualvm"));
        assert_eq!(check_jvisualvm("visualvm", data), Ok(()));
        executable(&data.join("jvisualvm-2.1"));
        assert_eq!(check_jvisualvm("jvisualvm-2.1", data), Ok(()));
        executable(&data.join("profiler"));
        assert_eq!(check_jvisualvm("profiler", data), Err("Invalid path to VisualVM"));
        assert_eq!(check_json_editor("profiler", data), Ok(()));
        assert!(check_json_editor("visualvm-missing", data).is_err());
    }

    #[test]
    fn profiler_commands() {
        let jp = jprofiler_command(Path::new("/opt/jprofiler"), 1234, 42042);
        if cfg!(unix) {
            assert_eq!(jp, ["/opt/jprofiler/bin/jpenable", "-d", "1234", "--gui", "-p", "42042"]);
        }
        assert_eq!(jvisualvm_command("/usr/bin/visualvm", 99), ["/usr/bin/visualvm", "--openpid", "99"]);
    }

    #[test]
    fn world_tool_commands() {
        assert_eq!(world_tool_for("/usr/bin/amulet"), "/usr/bin/amulet ${WORLD_PATH}");
        assert_eq!(world_tool_for(r#"/opt/My Tools/a"b"#), r#""/opt/My Tools/a\"b" ${WORLD_PATH}"#);
        let args = world_tool_args(&world_tool_for("/opt/My Tools/edit"), Path::new("/i/saves/New World")).unwrap();
        assert_eq!(args, ["/opt/My Tools/edit", "/i/saves/New World"]);
        assert!(world_tool_args("  ", Path::new("/w")).is_err());
    }

    #[test]
    fn normalize_is_relative_inside_the_data_folder() {
        let data = Path::new("/home/u/data");
        assert_eq!(normalize("/home/u/data/tools/jp", data), "tools/jp");
        assert_eq!(normalize("/opt/jp/../jprofiler", data), "/opt/jprofiler");
        assert_eq!(normalize("tools/./jp", data), "tools/jp");
        // A textual prefix, as Prism compares.
        assert_eq!(normalize("/home/u/data2/x", data), "../data2/x");
    }

    #[cfg(unix)]
    #[test]
    fn settings_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let data = Some(dir.path());
        let loaded = load(data).unwrap();
        assert_eq!((loaded.jprofiler.as_str(), loaded.json_editor.as_str(), loaded.world_tools.len()), ("", "", 0));
        executable(&dir.path().join("edit"));
        let tools = Tools {
            jprofiler: "/opt/jp".into(),
            jvisualvm: "/usr/bin/visualvm".into(),
            json_editor: "edit".into(),
            world_tools: vec![("b".into(), " run ${WORLD_PATH} ".into()), (" ".into(), "x".into()), ("a".into(), "".into()), ("Amulet".into(), "amulet".into())],
        };
        save(data, &tools).unwrap();
        let cfg = fs::read_to_string(dir.path().join("prismlauncher.cfg")).unwrap();
        assert!(cfg.contains("JProfilerPath=/opt/jp"), "{cfg}");
        assert!(cfg.contains("JsonEditor=edit"), "{cfg}");
        let back = load(data).unwrap();
        assert_eq!(back.world_tools, [("Amulet".to_owned(), "amulet".to_owned()), ("b".to_owned(), "run ${WORLD_PATH}".to_owned())]);
        assert_eq!(world_tool_names(data).unwrap().len(), 2);
        // Not an executable file: looked up in PATH ("sh" is there on every Unix).
        save(data, &Tools { json_editor: "sh".into(), ..back.clone() }).unwrap();
        assert!(load(data).unwrap().json_editor.ends_with("/sh"));
        save(data, &Tools { json_editor: "no-such-editor-here".into(), ..back }).unwrap();
        assert_eq!(load(data).unwrap().json_editor, "no-such-editor-here");
        assert_eq!(world_tools("[1]"), []);
        assert_eq!(world_tools(r#"{"n":1,"o":{}}"#), [("n".to_owned(), "1".to_owned()), ("o".to_owned(), String::new())]);
    }
}
