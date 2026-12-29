//! `mmc-pack.json` written by real Prism 12.0.0 (oracle) must re-serialise
//! byte-identically, except for the `cachedVolatile` → `volatile` quirk which Prism
//! itself does not round-trip.

use std::path::PathBuf;

use bora_instance::pack::PackProfileFile;

#[test]
fn prism_written_mmc_pack_roundtrips() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/prism-12");
    let mut checked = 0;
    for scenario in std::fs::read_dir(&root).unwrap() {
        let instances = scenario.unwrap().path().join("after/instances");
        let Ok(dirs) = std::fs::read_dir(&instances) else { continue };
        for inst in dirs {
            let f = inst.unwrap().path().join("mmc-pack.json");
            let Ok(original) = std::fs::read(&f) else { continue };
            let mut pack = PackProfileFile::parse(&original).unwrap();
            // Prism writes cachedVolatile but reads "volatile"; restore what Prism had
            // in memory when it wrote the file, then the bytes must match.
            let raw: serde_json::Value = serde_json::from_slice(&original).unwrap();
            for (c, r) in pack.components.iter_mut().zip(raw["components"].as_array().unwrap()) {
                c.cached_volatile = r.get("cachedVolatile").and_then(|v| v.as_bool()).unwrap_or(false);
            }
            assert_eq!(String::from_utf8(pack.to_bytes()).unwrap(), String::from_utf8(original).unwrap(), "{}", f.display());
            checked += 1;
        }
    }
    assert!(checked > 0, "no oracle mmc-pack.json fixtures");
}
