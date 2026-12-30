//! CurseForge fingerprints: port of Prism 12.0.0 `libraries/murmur2`
//! (`MurmurHash2.cpp`, seed 1, fed four bytes at a time) as used by
//! `modplatform/helpers/HashUtils.cpp` (`Algorithm::Murmur2`): tabs, line
//! feeds, carriage returns and spaces are left out.

/// 'm' and 'r' are mixing constants generated offline.
const M: u32 = 0x5bd1e995;
const R: u32 = 24;

/// `should_filter_out`
fn filtered(c: u8) -> bool {
    matches!(c, 9 | 10 | 13 | 32)
}

/// The fingerprint of a file's contents.
pub fn fingerprint(data: &[u8]) -> u32 {
    let kept = data.iter().copied().filter(|c| !filtered(*c));
    let size = kept.clone().count() as u32;
    // This forces a seed of 1.
    let mut h = 1 ^ size;
    let mut len = size;
    let mut block = [0u8; 4];
    let mut index = 0;
    for c in kept {
        block[index] = c;
        index = (index + 1) % 4;
        if index == 0 {
            // `FourBytes_MurmurHash2`, not the final mix (`len >= 4`).
            let mut k = u32::from_le_bytes(block);
            k = k.wrapping_mul(M);
            k ^= k >> R;
            k = k.wrapping_mul(M);
            h = h.wrapping_mul(M);
            h ^= k;
            len -= 4;
        }
    }
    // The final mix: the last few bytes, still in the block.
    if len >= 3 {
        h ^= u32::from(block[2]) << 16;
    }
    if len >= 2 {
        h ^= u32::from(block[1]) << 8;
    }
    if len >= 1 {
        h ^= u32::from(block[0]);
        h = h.wrapping_mul(M);
    }
    h ^= h >> 13;
    h = h.wrapping_mul(M);
    h ^= h >> 15;
    h
}

/// `Hashing::hash(file, Murmur2)`
pub fn file(path: &std::path::Path) -> std::io::Result<u32> {
    Ok(fingerprint(&std::fs::read(path)?))
}
