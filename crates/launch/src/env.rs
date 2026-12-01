//! Process environments: `CleanEnviroment`, `MinecraftInstance::getVariables`,
//! `createEnvironment`, `createLaunchEnvironment`.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use crate::{java_arguments, LaunchContext, Platform};

pub type Env = BTreeMap<String, String>;

const IGNORED: &[&str] = &["JAVA_ARGS", "CLASSPATH", "CONFIGPATH", "JAVA_HOME", "JRE_HOME", "_JAVA_OPTIONS", "JAVA_OPTIONS", "JAVA_TOOL_OPTIONS"];
const IBUS: &str = "@im=ibus";

fn strip_entries(target: &str, remove: &str, delim: char) -> String {
    let mut items: Vec<&str> = target.split(delim).collect();
    for r in remove.split(delim) {
        if let Some(i) = items.iter().position(|x| *x == r) {
            items.remove(i);
        }
    }
    items.join(&delim.to_string())
}

/// `CleanEnviroment()` applied to `raw` (normally the launcher's own environment).
pub fn clean_environment(raw: &Env, platform: Platform) -> Env {
    let linuxish = matches!(platform, Platform::Linux | Platform::FreeBsd | Platform::OpenBsd);
    let mut stripped: Vec<&str> = vec!["QT_PLUGIN_PATH", "QT_FONTPATH"];
    if linuxish {
        stripped.splice(0..0, ["LD_LIBRARY_PATH", "LD_PRELOAD"]);
    }
    let delim = if platform == Platform::Windows { ';' } else { ':' };
    let mut env = Env::new();
    for (k, v) in raw {
        if IGNORED.contains(&k.as_str()) || k.starts_with("LAUNCHER_") {
            continue;
        }
        let mut value = v.clone();
        if stripped.contains(&k.as_str()) {
            let remove = raw.get(&format!("LAUNCHER_{k}")).map(String::as_str).unwrap_or("");
            value = strip_entries(&value, remove, delim);
        }
        if linuxish && k == "XMODIFIERS" && value.contains(IBUS) {
            value = value.replace(IBUS, "");
        }
        env.insert(k.clone(), value);
    }
    if platform == Platform::Linux && !env.contains_key("LD_LIBRARY_PATH") {
        env.insert("LD_LIBRARY_PATH".into(), String::new());
    }
    env
}

/// `QDir(p).absolutePath()`: absolute against `cwd`, `.`/`..` removed (no symlink resolution).
pub fn qdir_absolute(cwd: &Path, p: &str) -> PathBuf {
    let joined = if Path::new(p).is_absolute() { PathBuf::from(p) } else { cwd.join(p) };
    let mut out = PathBuf::new();
    for c in joined.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn native(p: &Path, platform: Platform) -> String {
    let s = p.display().to_string();
    if platform == Platform::Windows { s.replace('/', "\\") } else { s }
}

/// `getVariables()`
pub fn variables(c: &LaunchContext<'_>, raw: &Env) -> Env {
    let platform = c.host.platform;
    let mut out = Env::new();
    out.insert("INST_NAME".into(), c.instance.name.clone());
    out.insert("INST_ID".into(), c.instance.id.clone());
    out.insert("INST_DIR".into(), native(&qdir_absolute(&c.instance.data_root, &c.instance.root.display().to_string()), platform));
    out.insert("INST_MC_DIR".into(), native(&c.instance.game_root(c.host.fs), platform));
    out.insert("INST_JAVA".into(), native(&qdir_absolute(&c.instance.data_root, &c.settings.java_path), platform));
    out.insert("INST_JAVA_ARGS".into(), java_arguments(c).join(" "));
    out.insert("NO_COLOR".into(), "1".into());
    if platform == Platform::MacOs
        && let Some(v) = raw.get("STEAM_DYLD_INSERT_LIBRARIES").filter(|v| !v.is_empty())
    {
        out.insert("DYLD_INSERT_LIBRARIES".into(), v.clone());
    }
    out
}

/// `Json::toMap(Env)` then `QVariant::toString()` of each value.
fn env_setting(json: &str) -> Vec<(String, String)> {
    let Ok(serde_json::Value::Object(o)) = serde_json::from_str::<serde_json::Value>(json) else { return Vec::new() };
    o.into_iter()
        .map(|(k, v)| {
            let s = match v {
                serde_json::Value::String(s) => s,
                serde_json::Value::Bool(b) => b.to_string(),
                serde_json::Value::Number(n) => n.to_string(),
                _ => String::new(),
            };
            (k, s)
        })
        .collect()
}

/// `createEnvironment()` — used for pre-launch/post-exit commands and as the base
/// of the game environment. `raw` is the launcher process environment.
pub fn create_environment(c: &LaunchContext<'_>, raw: &Env) -> Env {
    let mut env = clean_environment(raw, c.host.platform);
    env.extend(variables(c, raw));
    env.extend(env_setting(&c.settings.env));
    env
}

/// Host facts only `createLaunchEnvironment` needs (Linux performance options).
#[derive(Debug, Clone, Default)]
pub struct PerformanceHost {
    /// `Application::SupportsMangoHud` and `LibraryUtils::findMangoHud()` result.
    pub mangohud_lib: Option<PathBuf>,
    /// Extra MangoHud libs present next to it (dlsym, opengl, shim), in Prism's order.
    pub mangohud_extra_libs: Vec<PathBuf>,
    /// Environment from switcheroo-control for the discrete GPU, if available.
    pub switcheroo_env: Option<Vec<(String, String)>>,
}

/// `createLaunchEnvironment()`
pub fn create_launch_environment(c: &LaunchContext<'_>, raw: &Env, perf: &PerformanceHost) -> Env {
    let mut env = create_environment(c, raw);
    if c.host.platform != Platform::Linux {
        return env;
    }
    if c.settings.enable_mangohud
        && let Some(lib) = &perf.mangohud_lib
    {
        let mut preload: Vec<String> = match env.get("LD_PRELOAD") {
            Some(v) if !v.is_empty() => v.split(':').map(str::to_owned).collect(),
            _ => Vec::new(),
        };
        preload.extend(perf.mangohud_extra_libs.iter().map(|p| p.display().to_string()));
        preload.push(lib.display().to_string());
        env.insert("LD_PRELOAD".into(), preload.join(":"));
        env.insert("MANGOHUD".into(), "1".into());
    }
    if c.settings.use_discrete_gpu {
        match &perf.switcheroo_env {
            Some(vars) => env.extend(vars.iter().cloned()),
            None => {
                env.insert("DRI_PRIME".into(), "1".into());
                env.insert("__NV_PRIME_RENDER_OFFLOAD".into(), "1".into());
                env.insert("__VK_LAYER_NV_optimus".into(), "NVIDIA_only".into());
                env.insert("__GLX_VENDOR_LIBRARY_NAME".into(), "nvidia".into());
            }
        }
    }
    if c.settings.use_zink {
        env.insert("__GLX_VENDOR_LIBRARY_NAME".into(), "mesa".into());
        env.insert("MESA_LOADER_DRIVER_OVERRIDE".into(), "zink".into());
        env.insert("GALLIUM_DRIVER".into(), "zink".into());
        env.insert("LIBGL_KOPPER_DRI2".into(), "1".into());
    }
    env
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean() {
        let raw = Env::from([
            ("JAVA_HOME".into(), "/j".into()),
            ("LAUNCHER_LD_LIBRARY_PATH".into(), "/app/lib".into()),
            ("LD_LIBRARY_PATH".into(), "/app/lib:/usr/lib".into()),
            ("XMODIFIERS".into(), "@im=ibus".into()),
            ("PATH".into(), "/bin".into()),
        ]);
        let e = clean_environment(&raw, Platform::Linux);
        assert_eq!(e.get("JAVA_HOME"), None);
        assert_eq!(e.get("LAUNCHER_LD_LIBRARY_PATH"), None);
        assert_eq!(e["LD_LIBRARY_PATH"], "/usr/lib");
        assert_eq!(e["XMODIFIERS"], "");
        assert_eq!(e["PATH"], "/bin");
        assert_eq!(clean_environment(&Env::new(), Platform::Linux)["LD_LIBRARY_PATH"], "");
        assert!(!clean_environment(&Env::new(), Platform::MacOs).contains_key("LD_LIBRARY_PATH"));
    }

    #[test]
    fn qdir_paths() {
        assert_eq!(qdir_absolute(Path::new("/data"), "java/bin/../bin/java"), PathBuf::from("/data/java/bin/java"));
        assert_eq!(qdir_absolute(Path::new("/data"), "/opt/j"), PathBuf::from("/opt/j"));
    }
}
