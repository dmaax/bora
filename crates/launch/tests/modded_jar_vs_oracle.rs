//! Oracle comparison for the jar-modded `minecraft.jar` (ModMinecraftJar):
//! build it from the same inputs Prism 12.0.0 used in the `forge-1.5.2`
//! scenario (meta files from the fixture, the Forge universal zip and the
//! 1.5.2 client jar from the oracle cache) and compare the entry list with
//! the one the real Prism handed to the "game" (`launch.json`'s `main_jar`,
//! recorded by fakejava before Prism deletes the jar again).
//! `BORA_ORACLE_CACHE=<repo>/oracle/cache cargo test -p bora-launch --test modded_jar_vs_oracle -- --ignored`

use std::path::PathBuf;

use bora_launch::jarmods::mod_minecraft_jar;
use bora_meta::{instance_profile, RuntimeContext};

#[test]
#[ignore = "needs the oracle cache"]
fn forge_1_5_2_modded_jar_matches_prism() {
    let oracle = PathBuf::from(std::env::var("BORA_ORACLE_CACHE").expect("BORA_ORACLE_CACHE"));
    let scenario = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/prism-12/forge-1.5.2");
    let ctx = RuntimeContext { java_architecture: "64".into(), java_real_architecture: "amd64".into(), system: "linux".into() };

    // The profile as the scenario resolved it (after/mmc-pack.json) with the
    // fixture's meta files.
    let inst = scenario.join("after/instances/inst");
    let built = instance_profile::build(&inst, &scenario.join("meta"), &ctx).unwrap();
    assert!(!built.profile.jar_mods.is_empty(), "scenario must have jar mods");

    // Inputs resolve into the oracle cache's central libraries dir.
    let jarmods = built.profile.jar_mod_files(&ctx, &oracle, &inst.join("jarmods"));
    let source = built.profile.main_jar_file(&ctx, &oracle, &inst.join("libraries")).expect("main jar");
    for p in jarmods.iter().chain(std::iter::once(&source)) {
        assert!(p.is_file(), "missing oracle cache input {}", p.display());
    }

    let out = tempfile::tempdir().unwrap();
    let bin = out.path().join("bin");
    mod_minecraft_jar(&source, &bin, &jarmods).unwrap();

    // What the real Prism launched with.
    let golden: Vec<(String, u64, u32)> = {
        let launch: serde_json::Value =
            serde_json::from_slice(&std::fs::read(scenario.join("launch.json")).unwrap()).unwrap();
        launch["launches"][0]["main_jar"]
            .as_array()
            .expect("fixture must record main_jar (rerun the oracle for forge-1.5.2)")
            .iter()
            .map(|e| {
                (
                    e[0].as_str().unwrap().to_owned(),
                    e[1].as_u64().unwrap(),
                    e[2].as_u64().unwrap() as u32,
                )
            })
            .collect()
    };
    assert!(golden.len() > 3000, "suspiciously small golden jar: {}", golden.len());

    // Our build, in central-directory order — same as Prism's.
    let ours = read_entries(&bin.join("minecraft.jar"));
    assert_eq!(ours.len(), golden.len(), "entry count differs");
    assert_eq!(ours, golden, "entry list differs from Prism's build (central-directory order)");
    // The META-INF filter applies only to the source jar: entries the Forge
    // universal itself carries survive.
    assert!(ours.iter().any(|(n, _, _)| n.contains("META-INF")));
    assert!(ours.iter().any(|(n, _, _)| n.starts_with("net/minecraftforge/")));
}

fn read_entries(path: &std::path::Path) -> Vec<(String, u64, u32)> {
    let mut zip = zip::ZipArchive::new(std::io::BufReader::new(std::fs::File::open(path).unwrap())).unwrap();
    (0..zip.len())
        .map(|i| {
            let e = zip.by_index(i).unwrap();
            (e.name().to_owned(), e.size(), e.crc32())
        })
        .collect()
}
