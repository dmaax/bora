//! Fixture test: the setting catalog must match what Prism 12.0.0 registers.
//! Reads the pinned reference source (`reference/PrismLauncher`, see D-001).
//! Set `BORA_PRISM_SRC` to point elsewhere; set `BORA_REQUIRE_REFERENCE=1` (CI) to
//! fail instead of skipping when the source is absent.

use std::collections::BTreeSet;
use std::path::PathBuf;

use bora_config::catalog::{self, InstanceSettingKind};

fn prism_src() -> Option<PathBuf> {
    let p = std::env::var_os("BORA_PRISM_SRC")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../reference/PrismLauncher"));
    if p.join("launcher/Application.cpp").exists() {
        Some(p)
    } else {
        assert!(std::env::var_os("BORA_REQUIRE_REFERENCE").is_none(), "Prism reference source not found at {}", p.display());
        eprintln!("SKIP: Prism reference source not found at {}", p.display());
        None
    }
}

/// Extract string literals of the first argument of `call(` occurrences:
/// `call("A", ...)`, `call({ "A", "B" }, ...)`, `call(x->getSetting("A"), ...)`.
fn extract(src: &str, call: &str) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    for (idx, _) in src.match_indices(call) {
        let rest = &src[idx + call.len()..];
        let rest = rest.trim_start();
        let lits: Vec<String> = if let Some(r) = rest.strip_prefix('{') {
            let end = r.find('}').unwrap();
            r[..end].split(',').map(|s| s.trim().trim_matches('"').to_owned()).collect()
        } else if let Some(r) = rest.strip_prefix('"') {
            vec![r[..r.find('"').unwrap()].to_owned()]
        } else if let Some(pos) = rest.find("getSetting(\"") {
            let r = &rest[pos + "getSetting(\"".len()..];
            vec![r[..r.find('"').unwrap()].to_owned()]
        } else {
            continue; // e.g. the function definition itself
        };
        out.push(lits);
    }
    out
}

#[test]
fn global_catalog_matches_prism_source() {
    let Some(src) = prism_src() else { return };
    let mut prism: BTreeSet<Vec<String>> = BTreeSet::new();
    for file in ["launcher/Application.cpp", "launcher/tools/JProfiler.cpp", "launcher/tools/JVisualVM.cpp"] {
        let text = std::fs::read_to_string(src.join(file)).unwrap();
        prism.extend(extract(&text, "registerSetting("));
    }
    let ours: BTreeSet<Vec<String>> = catalog::GLOBAL.iter().map(|s| s.keys.iter().map(|k| k.to_string()).collect()).collect();
    let missing: Vec<_> = prism.difference(&ours).collect();
    let extra: Vec<_> = ours.difference(&prism).collect();
    assert!(missing.is_empty() && extra.is_empty(), "missing from catalog: {missing:?}\nnot in Prism: {extra:?}");
}

#[test]
fn instance_catalog_matches_prism_source() {
    let Some(src) = prism_src() else { return };
    let mut prism: BTreeSet<String> = BTreeSet::new();
    for file in ["launcher/BaseInstance.cpp", "launcher/minecraft/MinecraftInstance.cpp"] {
        let text = std::fs::read_to_string(src.join(file)).unwrap();
        for call in ["registerSetting(", "registerOverride(", "registerPassthrough("] {
            for keys in extract(&text, call) {
                prism.insert(keys.join("|"));
            }
        }
    }
    let ours: BTreeSet<String> = catalog::INSTANCE
        .iter()
        .map(|s| match &s.kind {
            InstanceSettingKind::Local { keys, .. } => keys.join("|"),
            _ => s.id.to_owned(),
        })
        .collect();
    let missing: Vec<_> = prism.difference(&ours).collect();
    let extra: Vec<_> = ours.difference(&prism).collect();
    assert!(missing.is_empty() && extra.is_empty(), "missing from catalog: {missing:?}\nnot in Prism: {extra:?}");
}
