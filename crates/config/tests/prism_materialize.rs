//! Oracle test for post-launch `instance.cfg` materialisation.
//!
//! `LaunchController::launchInstance` calls `BaseInstance::reloadSettings`
//! before creating the launch task; `SettingsObject::reload` re-sets every
//! registered setting to its resolved value, so the file Prism leaves behind
//! contains every instance setting, not just the four keys an instance starts
//! with. This test replays that write sequence on each captured `before`
//! instance and compares the bytes with the `after` file the real Prism
//! 12.0.0 wrote.
//!
//! The values Prism generates non-deterministically (uuid from
//! `QUuid::createUuid`, the three time keys from the wall clock) are taken
//! from the fixture — they are Prism's own outputs, not ours.
//!
//! The global input is the scenario's `after/prismlauncher.cfg`: it differs
//! from the state at reload time only by keys CheckJava writes during the
//! launch (Java*), and those never reach `instance.cfg` unless the
//! `OverrideJavaLocation` gate was already on — in which case the values are
//! identical to what CheckJava itself writes.

use std::path::{Path, PathBuf};

use bora_config::{create_instance_uuid, DynamicDefaults, Flavor, GlobalSettings, IniFile, InstanceSettings, SettingsFile};

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/prism-12")
}

fn scenarios() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(fixtures()).unwrap() {
        let p = e.unwrap().path();
        if p.join("before").is_dir() && p.join("after").is_dir() {
            out.push(p);
        }
    }
    out.sort();
    out
}

fn one_cfg(dir: &Path) -> PathBuf {
    let instances = dir.join("instances");
    let mut out = Vec::new();
    for e in std::fs::read_dir(&instances).unwrap() {
        let p = e.unwrap().path().join("instance.cfg");
        if p.is_file() {
            out.push(p);
        }
    }
    assert_eq!(out.len(), 1, "expected exactly one instance in {}", instances.display());
    out.pop().unwrap()
}

/// The dynamic defaults the oracle host had: enough RAM for a 4096 MiB
/// `MaxMemAlloc` default, everything else irrelevant to instance settings.
fn oracle_dynamic_defaults() -> DynamicDefaults {
    DynamicDefaults {
        console_font: "Monospace".into(),
        console_font_size: 11,
        max_mem_alloc: 4096,
        downloads_dir: String::new(),
        auto_java: false,
        jvisualvm_path: String::new(),
    }
}

#[test]
fn reload_reproduces_prisms_post_launch_instance_cfg() {
    let scenarios = scenarios();
    // 21 launch scenarios + M63's demo-mode (GUI-driven: the demo questions
    // answered) and instance-account (InstanceAccountId chooses the account).
    assert_eq!(scenarios.len(), 23, "oracle scenario fixtures changed");

    for scenario in scenarios {
        let name = scenario.file_name().unwrap().to_string_lossy().to_string();
        let before = one_cfg(&scenario.join("before"));
        let after = one_cfg(&scenario.join("after"));
        let after_bytes = std::fs::read(&after).unwrap();
        let after_ini = IniFile::load_bytes(&after_bytes, Flavor::Unix).unwrap();

        let dir = tempfile::tempdir().unwrap();
        let global_path = dir.path().join("prismlauncher.cfg");
        std::fs::copy(scenario.join("after").join("prismlauncher.cfg"), &global_path).unwrap();
        let instance_path = dir.path().join("instance.cfg");
        std::fs::copy(&before, &instance_path).unwrap();

        let global = GlobalSettings::new(SettingsFile::load(&global_path, Flavor::Unix).unwrap(), oracle_dynamic_defaults());
        let mut global = global;
        let mut inst = InstanceSettings::new(SettingsFile::load(&instance_path, Flavor::Unix).unwrap());

        // BaseInstance's constructor assigns the uuid on load; CheckJava and
        // the play-time tracking write the remaining volatile keys around the
        // launch itself.
        let fixture = |key: &str| after_ini.get(key).cloned().map(bora_config::Var::Ini);
        let uuid = fixture("uuid").expect("fixture uuid");
        let last_launch = fixture("lastLaunchTime").expect("fixture lastLaunchTime");
        let last_played = fixture("lastTimePlayed").expect("fixture lastTimePlayed");
        let total_played = fixture("totalTimePlayed").expect("fixture totalTimePlayed");

        inst.set("uuid", uuid, &mut global).unwrap();
        inst.reload(&mut global).unwrap();
        inst.set("lastLaunchTime", last_launch, &mut global).unwrap();
        inst.set("lastTimePlayed", last_played, &mut global).unwrap();
        inst.set("totalTimePlayed", total_played, &mut global).unwrap();

        let ours = std::fs::read(&instance_path).unwrap();
        assert_eq!(
            String::from_utf8_lossy(&ours),
            String::from_utf8_lossy(&after_bytes),
            "scenario {name}: materialised instance.cfg differs from Prism's"
        );
    }
}

/// `uuid` values Prism assigns are `QUuid::createUuid().toString(Id128)`. Ours
/// must be indistinguishable in shape so instances we touch stay compatible.
#[test]
fn our_uuid_shape_matches_prism_fixtures() {
    let scenarios = scenarios();
    for scenario in scenarios {
        let after = one_cfg(&scenario.join("after"));
        let ini = IniFile::load_bytes(&std::fs::read(&after).unwrap(), Flavor::Unix).unwrap();
        let prism_uuid = ini.get("uuid").unwrap().to_qstring();
        assert_eq!(prism_uuid.len(), 32, "{})", scenario.display());
        assert!(prism_uuid.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        assert_eq!(&prism_uuid[12..13], "4");
        let variant = prism_uuid.as_bytes()[16];
        assert!(matches!(variant, b'8' | b'9' | b'a' | b'b'));
        // And ours matches the same shape.
        let ours = create_instance_uuid().unwrap();
        assert_eq!(ours.len(), 32);
        assert_eq!(&ours[12..13], "4");
    }
}
