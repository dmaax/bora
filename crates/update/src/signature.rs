//! Signatures of update artifacts (UPD-04, D-047a) — Prism has none.
//!
//! The format is minisign's: a detached `<asset>.minisig` file next to the
//! asset in the release, checked with an Ed25519 public key built into the
//! binary (`BORA_UPDATE_PUBKEY` at build time, the base64 line of a minisign
//! public key). Without a key nothing is installed.
//!
//! ```text
//! untrusted comment: <anything>
//! base64(<"ED" | "Ed"> <key id: 8 bytes> <signature: 64 bytes>)
//! trusted comment: timestamp:<unix time>\tfile:<asset file name>
//! base64(<global signature: 64 bytes over signature ‖ trusted comment>)
//! ```
//!
//! `ED` signs the BLAKE2b-512 hash of the file (minisign's default), `Ed`
//! the file itself. Beyond minisign, the trusted comment must name the file
//! being installed (`file:<name>`), so a signature cannot be moved to another
//! asset (for example an older, also signed, release).

use std::io::Read;
use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use blake2::{Blake2b512, Digest};
use ed25519_dalek::{Signature, VerifyingKey};

use crate::Error;

/// The suffix of signature assets.
pub const SIGNATURE_SUFFIX: &str = ".minisig";

const ALG_PREHASHED: [u8; 2] = *b"ED";
const ALG_LEGACY: [u8; 2] = *b"Ed";

/// A minisign public key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicKey {
    pub key_id: [u8; 8],
    key: VerifyingKey,
}

impl PublicKey {
    /// A minisign public key: the whole `.pub` file or just its base64 line.
    pub fn parse(text: &str) -> Result<Self, Error> {
        let line = text
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with("untrusted comment:"))
            .ok_or_else(|| Error::Signature("the public key is empty".into()))?;
        let raw = STANDARD.decode(line).map_err(|e| Error::Signature(format!("the public key is not base64: {e}")))?;
        if raw.len() != 42 || raw[..2] != ALG_LEGACY {
            return Err(Error::Signature("not a minisign Ed25519 public key".into()));
        }
        let key_id: [u8; 8] = raw[2..10].try_into().expect("8 bytes");
        let bytes: [u8; 32] = raw[10..].try_into().expect("32 bytes");
        let key = VerifyingKey::from_bytes(&bytes).map_err(|e| Error::Signature(format!("bad public key: {e}")))?;
        Ok(PublicKey { key_id, key })
    }

    /// The key built into this binary (`BORA_UPDATE_PUBKEY`); `None` if there
    /// is none, or it does not parse — updates are then refused.
    pub fn embedded() -> Option<Self> {
        option_env!("BORA_UPDATE_PUBKEY").filter(|k| !k.trim().is_empty()).and_then(|k| Self::parse(k).ok())
    }

    /// The base64 line of the public key file (what `BORA_UPDATE_PUBKEY` takes).
    pub fn to_base64(&self) -> String {
        let mut raw = Vec::with_capacity(42);
        raw.extend_from_slice(&ALG_LEGACY);
        raw.extend_from_slice(&self.key_id);
        raw.extend_from_slice(self.key.as_bytes());
        STANDARD.encode(raw)
    }

    /// Checks `file` against the `.minisig` text; the trusted comment must name
    /// `file_name`. Returns the trusted comment.
    pub fn verify_file(&self, file: &Path, file_name: &str, signature: &str) -> Result<String, Error> {
        let sig = SignatureFile::parse(signature)?;
        let mut f = std::fs::File::open(file).map_err(|e| Error::Io(format!("{}: {e}", file.display())))?;
        let message = if sig.algorithm == ALG_PREHASHED {
            let mut hasher = Blake2b512::new();
            let mut buf = vec![0u8; 1 << 16];
            loop {
                let n = f.read(&mut buf).map_err(|e| Error::Io(e.to_string()))?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
            }
            hasher.finalize().to_vec()
        } else {
            let mut all = Vec::new();
            f.read_to_end(&mut all).map_err(|e| Error::Io(e.to_string()))?;
            all
        };
        self.check(&sig, &message, file_name)
    }

    /// [`verify_file`](Self::verify_file) for bytes in memory.
    pub fn verify_bytes(&self, data: &[u8], file_name: &str, signature: &str) -> Result<String, Error> {
        let sig = SignatureFile::parse(signature)?;
        let message = if sig.algorithm == ALG_PREHASHED { Blake2b512::digest(data).to_vec() } else { data.to_vec() };
        self.check(&sig, &message, file_name)
    }

    fn check(&self, sig: &SignatureFile, message: &[u8], file_name: &str) -> Result<String, Error> {
        if sig.key_id != self.key_id {
            return Err(Error::Signature(format!(
                "signed with key {} but this build trusts key {}",
                hex_id(&sig.key_id),
                hex_id(&self.key_id)
            )));
        }
        self.key
            .verify_strict(message, &Signature::from_bytes(&sig.signature))
            .map_err(|_| Error::Signature("the signature does not match the file".into()))?;
        let mut global = Vec::with_capacity(64 + sig.trusted_comment.len());
        global.extend_from_slice(&sig.signature);
        global.extend_from_slice(sig.trusted_comment.as_bytes());
        self.key
            .verify_strict(&global, &Signature::from_bytes(&sig.global_signature))
            .map_err(|_| Error::Signature("the trusted comment's signature does not match".into()))?;
        let named = sig.trusted_comment.split('\t').filter_map(|f| f.strip_prefix("file:")).any(|f| f == file_name);
        if !named {
            return Err(Error::Signature(format!("the signature is not for '{file_name}' (trusted comment: {})", sig.trusted_comment)));
        }
        Ok(sig.trusted_comment.clone())
    }
}

/// minisign shows key ids as little-endian 64-bit hex.
fn hex_id(id: &[u8; 8]) -> String {
    format!("{:016X}", u64::from_le_bytes(*id))
}

struct SignatureFile {
    algorithm: [u8; 2],
    key_id: [u8; 8],
    signature: [u8; 64],
    trusted_comment: String,
    global_signature: [u8; 64],
}

impl SignatureFile {
    fn parse(text: &str) -> Result<Self, Error> {
        let bad = |what: &str| Error::Signature(format!("not a minisign signature: {what}"));
        let mut lines = text.lines().map(|l| l.trim_end_matches('\r'));
        let untrusted = lines.next().ok_or_else(|| bad("empty"))?;
        if !untrusted.starts_with("untrusted comment:") {
            return Err(bad("no untrusted comment"));
        }
        let raw = STANDARD.decode(lines.next().ok_or_else(|| bad("no signature"))?.trim()).map_err(|_| bad("the signature is not base64"))?;
        if raw.len() != 74 {
            return Err(bad("wrong signature length"));
        }
        let algorithm: [u8; 2] = raw[..2].try_into().expect("2");
        if algorithm != ALG_PREHASHED && algorithm != ALG_LEGACY {
            return Err(bad("unknown algorithm"));
        }
        let trusted = lines.next().ok_or_else(|| bad("no trusted comment"))?;
        let trusted_comment = trusted.strip_prefix("trusted comment: ").ok_or_else(|| bad("no trusted comment"))?.to_owned();
        let global = STANDARD.decode(lines.next().ok_or_else(|| bad("no global signature"))?.trim()).map_err(|_| bad("the global signature is not base64"))?;
        let global_signature: [u8; 64] = global.as_slice().try_into().map_err(|_| bad("wrong global signature length"))?;
        Ok(SignatureFile {
            algorithm,
            key_id: raw[2..10].try_into().expect("8"),
            signature: raw[10..].try_into().expect("64"),
            trusted_comment,
            global_signature,
        })
    }
}

/// A minisign secret key, for tests and release tooling (`minisign -S`
/// produces the same files).
pub struct SecretKey {
    pub key_id: [u8; 8],
    key: ed25519_dalek::SigningKey,
}

impl SecretKey {
    /// A key from a 32-byte seed.
    pub fn from_seed(seed: [u8; 32], key_id: [u8; 8]) -> Self {
        SecretKey { key_id, key: ed25519_dalek::SigningKey::from_bytes(&seed) }
    }

    pub fn public(&self) -> PublicKey {
        PublicKey { key_id: self.key_id, key: self.key.verifying_key() }
    }

    /// The `.minisig` text for `data` (prehashed, as `minisign -S`).
    pub fn sign(&self, data: &[u8], trusted_comment: &str) -> String {
        use ed25519_dalek::Signer as _;
        let sig = self.key.sign(&Blake2b512::digest(data)).to_bytes();
        let mut raw = Vec::with_capacity(74);
        raw.extend_from_slice(&ALG_PREHASHED);
        raw.extend_from_slice(&self.key_id);
        raw.extend_from_slice(&sig);
        let mut global = sig.to_vec();
        global.extend_from_slice(trusted_comment.as_bytes());
        let global = self.key.sign(&global).to_bytes();
        format!(
            "untrusted comment: signature from minisign secret key\n{}\ntrusted comment: {trusted_comment}\n{}\n",
            STANDARD.encode(raw),
            STANDARD.encode(global)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> SecretKey {
        SecretKey::from_seed([7; 32], *b"testkey1")
    }

    #[test]
    fn signs_and_verifies() {
        let sk = key();
        let pk = sk.public();
        let data = b"the archive";
        let sig = sk.sign(data, "timestamp:1767000000\tfile:Bora-Linux-portable.tar.gz");
        assert_eq!(pk.verify_bytes(data, "Bora-Linux-portable.tar.gz", &sig).unwrap(), "timestamp:1767000000\tfile:Bora-Linux-portable.tar.gz");
        // the public key round-trips through its file form
        let file = format!("untrusted comment: minisign public key\n{}\n", pk.to_base64());
        assert_eq!(PublicKey::parse(&file).unwrap(), pk);
        assert_eq!(PublicKey::parse(&pk.to_base64()).unwrap(), pk);
    }

    #[test]
    fn refuses_what_does_not_match() {
        let sk = key();
        let pk = sk.public();
        let sig = sk.sign(b"the archive", "timestamp:1\tfile:a.tar.gz");
        assert!(matches!(pk.verify_bytes(b"the archivE", "a.tar.gz", &sig), Err(Error::Signature(_))));
        // another file's signature
        assert!(pk.verify_bytes(b"the archive", "b.tar.gz", &sig).is_err());
        // the trusted comment was edited
        let forged = sig.replace("file:a.tar.gz", "file:b.tar.gz");
        assert!(pk.verify_bytes(b"the archive", "b.tar.gz", &forged).unwrap_err().to_string().contains("trusted comment"));
        // another key
        let other = SecretKey::from_seed([8; 32], *b"otherkey");
        assert!(other.public().verify_bytes(b"the archive", "a.tar.gz", &sig).unwrap_err().to_string().contains("trusts key"));
        // the same key id but another key
        let impostor = SecretKey::from_seed([9; 32], *b"testkey1");
        assert!(impostor.public().verify_bytes(b"the archive", "a.tar.gz", &sig).is_err());
        assert!(pk.verify_bytes(b"x", "a", "garbage").is_err());
        assert!(PublicKey::parse("RWQ=").is_err());
    }

    /// Signatures made by the real `minisign` tool: the test vectors of the
    /// `minisign-verify` crate (its `verify` and `verify_prehashed` tests).
    #[test]
    fn minisign_tools_format() {
        let pk = PublicKey::parse("untrusted comment: minisign public key E7620F1842B4E81F\nRWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3").unwrap();
        assert_eq!(hex_id(&pk.key_id), "E7620F1842B4E81F");
        let prehashed = "untrusted comment: signature from minisign secret key\n\
                         RUQf6LRCGA9i559r3g7V1qNyJDApGip8MfqcadIgT9CuhV3EMhHoN1mGTkUidF/z7SrlQgXdy8ofjb7bNJJylDOocrCo8KLzZwo=\n\
                         trusted comment: timestamp:1556193335\tfile:test\n\
                         y/rUw2y8/hOUYjZU71eHp/Wo1KZ40fGy2VJEDl34XMJM+TX48Ss/17u3IvIfbVR1FkZZSNCisQbuQY+bHwhEBg==";
        assert_eq!(pk.verify_bytes(b"test", "test", prehashed).unwrap(), "timestamp:1556193335\tfile:test");
        let legacy = "untrusted comment: signature from minisign secret key\n\
                      RWQf6LRCGA9i59SLOFxz6NxvASXDJeRtuZykwQepbDEGt87ig1BNpWaVWuNrm73YiIiJbq71Wi+dP9eKL8OC351vwIasSSbXxwA=\n\
                      trusted comment: timestamp:1555779966\tfile:test\n\
                      QtKMXWyYcwdpZAlPF7tE2ENJkRd1ujvKjlj1m9RtHTBnZPa5WKU5uWRs5GoP5M/VqE81QFuMKI5k/SfNQUaOAA==";
        assert_eq!(pk.verify_bytes(b"test", "test", legacy).unwrap(), "timestamp:1555779966\tfile:test");
        assert!(pk.verify_bytes(b"Test", "test", legacy).is_err());
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("test"), b"test").unwrap();
        assert!(pk.verify_file(&dir.path().join("test"), "test", prehashed).is_ok());
        assert!(pk.verify_file(&dir.path().join("test"), "test", legacy).is_ok());
    }
}
