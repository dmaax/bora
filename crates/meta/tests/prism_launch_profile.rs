//! Oracle-backed: the LaunchProfile we assemble from the very meta files and
//! `mmc-pack.json` Prism 12.0.0 used must yield the classpath, main class,
//! tweakers, traits and extra JVM args Prism actually launched with
//! (tests/fixtures/prism-12/*/launch.json).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use bora_meta::instance_profile;
use bora_meta::RuntimeContext;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/prism-12")
}

struct Captured {
    argv: Vec<String>,
    stdin: String,
}

fn captured(scenario: &Path) -> Captured {
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(scenario.join("launch.json")).unwrap()).unwrap();
    let l = &v["launches"][0];
    Captured {
        argv: l["argv"].as_array().unwrap().iter().map(|a| a.as_str().unwrap().to_owned()).collect(),
        stdin: l["stdin"].as_str().unwrap().to_owned(),
    }
}

fn script_values<'a>(stdin: &'a str, key: &str) -> Vec<&'a str> {
    let prefix = format!("{key} ");
    stdin.lines().filter_map(|l| l.strip_prefix(prefix.as_str())).collect()
}

#[test]
fn launch_profiles_match_prism() {
    // The oracle ran inside a container: data root /work/data, Java reported amd64.
    let data_root = Path::new("/work/data");
    let ctx = RuntimeContext { java_architecture: "64".into(), java_real_architecture: "amd64".into(), system: "linux".into() };
    let mut failures = Vec::new();
    let mut checked = 0;
    for entry in std::fs::read_dir(fixtures()).unwrap() {
        let scenario = entry.unwrap().path();
        let name = scenario.file_name().unwrap().to_string_lossy().into_owned();
        let inst = scenario.join("after/instances/inst");
        let built = instance_profile::build(&inst, &scenario.join("meta"), &ctx).unwrap();
        let p = &built.profile;
        let cap = captured(&scenario);

        // Classpath: Prism prepends its launcher jars (<PRISM_SHARE>/NewLaunch*.jar).
        let cp_idx = cap.argv.iter().position(|a| a == "-cp").unwrap();
        let prism_cp: Vec<String> = cap.argv[cp_idx + 1].split(':').filter(|e| !e.starts_with("<PRISM_SHARE>")).map(str::to_owned).collect();
        let game_root = data_root.join("instances/inst/minecraft");
        let (jars, _natives) = p.library_files(&ctx, data_root, &data_root.join("instances/inst/libraries"), &game_root.join("bin"), true);
        let ours: Vec<String> = jars.iter().map(|j| j.display().to_string()).collect();
        if ours != prism_cp {
            failures.push(format!("{name}: classpath differs\n  ours : {ours:?}\n  prism: {prism_cp:?}"));
        }

        // createLaunchScript writes `mainClass` only when the profile has one.
        let main = script_values(&cap.stdin, "mainClass");
        if main != (if p.main_class.is_empty() { vec![] } else { vec![p.main_class.as_str()] }) {
            failures.push(format!("{name}: mainClass {:?} vs {:?}", p.main_class, main));
        }
        let applet = script_values(&cap.stdin, "appletClass");
        if applet != (if p.applet_class.is_empty() { vec![] } else { vec![p.applet_class.as_str()] }) {
            failures.push(format!("{name}: appletClass {:?} vs {applet:?}", p.applet_class));
        }

        // Traits as a set (QSet order is random in Prism).
        let prism_traits: BTreeSet<&str> = script_values(&cap.stdin, "traits").into_iter().collect();
        let our_traits: BTreeSet<&str> = p.traits.iter().map(String::as_str).collect();
        if prism_traits != our_traits {
            failures.push(format!("{name}: traits {our_traits:?} vs {prism_traits:?}"));
        }

        // Tweakers appear as `param --tweakClass <x>` in order.
        let params = script_values(&cap.stdin, "param");
        let prism_tweakers: Vec<&str> = params.windows(2).filter(|w| w[0] == "--tweakClass").map(|w| w[1]).collect();
        if prism_tweakers != p.tweakers.iter().map(String::as_str).collect::<Vec<_>>() {
            failures.push(format!("{name}: tweakers {:?} vs {prism_tweakers:?}", p.tweakers));
        }

        // Component JVM args (+jvmArgs) must appear, in order, in Prism's argv.
        let mut pos = 0;
        // Arguments with ${tokens} are substituted by bora-launch (checked exactly in
        // crates/launch/tests/prism_launch.rs); here only literal ones are located.
        for a in p.addn_jvm_arguments.iter().filter(|a| !a.contains("${")) {
            match cap.argv[pos..cp_idx].iter().position(|x| x == a) {
                Some(i) => pos += i + 1,
                None => failures.push(format!("{name}: +jvmArg {a} missing or out of order")),
            }
        }

        // Asset index id: modern params carry --assetIndex.
        if let Some(i) = params.iter().position(|x| *x == "--assetIndex")
            && params[i + 1] != p.minecraft_assets().id
        {
            failures.push(format!("{name}: assetIndex {} vs {}", p.minecraft_assets().id, params[i + 1]));
        }
        assert!(!prism_cp.is_empty(), "{name}: empty captured classpath");
        checked += 1;
    }
    assert!(checked >= 12, "only {checked} scenarios");
    assert!(failures.is_empty(), "{} mismatches:\n{}", failures.len(), failures.join("\n"));
}
