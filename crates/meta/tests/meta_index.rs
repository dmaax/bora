//! Real meta indexes from meta.prismlauncher.org (snapshot taken by the oracle
//! runs, tests/fixtures/prism-meta-index) parse, and the selections Prism makes from
//! them are consistent with what Prism resolved in the oracle scenarios.

use std::io::Read;
use std::path::PathBuf;

use bora_meta::index::{MetaIndex, VersionList};

fn read_gz(rel: &str) -> Vec<u8> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/prism-meta-index").join(rel);
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(std::fs::File::open(p).unwrap()).read_to_end(&mut out).unwrap();
    out
}

fn list(uid: &str) -> VersionList {
    VersionList::parse(&read_gz(&format!("{uid}/index.json.gz"))).unwrap()
}

#[test]
fn all_snapshot_indexes_parse() {
    let index = MetaIndex::parse(&read_gz("index.json.gz")).unwrap();
    for uid in ["net.minecraft", "org.lwjgl", "org.lwjgl3", "net.fabricmc.fabric-loader", "net.fabricmc.intermediary", "org.quiltmc.quilt-loader", "net.minecraftforge", "net.neoforged", "com.mumfrey.liteloader"] {
        assert!(index.get(uid).is_some_and(|p| p.sha256.len() == 64), "{uid} missing from index.json");
        let l = list(uid);
        assert_eq!(l.uid, uid);
        assert!(!l.versions.is_empty());
        assert!(l.versions.windows(2).all(|w| w[0].time >= w[1].time), "{uid} not sorted newest first");
    }
}

#[test]
fn selections_match_oracle_scenarios() {
    let mc = list("net.minecraft");
    // Every Minecraft version used by a scenario exists and requires its LWJGL.
    for (v, lwjgl) in [("1.21.4", "org.lwjgl3"), ("1.20.1", "org.lwjgl3"), ("1.12.2", "org.lwjgl"), ("1.2.5", "org.lwjgl")] {
        let e = mc.get(v).unwrap();
        assert!(e.requires.iter().any(|r| r.uid == lwjgl), "{v}");
    }
    // The intermediary Prism added for Fabric/Quilt on 1.21.1 is the one requiring that MC.
    let inter = list("net.fabricmc.intermediary");
    assert_eq!(inter.latest_for_parent("net.minecraft", "1.21.1").unwrap().version, "1.21.1");
    // Loader versions chosen for the scenarios are flagged recommended in the snapshot.
    assert!(list("net.fabricmc.fabric-loader").get("0.20.1").unwrap().recommended);
    assert!(list("org.quiltmc.quilt-loader").get("0.30.2").unwrap().recommended);
    let forge = list("net.minecraftforge");
    assert_eq!(forge.recommended_for_parent("net.minecraft", "1.20.1").unwrap().version, "47.4.28");
    assert_eq!(forge.recommended_for_parent("net.minecraft", "1.12.2").unwrap().version, "14.23.5.2859");
}
