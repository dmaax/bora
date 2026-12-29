//! Our engine against goldens captured from real Prism 12.0.0 driven through
//! its GUI (`tests/parity/run-gui.sh`, `tests/fixtures/prism-12/<scenario>/`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rl_engine::import::Request;
use rl_modplatform::mrpack::Imported;

fn fixture(scenario: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/prism-12").join(scenario)
}

/// Every file under `root` (relative path → bytes), staging folders left out.
fn files(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(dir: &Path, root: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).unwrap().map(Result::unwrap) {
            let path = entry.path();
            let rel = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
            if path.is_dir() {
                walk(&path, root, out);
            } else {
                out.insert(rel, std::fs::read(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

/// `instance.cfg` with its random `uuid` value replaced.
fn without_uuid(cfg: &[u8]) -> String {
    String::from_utf8_lossy(cfg).lines().map(|l| if l.starts_with("uuid=") { "uuid=<UUID>" } else { l }).collect::<Vec<_>>().join("\n")
}

fn assert_same_instance(ours: &Path, prism: &Path, case: &str) {
    let (ours, prism) = (files(ours), files(prism));
    assert_eq!(ours.keys().collect::<Vec<_>>(), prism.keys().collect::<Vec<_>>(), "{case}: file list");
    for (rel, expected) in &prism {
        let got = &ours[rel];
        if rel == "instance.cfg" {
            assert_eq!(without_uuid(got), without_uuid(expected), "{case}: {rel}");
            assert!(String::from_utf8_lossy(got).contains("\nuuid="), "{case}: instance.cfg has a uuid");
        } else {
            assert_eq!(String::from_utf8_lossy(got), String::from_utf8_lossy(expected), "{case}: {rel}");
        }
    }
}

/// `technic-import`: local Technic zips through `--import <file>` and OK.
#[tokio::test]
async fn technic_zips_import_like_prism() {
    let golden = fixture("technic-import");
    let mut cases: Vec<PathBuf> = std::fs::read_dir(golden.join("input")).unwrap().map(|e| e.unwrap().path()).collect();
    cases.sort();
    assert_eq!(cases.len(), 6);
    for zip in cases {
        let case = zip.file_stem().unwrap().to_string_lossy().into_owned();
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let catalog = rl_engine::resources::Catalog::open(Some(&data), "", &rl_modplatform::Kind::Modpack.into()).unwrap();
        let request = Request { source: zip.display().to_string(), ..Request::default() };
        let result = catalog.import(&request, &|_, _| {}).await;
        let error = golden.join("errors").join(format!("{case}.error"));
        if error.exists() {
            // Prism's error box, and no instance.
            let expected = std::fs::read_to_string(&error).unwrap();
            let err = result.err().unwrap_or_else(|| panic!("{case}: Prism failed with {expected:?}"));
            assert!(format!("{err:#}").contains(expected.trim()), "{case}: {err:#} vs {expected:?}");
            assert!(!data.join("instances").join(&case).exists(), "{case}");
            assert!(!golden.join("after/instances").join(&case).exists(), "{case}");
            continue;
        }
        let Imported::Created(created) = result.unwrap_or_else(|e| panic!("{case}: {e:#}")) else { panic!("{case}") };
        assert_eq!((created.id.as_str(), created.name.as_str()), (case.as_str(), case.as_str()));
        assert_same_instance(&data.join("instances").join(&case), &golden.join("after/instances").join(&case), &case);
    }
}
