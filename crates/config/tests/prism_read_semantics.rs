//! Oracle-backed: values that real Prism 12.0.0 *used* for a launch (captured in
//! `launch.json`) must equal what our settings layer reads from the same input
//! `instance.cfg` (scenario `tricky-settings`: quoting, escapes, unicode, JSON Env,
//! overrides with min > max memory, wrapper and pre/post commands).

use std::path::PathBuf;

use bora_config::{DynamicDefaults, Flavor, GlobalSettings, InstanceSettings, SettingsFile};

fn scenario() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/prism-12/tricky-settings")
}

#[test]
fn tricky_instance_cfg_reads_like_prism() {
    let dir = scenario();
    let launch: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("launch.json")).unwrap()).unwrap();
    let l = &launch["launches"][0];
    let env = &l["env"];
    let argv: Vec<String> = l["argv"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_owned()).collect();
    let stdin = l["stdin"].as_str().unwrap();

    // Work on copies: the settings layer saves on change.
    let tmp = tempfile::tempdir().unwrap();
    std::fs::copy(dir.join("before/instances/inst/instance.cfg"), tmp.path().join("instance.cfg")).unwrap();
    let global = GlobalSettings::new(
        SettingsFile::load(&tmp.path().join("prismlauncher.cfg"), Flavor::Unix).unwrap(),
        DynamicDefaults {
            console_font: "Monospace".into(),
            console_font_size: 11,
            max_mem_alloc: 4096,
            downloads_dir: String::new(),
            auto_java: false,
            jvisualvm_path: String::new(),
        },
    );
    let inst = InstanceSettings::new(SettingsFile::load(&tmp.path().join("instance.cfg"), Flavor::Unix).unwrap());
    let get = |id: &str| inst.get(id, &global).unwrap();

    // name -> INST_NAME and the launch script lines
    let name = get("name").to_qstring();
    assert_eq!(name, env["INST_NAME"].as_str().unwrap());
    assert!(stdin.contains(&format!("instanceName {name}\n")));

    // Env (override on): every key Prism exported must come from our parsed JSON
    let our_env: serde_json::Map<String, serde_json::Value> = serde_json::from_str(&get("Env").to_qstring()).unwrap();
    for (k, v) in &our_env {
        assert_eq!(env[k], *v, "Env key {k}");
    }

    // JvmArgs (override on): Prism split them into these argv entries
    assert_eq!(get("JvmArgs").to_qstring(), "-Dfoo=bar \"-Dquoted=a b\" -XX:+UseG1GC");
    for a in ["-Dfoo=bar", "-Dquoted=a b", "-XX:+UseG1GC"] {
        assert!(argv.iter().any(|x| x == a), "argv lacks {a}");
    }

    // Memory override, min > max: Prism swaps them
    let (min, max) = (get("MinMemAlloc").to_int(), get("MaxMemAlloc").to_int());
    assert_eq!((min, max), (3072, 1024));
    assert!(argv.contains(&format!("-Xms{max}m")) && argv.contains(&format!("-Xmx{min}m")));

    // Window override -> windowParams
    let (w, h) = (get("MinecraftWinWidth").to_int(), get("MinecraftWinHeight").to_int());
    assert!(stdin.contains(&format!("windowParams {w}x{h}\n")));

    // Commands override: wrapper ran (its env var reached the game)
    assert_eq!(get("WrapperCommand").to_qstring(), "env BORA_WRAPPED=1");
    assert_eq!(env["BORA_WRAPPED"], "1");
    assert_eq!(get("PreLaunchCommand").to_qstring(), "sh -c \"env > /work/prelaunch.env\"");

    // Join server
    assert!(get("JoinServerOnLaunch").to_bool());
    assert_eq!(get("JoinServerOnLaunchAddress").to_qstring(), "mc.example.invalid:25570");
    assert!(stdin.contains("serverAddress mc.example.invalid\nserverPort 25570\n"));

    // Multi-line notes survive
    assert_eq!(get("notes").to_qstring(), "line one\nline two\ttabbed\n\\backslash");
}
