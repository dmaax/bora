//! Port of Prism 12.0.0's `servers.dat` handling (`ServersPage.cpp` +
//! `ServersModel`): the list of multiplayer servers in the instance root.
//!
//! Format (Minecraft client, uncompressed NBT):
//! `{ "" => { "servers": [ { "name", "ip", "icon"?, "acceptTextures"? } ] } }`
//!
//! Field semantics from the C++ `Server` struct:
//! * `name` — the display name, **trimmed** on save;
//! * `ip` — the address, trimmed on save;
//! * `icon` — PNG bytes, base64 in NBT, only written when non-empty;
//! * `acceptTextures` — ASK(0, absent)/ALWAYS(1)/NEVER(2 → byte `0`),
//!   only written when != ASK.

use std::collections::BTreeMap;
use std::path::Path;

use bora_nbt::{read_compound, write_compound, Value};

pub const FILE_NAME: &str = "servers.dat";

/// `Server::AcceptsTextures`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AcceptsTextures {
    #[default]
    Ask,
    Always,
    Never,
}

/// The C++ `Server` struct.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Server {
    pub name: String,
    pub address: String,
    pub accepts_textures: AcceptsTextures,
    /// PNG bytes (base64 in NBT; empty = absent).
    pub icon: Vec<u8>,
    /// What else Minecraft stores, such as `hidden`. Prism loses it.
    pub other: BTreeMap<String, Value>,
}

impl Server {
    pub fn new(name: impl Into<String>, address: impl Into<String>) -> Self {
        Server { name: name.into(), address: address.into(), ..Default::default() }
    }

    /// Minecraft keeps direct connections in the list, but does not show them.
    pub fn hidden(&self) -> bool {
        self.other.get("hidden").and_then(Value::as_byte).is_some_and(|b| b != 0)
    }

    /// `Server(nbt::tag_compound&)`.
    fn from_compound(c: &BTreeMap<String, Value>) -> Server {
        let mut out = Server {
            name: c.get("name").and_then(Value::as_str).unwrap_or_default().to_owned(),
            address: c.get("ip").and_then(Value::as_str).unwrap_or_default().to_owned(),
            other: c.clone(),
            ..Default::default()
        };
        for known in ["name", "ip", "icon", "acceptTextures"] {
            out.other.remove(known);
        }
        if let Some(icon) = c.get("icon").and_then(Value::as_str) {
            use base64::Engine;
            out.icon = base64::engine::general_purpose::STANDARD.decode(icon.replace(['\r', '\n'], "")).unwrap_or_default();
        }
        if let Some(b) = c.get("acceptTextures").and_then(Value::as_byte) {
            out.accepts_textures = if b != 0 { AcceptsTextures::Always } else { AcceptsTextures::Never };
        }
        out
    }

    /// `Server::serialize`.
    fn to_compound(&self) -> BTreeMap<String, Value> {
        let mut c = self.other.clone();
        c.insert("name".to_string(), Value::String(self.name.trim().to_owned()));
        c.insert("ip".to_string(), Value::String(self.address.trim().to_owned()));
        if !self.icon.is_empty() {
            use base64::Engine;
            c.insert(
                "icon".to_string(),
                Value::String(base64::engine::general_purpose::STANDARD.encode(&self.icon)),
            );
        }
        if self.accepts_textures != AcceptsTextures::Ask {
            c.insert("acceptTextures".to_string(), Value::Byte(i8::from(self.accepts_textures == AcceptsTextures::Always)));
        }
        c
    }
}

/// `ServersModel::load` — read `<game_root>/servers.dat`.
pub fn load(path: &Path) -> Result<Vec<Server>, bora_nbt::NbtError> {
    let data = std::fs::read(path).map_err(|_| bora_nbt::NbtError::Eof { at: 0 })?;
    let (_name, root) = read_compound(&data)?;
    let Some(servers) = root.as_compound().and_then(|c| c.get("servers")) else { return Ok(Vec::new()) };
    let Some(list) = servers.as_list() else { return Ok(Vec::new()) };
    Ok(list
        .iter()
        .filter_map(|e| e.as_compound().map(Server::from_compound))
        .collect())
}

/// The content of `servers.dat` (uncompressed).
pub fn to_bytes(servers: &[Server]) -> Vec<u8> {
    let list: Vec<Value> = servers
        .iter()
        .map(|s| Value::Compound(s.to_compound()))
        .collect();
    let mut root = BTreeMap::new();
    root.insert("servers".to_string(), Value::List(list));
    write_compound("", &Value::Compound(root))
}

/// `ServersModel::saveInternal` — write `<game_root>/servers.dat`.
pub fn save(path: &Path, servers: &[Server]) -> std::io::Result<()> {
    std::fs::write(path, to_bytes(servers))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_wire() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(FILE_NAME);
        let servers = vec![
            Server { name: " Hypixel ".into(), address: " mc.hypixel.net ".into(), icon: vec![1, 2, 3], accepts_textures: AcceptsTextures::Always, other: BTreeMap::from([("hidden".into(), Value::Byte(1))]) },
            Server { name: "Local".into(), address: "127.0.0.1:25565".into(), ..Default::default() },
            Server { name: "No Tex".into(), address: "n".into(), accepts_textures: AcceptsTextures::Never, ..Default::default() },
        ];
        save(&path, &servers).unwrap();
        let back = load(&path).unwrap();
        // trims names/addresses like Prism's serialize
        assert_eq!(back[0].name, "Hypixel");
        assert_eq!(back[0].address, "mc.hypixel.net");
        assert_eq!(back[0].icon, vec![1, 2, 3]);
        assert_eq!(back[0].accepts_textures, AcceptsTextures::Always);
        assert!(back[0].hidden() && !back[1].hidden());
        // ASK stays absent
        assert_eq!(back[1].accepts_textures, AcceptsTextures::Ask);
        assert_eq!(back[2].accepts_textures, AcceptsTextures::Never);

        // wire: the bytes match the C++ writer's shape (root "" + servers list)
        let raw = std::fs::read(&path).unwrap();
        assert_eq!(raw[0], 0x0A);
        assert_eq!(u16::from_be_bytes([raw[1], raw[2]]), 0);
        assert!(raw.starts_with(&[0x0A, 0x00, 0x00, 0x09, 0x00, 0x07, b's', b'e', b'r', b'v', b'e', b'r', b's', 0x0A]));
        assert_eq!(*raw.last().unwrap(), 0x00);
    }

    #[test]
    fn empty_list_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(FILE_NAME);
        save(&path, &[]).unwrap();
        // a list of zero entries: element type TAG_End, length 0
        let raw = std::fs::read(&path).unwrap();
        assert!(raw.starts_with(&[0x0A, 0x00, 0x00, 0x09, 0x00, 0x07, b's', b'e', b'r', b'v', b'e', b'r', b's', 0x00, 0x00, 0x00, 0x00, 0x00]));
        assert!(load(&path).unwrap().is_empty());
    }

    #[test]
    fn empty_file_and_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("nope.dat");
        assert!(load(&missing).is_err());
    }
}