//! Oracle-backed: resolving each scenario's input `mmc-pack.json` (what we gave
//! Prism) must produce byte-for-byte the `mmc-pack.json` Prism 12.0.0 wrote.

use std::path::PathBuf;

use bora_instance::pack::PackProfileFile;
use bora_meta::resolve::{DirSource, Resolver};

/// Scenarios where we deliberately differ from Prism (docs/DECISIONS.md), compared
/// against another scenario's Prism output for the same input instead.
/// offline-mode: Prism 12.0.0 fails offline resolution of a not-yet-loaded
/// component (async local load treated as failure, D-014) and launches without
/// LWJGL; we resolve from the local cache like an online run would.
const DIVERGENCES: &[(&str, &str)] = &[("offline-mode", "vanilla-1.21.4")];

#[test]
fn resolution_matches_prism() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/prism-12");
    let mut failures = Vec::new();
    let mut checked = 0;
    for entry in std::fs::read_dir(&root).unwrap() {
        let scenario = entry.unwrap().path();
        let name = scenario.file_name().unwrap().to_string_lossy().into_owned();
        let before = std::fs::read(scenario.join("before/instances/inst/mmc-pack.json")).unwrap();
        let reference = DIVERGENCES.iter().find(|(s, _)| *s == name).map(|(_, r)| root.join(r)).unwrap_or_else(|| scenario.clone());
        let after = std::fs::read_to_string(reference.join("after/instances/inst/mmc-pack.json")).unwrap();
        let mut pack = PackProfileFile::parse(&before).unwrap();
        let source = DirSource { patches_dir: scenario.join("before/instances/inst/patches"), meta_root: reference.join("meta") };
        if let Err(e) = (Resolver { source: &source }).resolve(&mut pack, false) {
            failures.push(format!("{name}: {e}"));
            continue;
        }
        let ours = String::from_utf8(pack.to_bytes()).unwrap();
        if ours != after {
            failures.push(format!("{name}:\n--- ours\n{ours}\n--- prism\n{after}"));
        }
        checked += 1;
    }
    assert!(checked >= 21 || !failures.is_empty(), "only {checked} scenarios");
    assert!(failures.is_empty(), "{} mismatches:\n{}", failures.len(), failures.join("\n"));
}
