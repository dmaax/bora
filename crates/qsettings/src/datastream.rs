//! Minimal reader for `QDataStream` (version `Qt_4_0`) serialised `QVariant`s, as
//! found inside `@Variant(...)` INI values.
//!
//! Only the core types that launcher settings ever stored are supported (maps,
//! lists, strings, numbers, booleans, byte arrays). Anything else yields `None`
//! and callers must keep the raw bytes untouched.

use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub enum QVariant {
    Null,
    Bool(bool),
    Int(i64),
    UInt(u64),
    Double(f64),
    String(Option<String>),
    StringList(Vec<Option<String>>),
    ByteArray(Option<Vec<u8>>),
    List(Vec<QVariant>),
    Map(BTreeMap<String, QVariant>),
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(n)?;
        let s = self.data.get(self.pos..end)?;
        self.pos = end;
        Some(s)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_be_bytes(self.take(8)?.try_into().ok()?))
    }
    fn qstring(&mut self) -> Option<Option<String>> {
        let len = self.u32()?;
        if len == 0xFFFF_FFFF {
            return Some(None);
        }
        if len % 2 != 0 {
            return None;
        }
        let bytes = self.take(len as usize)?;
        let (pairs, _) = bytes.as_chunks::<2>();
        let units: Vec<u16> = pairs.iter().map(|c| u16::from_be_bytes(*c)).collect();
        Some(Some(String::from_utf16_lossy(&units)))
    }
    fn bytearray(&mut self) -> Option<Option<Vec<u8>>> {
        let len = self.u32()?;
        if len == 0xFFFF_FFFF {
            return Some(None);
        }
        Some(Some(self.take(len as usize)?.to_vec()))
    }
    fn count(&mut self) -> Option<usize> {
        let n = self.u32()? as usize;
        // Defensive bound: every element needs at least 4 bytes.
        if n > self.data.len().saturating_sub(self.pos) / 4 + 1 {
            return None;
        }
        Some(n)
    }

    fn variant(&mut self, depth: u32) -> Option<QVariant> {
        if depth > 32 {
            return None;
        }
        let type_id = self.u32()?;
        // Qt_4_0 streams carry no is-null flag.
        Some(match type_id {
            0 => QVariant::Null,
            1 => QVariant::Bool(self.u8()? != 0),
            2 => QVariant::Int(self.u32()? as i32 as i64),
            3 => QVariant::UInt(self.u32()? as u64),
            4 => QVariant::Int(self.u64()? as i64),
            5 => QVariant::UInt(self.u64()?),
            6 => QVariant::Double(f64::from_bits(self.u64()?)),
            8 => {
                let n = self.count()?;
                let mut m = BTreeMap::new();
                for _ in 0..n {
                    let k = self.qstring()?.unwrap_or_default();
                    let v = self.variant(depth + 1)?;
                    m.insert(k, v);
                }
                QVariant::Map(m)
            }
            9 => {
                let n = self.count()?;
                let mut l = Vec::with_capacity(n);
                for _ in 0..n {
                    l.push(self.variant(depth + 1)?);
                }
                QVariant::List(l)
            }
            10 => QVariant::String(self.qstring()?),
            11 => {
                let n = self.count()?;
                let mut l = Vec::with_capacity(n);
                for _ in 0..n {
                    l.push(self.qstring()?);
                }
                QVariant::StringList(l)
            }
            12 => QVariant::ByteArray(self.bytearray()?),
            _ => return None,
        })
    }
}

/// Decode the payload of an `@Variant(...)` value.
pub fn decode_variant(bytes: &[u8]) -> Option<QVariant> {
    let mut r = Reader { data: bytes, pos: 0 };
    r.variant(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn qs(s: &str) -> Vec<u8> {
        let units: Vec<u16> = s.encode_utf16().collect();
        let mut v = ((units.len() * 2) as u32).to_be_bytes().to_vec();
        for u in units {
            v.extend(u.to_be_bytes());
        }
        v
    }

    #[test]
    fn decodes_env_map() {
        // QVariantMap { "A": "1", "PATH": "/x" } streamed with Qt_4_0
        let mut b = 8u32.to_be_bytes().to_vec();
        b.extend(2u32.to_be_bytes());
        b.extend(qs("A"));
        b.extend(10u32.to_be_bytes());
        b.extend(qs("1"));
        b.extend(qs("PATH"));
        b.extend(10u32.to_be_bytes());
        b.extend(qs("/x"));
        let v = decode_variant(&b).unwrap();
        let QVariant::Map(m) = v else { panic!() };
        assert_eq!(m["A"], QVariant::String(Some("1".into())));
        assert_eq!(m["PATH"], QVariant::String(Some("/x".into())));
    }

    #[test]
    fn rejects_truncated_and_unknown() {
        assert_eq!(decode_variant(&[0, 0, 0, 10, 0, 0, 0, 8, 0]), None);
        assert_eq!(decode_variant(&[0, 0, 0, 77]), None);
        assert_eq!(decode_variant(&[0, 0, 0, 8, 0xFF, 0xFF, 0xFF, 0xFF]), None);
    }
}
