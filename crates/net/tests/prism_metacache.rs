//! Oracle-backed: `metacache` files written by Prism 12.0.0 in every scenario are
//! loaded and re-saved byte-identically.

use std::path::{Path, PathBuf};

use bora_net::MetaCache;

#[test]
fn prism_metacache_roundtrips() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/prism-12");
    let mut checked = 0;
    for entry in std::fs::read_dir(&root).unwrap() {
        let f = entry.unwrap().path().join("after/metacache");
        let Ok(original) = std::fs::read(&f) else { continue };
        let mut cache = MetaCache::with_prism_bases(Path::new("/work/data"));
        cache.load_bytes(&original);
        assert_eq!(String::from_utf8(cache.to_bytes()).unwrap(), String::from_utf8(original).unwrap(), "{}", f.display());
        checked += 1;
    }
    assert!(checked >= 20, "only {checked} metacache fixtures");
}
