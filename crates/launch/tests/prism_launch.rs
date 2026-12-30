//! Oracle-backed: for every scenario captured from Prism 12.0.0, the full game
//! command line (argv), the launch script sent on stdin, the game environment and
//! the pre-launch/post-exit command environments we build must equal Prism's.
//! Traits lines are compared as a set (Prism iterates a QSet).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use bora_config::{DynamicDefaults, Flavor, GlobalSettings, InstanceSettings, SettingsFile};
use bora_launch::env::{create_environment, create_launch_environment, PerformanceHost};
use bora_launch::{AuthSession, Branding, HelperJars, HostFacts, HostFs, InstanceInfo, LaunchContext, LaunchMode, LaunchSettings, MinecraftTarget, Platform};
use bora_meta::{instance_profile, LaunchProfile, RuntimeContext};

const DATA: &str = "/work/data";

/// Maps the container's /work/data onto a fixture directory; directory existence
/// inside the instance comes from the captured instance tree, host files outside
/// the data dir from `scenario.json`.
struct ScenarioFs {
    scenario: PathBuf,
    tree: BTreeSet<String>,
    host_files: BTreeSet<String>,
}

impl ScenarioFs {
    fn map(&self, p: &Path) -> Option<PathBuf> {
        p.strip_prefix(DATA).ok().map(|rel| self.scenario.join(rel))
    }
}

impl HostFs for ScenarioFs {
    fn exists(&self, p: &Path) -> bool {
        if let Ok(rel) = p.strip_prefix(DATA) {
            let rel = rel.display().to_string();
            return self.tree.contains(&format!("{rel}/")) || self.tree.iter().any(|l| l.starts_with(&format!("{rel} "))) || self.map(p).is_some_and(|m| m.exists());
        }
        self.host_files.contains(&p.display().to_string())
    }
    fn read(&self, p: &Path) -> Option<Vec<u8>> {
        std::fs::read(self.map(p)?).ok()
    }
}

fn norm(s: &str) -> String {
    s.replace("/opt/bora/fakejava", "<JAVA>")
}

fn split_traits(script: &str) -> (Vec<&str>, BTreeSet<&str>) {
    let mut rest = Vec::new();
    let mut traits = BTreeSet::new();
    for l in script.lines() {
        match l.strip_prefix("traits ") {
            Some(t) => {
                traits.insert(t);
            }
            None => rest.push(l),
        }
    }
    (rest, traits)
}

fn env_json(v: &serde_json::Value) -> BTreeMap<String, String> {
    v.as_object().unwrap().iter().map(|(k, v)| (k.clone(), v.as_str().unwrap().to_owned())).collect()
}

#[test]
fn launches_match_prism() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/prism-12");
    let mut failures: Vec<String> = Vec::new();
    let mut checked = 0;
    for entry in std::fs::read_dir(&root).unwrap() {
        let scenario = entry.unwrap().path();
        let name = scenario.file_name().unwrap().to_string_lossy().into_owned();
        let after = scenario.join("after");
        let global = GlobalSettings::new(
            SettingsFile::load(&after.join("prismlauncher.cfg"), Flavor::Unix).unwrap(),
            DynamicDefaults { console_font: String::new(), console_font_size: 11, max_mem_alloc: 4096, downloads_dir: String::new(), auto_java: false, jvisualvm_path: String::new() },
        );
        let inst_settings = InstanceSettings::new(SettingsFile::load(&after.join("instances/inst/instance.cfg"), Flavor::Unix).unwrap());
        let settings = LaunchSettings::from_settings(&inst_settings, &global).unwrap();
        let instance_name = inst_settings.get("name", &global).unwrap().to_qstring();

        let ctx = RuntimeContext { java_architecture: "64".into(), java_real_architecture: "amd64".into(), system: "linux".into() };
        let built = instance_profile::build(&after.join("instances/inst"), &scenario.join("meta"), &ctx).unwrap();
        let has_lwjgl2 = built.components.iter().any(|c| c.uid == "org.lwjgl");
        let instance = InstanceInfo {
            id: "inst".into(),
            name: instance_name,
            root: PathBuf::from(DATA).join("instances/inst"),
            data_root: PathBuf::from(DATA),
            has_lwjgl2,
        };
        let meta: serde_json::Value = serde_json::from_slice(&std::fs::read(scenario.join("scenario.json")).unwrap()).unwrap();
        let strs = |v: &serde_json::Value| -> Vec<String> { v.as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_owned()).collect() };
        let tree: BTreeSet<String> = std::fs::read_to_string(scenario.join("instance-tree.txt")).unwrap().lines().map(str::to_owned).collect();
        let fs = ScenarioFs { scenario: scenario.clone(), tree, host_files: strs(&meta["host_files"]).into_iter().collect() };
        let screen = meta["screen_available_size"].as_array().unwrap();
        let host = HostFacts {
            platform: Platform::Linux,
            xrandr_available: false,
            // No native GLFW/OpenAL/SDL were detected in the container (dlopen failed).
            detected_openal: String::new(),
            detected_glfw: String::new(),
            detected_sdl: String::new(),
            screen_available_size: Some((screen[0].as_i64().unwrap(), screen[1].as_i64().unwrap())),
            fs: &fs,
        };
        let branding = Branding { name: "PrismLauncher".into(), display_name: "Prism Launcher".into(), version: "12.0.0".into() };
        let c = LaunchContext { instance: &instance, settings: &settings, profile: &built.profile, runtime: &ctx, host: &host, branding: &branding };

        // Session as LaunchController builds it for this scenario's CLI arguments.
        let args = strs(&meta["prism_args"]);
        let arg = |flag: &str| args.windows(2).find(|w| w[0] == flag).map(|w| w[1].clone());
        let session = match (arg("--profile").as_deref(), arg("--offline")) {
            // instance-account: no --profile, the instance's InstanceAccountId is Steve's.
            (None, None) if name == "instance-account" => AuthSession::for_account("offline", "0", "5627dd98e6be3c21b8a8e92344183641", "Steve", LaunchMode::Normal),
            (Some("Steve"), _) => AuthSession::for_account("offline", "0", "5627dd98e6be3c21b8a8e92344183641", "Steve", LaunchMode::Normal),
            // demo-mode: the account does not own the game; "Play Demo", name "Player"
            // (LaunchController::login: a new AuthSession + MakeDemo, user type empty).
            (Some("NoGame"), _) => {
                let mut s = AuthSession::default();
                s.make_demo("Player", &bora_launch::session::offline_uuid("Player"));
                s
            }
            (_, Some(offline_name)) => {
                let mut s = AuthSession::for_account("msa", "mock-minecraft-access-token", "c0ffee00c0ffee00c0ffee00c0ffee00", "MockPlayer", LaunchMode::Offline);
                s.make_offline(&offline_name);
                s
            }
            _ => AuthSession::for_account("msa", "mock-minecraft-access-token", "c0ffee00c0ffee00c0ffee00c0ffee00", "MockPlayer", LaunchMode::Normal),
        };
        // createLaunchTask: JoinServerOnLaunch -> address, else world.
        let target = settings.join_server_on_launch.then(|| {
            if !settings.join_server_on_launch_address.is_empty() {
                MinecraftTarget::parse(&settings.join_server_on_launch_address, false)
            } else {
                MinecraftTarget::parse(&settings.join_world_on_launch, true)
            }
        }).filter(|t| !t.address.is_empty() || !t.world.is_empty());

        let captured: serde_json::Value = serde_json::from_slice(&std::fs::read(scenario.join("launch.json")).unwrap()).unwrap();
        let cap = &captured["launches"][0];
        let cap_argv: Vec<String> = cap["argv"].as_array().unwrap().iter().map(|a| a.as_str().unwrap().to_owned()).collect();

        // argv (the wrapper has already exec'd java when fakejava records it)
        let jars = HelperJars { new_launch: "<PRISM_SHARE>/NewLaunch.jar".into(), new_launch_legacy: "<PRISM_SHARE>/NewLaunchLegacy.jar".into() };
        let (java, args) = bora_launch::game_command(&c, &jars);
        let ours: Vec<String> = std::iter::once(java).chain(args).map(|a| norm(&a)).collect();
        if ours != cap_argv {
            let first = ours.iter().zip(&cap_argv).position(|(a, b)| a != b).unwrap_or(ours.len().min(cap_argv.len()));
            failures.push(format!("{name}: argv differs at {first}: ours {:?} / prism {:?}", ours.get(first), cap_argv.get(first)));
        }

        // launch script (+ the `launch` line LauncherPartLaunch::proceed writes)
        let ours_script = bora_launch::launch_script(&c, Some(&session), target.as_ref()) + "launch\n";
        let cap_script = cap["stdin"].as_str().unwrap();
        let (a_rest, a_traits) = split_traits(&ours_script);
        let (b_rest, b_traits) = split_traits(cap_script);
        if a_rest != b_rest {
            let first = a_rest.iter().zip(&b_rest).position(|(a, b)| a != b).unwrap_or(a_rest.len().min(b_rest.len()));
            failures.push(format!("{name}: script line {first}: ours {:?} / prism {:?}", a_rest.get(first), b_rest.get(first)));
        }
        if a_traits != b_traits {
            failures.push(format!("{name}: traits {a_traits:?} / {b_traits:?}"));
        }

        // game environment: what we add on top of an empty process environment
        let raw = BTreeMap::new();
        let mut ours_env: BTreeMap<String, String> = create_launch_environment(&c, &raw, &PerformanceHost::default()).into_iter().map(|(k, v)| (k, norm(&v))).collect();
        ours_env.remove("LD_LIBRARY_PATH");
        let mut cap_env = env_json(&cap["env"]);
        cap_env.remove("BORA_WRAPPED"); // set by the scenario's wrapper command, not by Prism
        if ours_env != cap_env {
            failures.push(format!("{name}: game env\n  ours : {ours_env:?}\n  prism: {cap_env:?}"));
        }

        // pre-launch / post-exit: LaunchCommand builds its environment when the
        // launch task is created — before components and Java are resolved.
        for file in ["prelaunch.env.json", "postexit.env.json"] {
            let Ok(bytes) = std::fs::read(scenario.join(file)) else { continue };
            let early_settings = LaunchSettings { java_version: String::new(), ..settings.clone() };
            let empty = LaunchProfile::default();
            let early = LaunchContext { settings: &early_settings, profile: &empty, ..LaunchContext { ..c } };
            let mut ours_cmd_env: BTreeMap<String, String> = create_environment(&early, &raw).into_iter().map(|(k, v)| (k, norm(&v))).collect();
            ours_cmd_env.remove("LD_LIBRARY_PATH");
            let cap_cmd_env = env_json(&serde_json::from_slice(&bytes).unwrap());
            if ours_cmd_env != cap_cmd_env {
                failures.push(format!("{name}: {file}\n  ours : {ours_cmd_env:?}\n  prism: {cap_cmd_env:?}"));
            }
        }
        checked += 1;
    }
    assert!(checked >= 12, "only {checked} scenarios");
    assert!(failures.is_empty(), "{} mismatches:\n{}", failures.len(), failures.join("\n"));
}
