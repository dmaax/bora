//! CurseForge fingerprints against Prism's own implementation: the values in
//! `tests/fixtures/prism-src/Murmur2/expected.tsv` were printed by
//! `driver.cpp` built with Prism 12.0.0's `libraries/murmur2/src/MurmurHash2.cpp`
//! and the filter of `modplatform/helpers/HashUtils.cpp`.

use bora_modplatform::flame::murmur2::fingerprint;

/// The driver's LCG bytes.
fn lcg(n: usize, seed: u32) -> Vec<u8> {
    let mut x = seed;
    (0..n)
        .map(|_| {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (x >> 16) as u8
        })
        .collect()
}

#[test]
fn fingerprints_match_prism() {
    let expected = include_str!("../../../tests/fixtures/prism-src/Murmur2/expected.tsv");
    let texts = [("", ""), ("a", "a"), ("ab", "ab"), ("abc", "abc"), ("abcd", "abcd"), ("abcde", "abcde"), ("Hello, World!", "Hello, World!"), ("white space", " \t\r\nwhite space\n")];
    let mut checked = 0;
    for line in expected.lines() {
        let (name, value) = line.split_once('\t').unwrap();
        let data = if let Some(text) = name.strip_prefix("text:") {
            texts.iter().find(|(n, _)| *n == text).unwrap().1.as_bytes().to_vec()
        } else {
            let mut parts = name.strip_prefix("lcg:").unwrap().split(':');
            lcg(parts.next().unwrap().parse().unwrap(), parts.next().unwrap().parse().unwrap())
        };
        assert_eq!(fingerprint(&data), value.parse::<u32>().unwrap(), "{name}");
        checked += 1;
    }
    assert_eq!(checked, 18);
}
