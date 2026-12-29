//! Our engine against goldens captured from real Prism 12.0.0 driven through
//! its GUI (`tests/parity/run-gui.sh`, `tests/fixtures/prism-12-gui/<scenario>/`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use bora_engine::import::Request;
use bora_modplatform::mrpack::Imported;

fn fixture(scenario: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/prism-12-gui").join(scenario)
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
        let catalog = bora_engine::resources::Catalog::open(Some(&data), "", &bora_modplatform::Kind::Modpack.into()).unwrap();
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

/// `shortcut`: Create Shortcut twice on one instance (Desktop with the default
/// name; Applications with a typed name, `--server` and `--profile`). The
/// launcher's own path differs by design (D-036): Prism's
/// `/opt/prism/bin/prismlauncher` and ours are both written as `<APP>`; the data
/// dir and home are the container's (`/work/data`, `/work/home`).
#[cfg(target_os = "linux")]
#[test]
fn shortcuts_are_created_like_prism() {
    use bora_engine::shortcuts::{self, Locations, Platform, Request, Target};
    let golden = fixture("shortcut");
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    let inst = data.join("instances/inst");
    std::fs::create_dir_all(&inst).unwrap();
    for f in ["instance.cfg", "mmc-pack.json"] {
        std::fs::copy(golden.join("before/instances/inst").join(f), inst.join(f)).unwrap();
    }
    let locations = Locations::of(Platform::Linux, &|_| None, &home, &|_| None);
    let app = Path::new("/bora/bin/bora");
    let cases = [
        ("Shortcut: Test!", Target::Desktop, vec![]),
        ("Join Server", Target::Applications, ["--server", "mc.example.org:25565", "--profile", "MockPlayer"].map(String::from).to_vec()),
    ];
    for (name, target, extra_args) in cases {
        let file = shortcuts::file_path(Platform::Linux, &locations, target, name).unwrap();
        let request = Request { name: name.into(), icon_key: String::new(), extra_args, target };
        shortcuts::create(Some(&data), "inst", &request, &file, app).unwrap();
    }
    let norm = |text: String| {
        text.replace(&data.display().to_string(), "/work/data")
            .replace(&home.display().to_string(), "/work/home")
            .replace(&app.display().to_string(), "<APP>")
            .replace("/opt/prism/bin/prismlauncher", "<APP>")
    };
    // The desktop entries, byte for byte, and executable.
    for rel in ["Desktop/Shortcut- Test-.desktop", ".local/share/applications/Join Server.desktop"] {
        let ours = home.join(rel);
        let expected = std::fs::read_to_string(golden.join("after/home").join(rel)).unwrap();
        assert_eq!(norm(std::fs::read_to_string(&ours).unwrap()), norm(expected), "{rel}");
        use std::os::unix::fs::PermissionsExt;
        // Prism: 0755 under the container's umask 022 = the file's mode plus
        // the three executable bits; the rest follows the umask in both.
        assert_eq!(std::fs::metadata(&ours).unwrap().permissions().mode() & 0o111, 0o111, "{rel}");
    }
    let tree = std::fs::read_to_string(golden.join("tree.txt")).unwrap();
    assert!(tree.contains("home/Desktop/Shortcut- Test-.desktop 228 755\n"), "{tree}");
    // The `shortcuts` setting (and the rest of instance.cfg).
    let cfg = |p: &Path| norm(std::fs::read_to_string(p).unwrap());
    assert_eq!(cfg(&inst.join("instance.cfg")), cfg(&golden.join("after/instances/inst/instance.cfg")));
    // The icon: a 64-pixel PNG next to instance.cfg (rendered by Qt there, by
    // us here: the pixels are not compared).
    for icon in [inst.join("icon.png"), golden.join("after/instances/inst/icon.png")] {
        let png = std::fs::read(&icon).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        let (w, h) = (u32::from_be_bytes(png[16..20].try_into().unwrap()), u32::from_be_bytes(png[20..24].try_into().unwrap()));
        assert_eq!((w, h), (64, 64), "{}", icon.display());
    }
}

/// The components of an `mmc-pack.json` (uid, version, important).
fn components(bytes: &[u8]) -> Vec<(String, String, bool)> {
    let pack: serde_json::Value = serde_json::from_slice(bytes).unwrap();
    let list = pack["components"].as_array().unwrap();
    list.iter().map(|c| (c["uid"].as_str().unwrap().into(), c["version"].as_str().unwrap().into(), c["important"].as_bool().unwrap_or(false))).collect()
}

/// `ftb-app-import`: two FTB App instances picked on the FTB App Import page.
/// Prism re-saves the `mmc-pack.json` of an instance it has resolved since
/// (the `cached*` fields of the components): such a file is compared by its
/// components, one without them byte for byte.
#[test]
fn ftb_app_instances_import_like_prism() {
    let golden = fixture("ftb-app-import");
    let tmp = tempfile::tempdir().unwrap();
    let (data, ftb) = (tmp.path().join("data"), tmp.path().join("ftb"));
    for (rel, bytes) in files(&golden.join("input/ftb")) {
        std::fs::create_dir_all(ftb.join(&rel).parent().unwrap()).unwrap();
        std::fs::write(ftb.join(&rel), bytes).unwrap();
    }
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("prismlauncher.cfg"), format!("[General]\nFTBAppInstancesPath={}\n", ftb.display())).unwrap();
    let client = bora_engine::ftb::Client::open(Some(&data)).unwrap().with_home(&tmp.path().join("home"));
    let packs = client.app_instances();
    assert_eq!(packs.len(), 2);
    for pack in &packs {
        client.import_app(pack, "", None, &mut |_| {}).unwrap();
    }
    let prism = golden.join("after/instances");
    let mut names: Vec<String> = std::fs::read_dir(&prism).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    assert_eq!(names, ["FTB Synthetic Fabric", "FTB Synthetic Neo"]);
    for name in &names {
        let (ours, theirs) = (files(&data.join("instances").join(name)), files(&prism.join(name)));
        assert_eq!(ours.keys().collect::<Vec<_>>(), theirs.keys().collect::<Vec<_>>(), "{name}: file list");
        for (rel, expected) in &theirs {
            let got = &ours[rel];
            match rel.as_str() {
                "instance.cfg" => assert_eq!(without_uuid(got), without_uuid(expected), "{name}: {rel}"),
                "mmc-pack.json" if String::from_utf8_lossy(expected).contains("\"cachedName\"") => {
                    assert_eq!(components(got), components(expected), "{name}: {rel}")
                }
                _ => assert_eq!(String::from_utf8_lossy(got), String::from_utf8_lossy(expected), "{name}: {rel}"),
            }
        }
    }
    // The pack's picture became the icon `ftb_<name>_<id>` (a PNG under the .jpg name).
    let ours = files(&data.join("icons"));
    let theirs = files(&golden.join("after/icons"));
    assert_eq!(ours.keys().collect::<Vec<_>>(), theirs.keys().collect::<Vec<_>>());
    for (rel, expected) in &theirs {
        let pixels = |b: &[u8]| image::load_from_memory(b).unwrap().to_rgba8();
        assert_eq!(pixels(&ours[rel]), pixels(expected), "{rel}");
    }
}
