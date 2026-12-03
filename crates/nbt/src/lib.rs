//! Named Binary Tag (NBT), Java Edition flavour (big-endian), as used by
//! Minecraft's `servers.dat`. Port of the format Prism reads/writes via
//! `nbt::io::read_compound` / `nbt::io::write_tag` (`ServersPage.cpp`).
//!
//! Java NBT:
//! * a file is a single root compound: `0x0A name payload`;
//! * names are modified-UTF8: u16 length + bytes;
//! * `TAG_List` carries a single element type id;
//! * Bedrock (little-endian) is out of scope — `servers.dat` is Java flavour;
//! * servers.dat is *not* gzip-compressed (`level.dat` is — supported for
//!   completeness of the format).

use std::collections::BTreeMap;

/// NBT tag ids (Java Edition).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum TagId {
    End = 0,
    Byte = 1,
    Short = 2,
    Int = 3,
    Long = 4,
    Float = 5,
    Double = 6,
    ByteArray = 7,
    String = 8,
    List = 9,
    Compound = 10,
    IntArray = 11,
    LongArray = 12,
}

impl TagId {
    fn from_u8(v: u8) -> Option<TagId> {
        Some(match v {
            0 => TagId::End,
            1 => TagId::Byte,
            2 => TagId::Short,
            3 => TagId::Int,
            4 => TagId::Long,
            5 => TagId::Float,
            6 => TagId::Double,
            7 => TagId::ByteArray,
            8 => TagId::String,
            9 => TagId::List,
            10 => TagId::Compound,
            11 => TagId::IntArray,
            12 => TagId::LongArray,
            _ => return None,
        })
    }
}

/// A tag value. Ordered maps keep deterministic output (Prism's nbt library
/// preserves insertion order; we sort — NBT readers must not rely on it).
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    ByteArray(Vec<u8>),
    String(String),
    List(Vec<Value>),
    Compound(BTreeMap<String, Value>),
    IntArray(Vec<i32>),
    LongArray(Vec<i64>),
}

impl Value {
    pub fn id(&self) -> TagId {
        match self {
            Value::Byte(_) => TagId::Byte,
            Value::Short(_) => TagId::Short,
            Value::Int(_) => TagId::Int,
            Value::Long(_) => TagId::Long,
            Value::Float(_) => TagId::Float,
            Value::Double(_) => TagId::Double,
            Value::ByteArray(_) => TagId::ByteArray,
            Value::String(_) => TagId::String,
            Value::List(_) => TagId::List,
            Value::Compound(_) => TagId::Compound,
            Value::IntArray(_) => TagId::IntArray,
            Value::LongArray(_) => TagId::LongArray,
        }
    }

    pub fn as_compound(&self) -> Option<&BTreeMap<String, Value>> {
        match self {
            Value::Compound(c) => Some(c),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<&[Value]> {
        match self {
            Value::List(l) => Some(l),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_i32(&self) -> Option<i32> {
        match self {
            Value::Int(i) => Some(*i),
            _ => None,
        }
    }

    pub fn as_byte(&self) -> Option<i8> {
        match self {
            Value::Byte(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_byte_array(&self) -> Option<&[u8]> {
        match self {
            Value::ByteArray(b) => Some(b),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Long(l) => Some(*l),
            Value::Int(i) => Some(*i as i64),
            _ => None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum NbtError {
    #[error("unexpected end of input at {at}")]
    Eof { at: usize },
    #[error("invalid tag id {0}")]
    InvalidId(u8),
    #[error("bad string: not utf-8")]
    BadUtf8,
    #[error("nested too deeply")]
    Depth,
    #[error("input after the root compound: trailing data")]
    Trailing,
}

/// Minecraft's own limit.
const MAX_DEPTH: usize = 512;

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
    depth: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], NbtError> {
        let end = self.pos.checked_add(n).ok_or(NbtError::Eof { at: self.pos })?;
        if end > self.buf.len() {
            return Err(NbtError::Eof { at: self.pos });
        }
        let out = &self.buf[self.pos..end];
        self.pos = end;
        Ok(out)
    }

    fn u8(&mut self) -> Result<u8, NbtError> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, NbtError> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    fn i16(&mut self) -> Result<i16, NbtError> {
        Ok(self.u16()? as i16)
    }

    fn u32(&mut self) -> Result<u32, NbtError> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn i32(&mut self) -> Result<i32, NbtError> {
        Ok(self.u32()? as i32)
    }

    fn u64(&mut self) -> Result<u64, NbtError> {
        let b = self.take(8)?;
        Ok(u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
    }

    fn i64(&mut self) -> Result<i64, NbtError> {
        Ok(self.u64()? as i64)
    }

    fn f32(&mut self) -> Result<f32, NbtError> {
        Ok(f32::from_bits(self.u32()?))
    }

    fn f64(&mut self) -> Result<f64, NbtError> {
        Ok(f64::from_bits(self.u64()?))
    }

    fn string(&mut self) -> Result<String, NbtError> {
        let len = self.u16()? as usize;
        let bytes = self.take(len)?;
        decode(bytes).ok_or(NbtError::BadUtf8)
    }

    fn named(&mut self, id: TagId) -> Result<(String, Value), NbtError> {
        let name = self.string()?;
        let value = self.payload(id)?;
        Ok((name, value))
    }

    fn payload(&mut self, id: TagId) -> Result<Value, NbtError> {
        self.depth += 1;
        let value = if self.depth > MAX_DEPTH { Err(NbtError::Depth) } else { self.value(id) };
        self.depth -= 1;
        value
    }

    fn value(&mut self, id: TagId) -> Result<Value, NbtError> {
        Ok(match id {
            TagId::Byte => Value::Byte(self.u8()? as i8),
            TagId::Short => Value::Short(self.i16()?),
            TagId::Int => Value::Int(self.i32()?),
            TagId::Long => Value::Long(self.i64()?),
            TagId::Float => Value::Float(self.f32()?),
            TagId::Double => Value::Double(self.f64()?),
            TagId::ByteArray => {
                let len = self.i32()?;
                let n = usize::try_from(len).map_err(|_| NbtError::Eof { at: self.pos })?;
                Value::ByteArray(self.take(n)?.to_vec())
            }
            TagId::String => Value::String(self.string()?),
            TagId::List => {
                let elem = TagId::from_u8(self.u8()?).ok_or_else(|| NbtError::InvalidId(self.u8().unwrap_or_default()))?;
                let len = self.i32()?;
                let n = usize::try_from(len).map_err(|_| NbtError::Eof { at: self.pos })?;
                let mut items = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    items.push(self.payload(elem)?);
                }
                Value::List(items)
            }
            TagId::Compound => {
                let mut map = BTreeMap::new();
                loop {
                    let tid = self.u8()?;
                    if tid == TagId::End as u8 {
                        break;
                    }
                    let id = TagId::from_u8(tid).ok_or(NbtError::InvalidId(tid))?;
                    let (name, value) = self.named(id)?;
                    map.insert(name, value);
                }
                Value::Compound(map)
            }
            TagId::IntArray => {
                let len = self.i32()?;
                let n = usize::try_from(len).map_err(|_| NbtError::Eof { at: self.pos })?;
                let mut out = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    out.push(self.i32()?);
                }
                Value::IntArray(out)
            }
            TagId::LongArray => {
                let len = self.i32()?;
                let n = usize::try_from(len).map_err(|_| NbtError::Eof { at: self.pos })?;
                let mut out = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    out.push(self.i64()?);
                }
                Value::LongArray(out)
            }
            // A list that has elements, but of no type.
            TagId::End => return Err(NbtError::InvalidId(0)),
        })
    }
}

/// `nbt::io::read_compound` — read a file's root compound. Returns the
/// (empty) root name and the compound, like Prism's pair.
pub fn read_compound(data: &[u8]) -> Result<(String, Value), NbtError> {
    let mut r = Reader { buf: data, pos: 0, depth: 0 };
    let tid = r.u8()?;
    if tid != TagId::Compound as u8 {
        return Err(NbtError::InvalidId(tid));
    }
    let (name, value) = r.named(TagId::Compound)?;
    if r.pos != data.len() {
        return Err(NbtError::Trailing);
    }
    Ok((name, value))
}

/// Gzipped variant (`level.dat`).
pub fn read_compound_gzip(data: &[u8]) -> Result<(String, Value), NbtError> {
    read_compound(&gunzip(data)?)
}

fn gunzip(data: &[u8]) -> Result<Vec<u8>, NbtError> {
    use std::io::Read;
    let mut out = Vec::new();
    // More than any real file has.
    flate2::read::GzDecoder::new(data).take(512 << 20).read_to_end(&mut out).map_err(|_| NbtError::Eof { at: 0 })?;
    Ok(out)
}

/// Replaces one string in a gzipped file, and no other byte. `path` leads to it
/// from the root compound. `None` if there is no such string.
pub fn replace_string_gzip(data: &[u8], path: &[&str], new: &str) -> Result<Option<Vec<u8>>, NbtError> {
    use std::io::Write;
    let mut data = gunzip(data)?;
    read_compound(&data)?;
    let Some(range) = find_string(&data, path)? else { return Ok(None) };
    let mut string = Vec::new();
    write_string(&mut string, new);
    data.splice(range, string);
    let mut out = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    out.write_all(&data).and_then(|()| out.finish()).map(Some).map_err(|_| NbtError::Eof { at: 0 })
}

/// Where the string is, with its length.
fn find_string(data: &[u8], path: &[&str]) -> Result<Option<std::ops::Range<usize>>, NbtError> {
    let mut r = Reader { buf: data, pos: 1, depth: 0 };
    r.string()?;
    let mut path = path.iter().peekable();
    while let Some(wanted) = path.peek() {
        let id = r.u8()?;
        if id == TagId::End as u8 {
            break;
        }
        let id = TagId::from_u8(id).ok_or(NbtError::InvalidId(id))?;
        if r.string()? != **wanted {
            r.payload(id)?;
            continue;
        }
        path.next();
        match (id, path.peek()) {
            (TagId::Compound, Some(_)) => {}
            (TagId::String, None) => {
                let start = r.pos;
                r.string()?;
                return Ok(Some(start..r.pos));
            }
            _ => break,
        }
    }
    Ok(None)
}

/// Java's "modified UTF-8": characters beyond U+FFFF are two surrogates of three
/// bytes each, and NUL has two bytes. Plain UTF-8 is accepted too.
fn decode(bytes: &[u8]) -> Option<String> {
    if let Ok(s) = std::str::from_utf8(bytes) {
        return Some(s.to_owned());
    }
    let mut units = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let more = |n: usize| bytes.get(i + n).filter(|b| *b & 0xc0 == 0x80).map(|b| u16::from(b & 0x3f));
        let first = u16::from(bytes[i]);
        let (unit, length) = match first {
            0..0x80 => (first, 1),
            0xc0..0xe0 => ((first & 0x1f) << 6 | more(1)?, 2),
            0xe0..0xf0 => ((first & 0x0f) << 12 | more(1)? << 6 | more(2)?, 3),
            _ => return None,
        };
        units.push(unit);
        i += length;
    }
    Some(String::from_utf16_lossy(&units))
}

fn encode(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    for unit in s.encode_utf16() {
        let low = |shift: u16| 0x80 | (unit >> shift & 0x3f) as u8;
        match unit {
            1..0x80 => out.push(unit as u8),
            0..0x800 => out.extend([0xc0 | (unit >> 6) as u8, low(0)]),
            _ => out.extend([0xe0 | (unit >> 12) as u8, low(6), low(0)]),
        }
    }
    out
}

fn write_string(out: &mut Vec<u8>, s: &str) {
    let mut b = encode(s);
    // The length has 16 bits.
    if b.len() > usize::from(u16::MAX) {
        let end = s.char_indices().map(|(i, _)| i).take_while(|i| encode(&s[..*i]).len() <= usize::from(u16::MAX)).last().unwrap_or(0);
        b = encode(&s[..end]);
    }
    out.extend_from_slice(&(b.len() as u16).to_be_bytes());
    out.extend_from_slice(&b);
}

fn write_payload(out: &mut Vec<u8>, v: &Value) {
    match v {
        Value::Byte(b) => out.push(*b as u8),
        Value::Short(s) => out.extend_from_slice(&s.to_be_bytes()),
        Value::Int(i) => out.extend_from_slice(&i.to_be_bytes()),
        Value::Long(l) => out.extend_from_slice(&l.to_be_bytes()),
        Value::Float(f) => out.extend_from_slice(&f.to_bits().to_be_bytes()),
        Value::Double(d) => out.extend_from_slice(&d.to_bits().to_be_bytes()),
        Value::ByteArray(b) => {
            out.extend_from_slice(&(b.len() as i32).to_be_bytes());
            out.extend_from_slice(b);
        }
        Value::String(s) => write_string(out, s),
        Value::List(items) => {
            let elem = items.first().map(Value::id).unwrap_or(TagId::End);
            out.push(elem as u8);
            out.extend_from_slice(&(items.len() as i32).to_be_bytes());
            for item in items {
                write_payload(out, item);
            }
        }
        Value::Compound(map) => {
            for (name, value) in map {
                out.push(value.id() as u8);
                write_string(out, name);
                write_payload(out, value);
            }
            out.push(TagId::End as u8);
        }
        Value::IntArray(a) => {
            out.extend_from_slice(&(a.len() as i32).to_be_bytes());
            for i in a {
                out.extend_from_slice(&i.to_be_bytes());
            }
        }
        Value::LongArray(a) => {
            out.extend_from_slice(&(a.len() as i32).to_be_bytes());
            for l in a {
                out.extend_from_slice(&l.to_be_bytes());
            }
        }
    }
}

/// `nbt::io::write_tag` — write a file's root compound (uncompressed,
/// servers.dat flavour).
pub fn write_compound(name: &str, root: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    out.push(TagId::Compound as u8);
    write_string(&mut out, name);
    write_payload(&mut out, root);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> Value {
        // A servers.dat: list of compounds with name/ip/icon/acceptTextures.
        let mut root = BTreeMap::new();
        root.insert(
            "servers".to_string(),
            Value::List(vec![
                Value::Compound(BTreeMap::from([
                    ("name".to_string(), Value::String("Hypixel".into())),
                    ("ip".to_string(), Value::String("mc.hypixel.net".into())),
                    ("acceptTextures".to_string(), Value::Byte(1)),
                ])),
                Value::Compound(BTreeMap::from([
                    ("name".to_string(), Value::String("Local".into())),
                    ("ip".to_string(), Value::String("127.0.0.1:25565".into())),
                ])),
            ]),
        );
        Value::Compound(root)
    }

    #[test]
    fn strings_are_java_strings() {
        // DataOutputStream.writeUTF("a\u{0}é€😀")
        let java = [b'a', 0xc0, 0x80, 0xc3, 0xa9, 0xe2, 0x82, 0xac, 0xed, 0xa0, 0xbd, 0xed, 0xb8, 0x80];
        assert_eq!(encode("a\0é€😀"), java);
        assert_eq!(decode(&java).as_deref(), Some("a\0é€😀"));
        assert_eq!(decode(&[0xed, 0xa0]), None);
    }

    #[test]
    fn replaces_only_the_string() {
        use std::io::Write;
        let data = |name: &str| {
            let level = Value::Compound(BTreeMap::from([("LevelName".into(), Value::String(name.into())), ("A".into(), Value::List(vec![])), ("Z".into(), Value::Long(5))]));
            write_compound("", &Value::Compound(BTreeMap::from([("Data".into(), level), ("LevelName".into(), Value::String("other".into()))])))
        };
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(&data("old")).unwrap();
        let gz = gz.finish().unwrap();
        let new = replace_string_gzip(&gz, &["Data", "LevelName"], "new 😀").unwrap().unwrap();
        assert_eq!(gunzip(&new).unwrap(), data("new 😀"));
        for missing in [&["Data"][..], &["Data", "Z"], &["Data", "Nothing"], &["LevelName", "x"]] {
            assert_eq!(replace_string_gzip(&gz, missing, "x").unwrap(), None);
        }
    }

    #[test]
    fn malformed_files_are_errors() {
        // A list of 1 element without a type, and lists in lists without end.
        assert!(read_compound(&[10, 0, 0, 9, 0, 0, 0, 0, 0, 0, 1, 0]).is_err());
        let mut deep = vec![10, 0, 0, 9, 0, 0];
        deep.extend([9, 0, 0, 0, 1].repeat(100_000));
        assert!(matches!(read_compound(&deep), Err(NbtError::Depth)));
    }

    #[test]
    fn roundtrip() {
        let bytes = write_compound("", &example());
        let (name, root) = read_compound(&bytes).unwrap();
        assert_eq!(name, "");
        assert_eq!(root, example());
    }

    #[test]
    fn wire_format_starts_like_java_nbt() {
        // Root: 0x0A (TAG_Compound), u16 name length, then "servers"…
        let bytes = write_compound("", &example());
        assert_eq!(bytes[0], 0x0A);
        assert_eq!(u16::from_be_bytes([bytes[1], bytes[2]]), 0);
        // "servers": 0x09 (TAG_List) + name + 0x0A (element compound)
        assert_eq!(bytes[3], 0x09);
        assert!(bytes[3..].starts_with(&[0x09, 0x00, 0x07, b's', b'e', b'r', b'v', b'e', b'r', b's', 0x0A]));
        // ...compounds end with TAG_End before the root's own TAG_End
        assert_eq!(*bytes.last().unwrap(), 0x00);
    }

    #[test]
    fn rejects_trailing_and_bad_root() {
        let mut bytes = write_compound("", &example());
        bytes.push(0x00);
        assert!(matches!(read_compound(&bytes), Err(NbtError::Trailing)));
        let not_root = [0x08, 0x00, 0x00];
        assert!(matches!(read_compound(&not_root), Err(NbtError::InvalidId(0x08))));
    }

    #[test]
    fn gzip_roundtrip() {
        use std::io::Write;
        let raw = write_compound("", &example());
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(&raw).unwrap();
        let gz = gz.finish().unwrap();
        let (name, root) = read_compound_gzip(&gz).unwrap();
        assert_eq!(name, "");
        assert_eq!(root, example());
    }

    #[test]
    fn empty_list_and_scalars() {
        let mut root = BTreeMap::new();
        root.insert("empty".to_string(), Value::List(Vec::new()));
        root.insert("arr".to_string(), Value::ByteArray(vec![1, 2, 3]));
        root.insert("iarr".to_string(), Value::IntArray(vec![-1, 0, 1]));
        root.insert("larr".to_string(), Value::LongArray(vec![i64::MAX]));
        root.insert("f".to_string(), Value::Float(1.5));
        root.insert("d".to_string(), Value::Double(-0.5));
        root.insert("s".to_string(), Value::Short(-300));
        root.insert("l".to_string(), Value::Long(1 << 40));
        let v = Value::Compound(root);
        assert_eq!(read_compound(&write_compound("", &v)).unwrap().1, v);
    }
}