//! Oracle-backed fixtures: files written by the real Prism 12.0.0 (Qt 6.11 QSettings)
//! during `tests/parity` runs. Loading and re-saving them with our implementation
//! must reproduce Qt's bytes exactly (MIG-05 / CFG-02 / CFG-08).

use std::path::{Path, PathBuf};

use bora_config::{Flavor, IniFile};

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/prism-12")
}

fn cfg_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            cfg_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "cfg") && p.components().any(|c| c.as_os_str() == "after") {
            out.push(p);
        }
    }
}

#[test]
fn qt_written_cfg_files_roundtrip_byte_exact() {
    let mut files = Vec::new();
    cfg_files(&fixtures(), &mut files);
    assert!(!files.is_empty(), "no oracle fixtures found");
    for f in files {
        let original = std::fs::read(&f).unwrap();
        let mut ini = IniFile::load_bytes(&original, Flavor::Unix).unwrap();
        let ours = ini.to_bytes(Some(&original));
        assert_eq!(String::from_utf8_lossy(&ours), String::from_utf8_lossy(&original), "{}", f.display());
    }
}
