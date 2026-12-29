//! Oracle-backed: every oracle run started with an empty metacache, so the
//! `libraries`, `fmllibs` and `asset_indexes` entries Prism 12.0.0 recorded are
//! exactly the files it decided to fetch. Our plan must name the same files.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use bora_gamefiles::plan::{plan_asset_index, plan_fml_libs, plan_libraries};
use bora_meta::{instance_profile, RuntimeContext};

fn entries(metacache: &[u8], base: &str) -> BTreeSet<String> {
    let v: serde_json::Value = serde_json::from_slice(metacache).unwrap();
    v["entries"].as_array().unwrap().iter().filter(|e| e["base"] == base).map(|e| e["path"].as_str().unwrap().to_owned()).collect()
}

#[test]
fn download_plans_match_prism() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/prism-12");
    let ctx = RuntimeContext { java_architecture: "64".into(), java_real_architecture: "amd64".into(), system: "linux".into() };
    let mut failures = Vec::new();
    let mut checked = 0;
    for entry in std::fs::read_dir(&root).unwrap() {
        let scenario = entry.unwrap().path();
        let name = scenario.file_name().unwrap().to_string_lossy().into_owned();
        if name == "offline-mode" {
            continue; // offline launches download nothing
        }
        let inst = scenario.join("after/instances/inst");
        let built = instance_profile::build(&inst, &scenario.join("meta"), &ctx).unwrap();
        let metacache = std::fs::read(scenario.join("after/metacache")).unwrap();

        let plan = plan_libraries(&built.profile, &ctx, &inst);
        if !plan.missing_local.is_empty() {
            failures.push(format!("{name}: missing local {:?}", plan.missing_local));
        }
        let ours: BTreeSet<String> = plan.downloads.iter().map(|d| d.storage.clone()).collect();
        let prism = entries(&metacache, "libraries");
        assert!(!prism.is_empty(), "{name}: oracle recorded no libraries");
        if ours != prism {
            failures.push(format!("{name}: libraries\n  only ours : {:?}\n  only prism: {:?}", ours.difference(&prism).collect::<Vec<_>>(), prism.difference(&ours).collect::<Vec<_>>()));
        }

        let mc = built.components.iter().find(|c| c.uid == "net.minecraft").map(|c| c.version.clone()).unwrap_or_default();
        let has_forge = built.components.iter().any(|c| c.uid == "net.minecraftforge");
        let fml: BTreeSet<String> = plan_fml_libs(&built.profile, &mc, has_forge, Path::new("/work/data/instances/inst/minecraft"), |_| false).iter().map(|l| l.filename.to_owned()).collect();
        let prism_fml = entries(&metacache, "fmllibs");
        if fml != prism_fml {
            failures.push(format!("{name}: fmllibs {fml:?} vs {prism_fml:?}"));
        }

        let idx: BTreeSet<String> = plan_asset_index(&built.profile, Path::new("/work/data")).into_iter().map(|a| format!("{}.json", a.id)).collect();
        let prism_idx = entries(&metacache, "asset_indexes");
        if idx != prism_idx {
            failures.push(format!("{name}: asset index {idx:?} vs {prism_idx:?}"));
        }
        checked += 1;
    }
    assert!(checked >= 20, "only {checked}");
    assert!(failures.is_empty(), "{} mismatches:\n{}", failures.len(), failures.join("\n"));
}
