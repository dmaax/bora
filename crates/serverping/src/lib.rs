//! The status of a Minecraft server, as Prism 12.0.0's servers page shows it:
//! port of `ui/pages/instance/ServerPingTask.cpp`, `McClient.cpp` (Server List
//! Ping) and `McResolver.cpp` (the `_minecraft._tcp` SRV record, then the
//! address).
//!
//! Divergences (D-031): VarInts are encoded correctly (Prism's `writeVarInt`
//! masks with `~0x7F`, so it sends protocol 640 instead of the 763 it means),
//! string lengths count UTF-8 bytes, and every step has a time limit.

use std::net::SocketAddr;
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

mod resolve;
pub use resolve::{SrvRecord, resolve, resolve_after_srv, sort_srv};

/// "hardcoded protocol version (763 = 1.20.1)" in `McClient::sendRequest`.
pub const PROTOCOL_VERSION: i32 = 763;

/// For connecting and the whole exchange; Prism has none (D-031).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);

const VARINT_VALUE_MASK: i32 = 0x7F;
const VARINT_CONTINUE: u8 = 0x80;

/// `writeVarInt`, as <https://wiki.vg/Protocol#VarInt_and_VarLong> (which
/// Prism cites) defines it: 7 bits at a time, the sign bit shifted along.
pub fn write_varint(data: &mut Vec<u8>, value: i32) {
    let mut value = value as u32;
    while value & !(VARINT_VALUE_MASK as u32) != 0 {
        data.push((value as u8 & VARINT_VALUE_MASK as u8) | VARINT_CONTINUE);
        value >>= 7;
    }
    data.push(value as u8);
}

/// `readVarInt`: consumes the bytes it reads from the front of `data`.
pub fn read_varint(data: &mut Vec<u8>) -> Result<i32, String> {
    let mut value: i32 = 0;
    let mut position = 0;
    while position < 32 {
        if data.is_empty() {
            return Err("No more bytes to read".into());
        }
        let byte = data.remove(0);
        value |= (i32::from(byte) & VARINT_VALUE_MASK).wrapping_shl(position);
        if byte & VARINT_CONTINUE == 0 {
            break;
        }
        position += 7;
    }
    if position >= 32 {
        return Err("VarInt is too big".into());
    }
    Ok(value)
}

/// `writeString`: the length, then the UTF-8 bytes.
fn write_string(data: &mut Vec<u8>, value: &str) {
    write_varint(data, value.len() as i32);
    data.extend_from_slice(value.as_bytes());
}

/// `writePacketToSocket`: prefixes the packet with its length.
fn packet(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 5);
    write_varint(&mut out, data.len() as i32);
    out.extend_from_slice(data);
    out
}

/// `McClient::sendRequest`: the handshake (next state: status), then the
/// status request. `domain` is what the user typed, `port` the resolved one.
pub fn status_request(domain: &str, port: u16) -> Vec<u8> {
    let mut handshake = Vec::new();
    write_varint(&mut handshake, 0x00); // packet ID
    write_varint(&mut handshake, PROTOCOL_VERSION);
    write_string(&mut handshake, domain);
    handshake.extend_from_slice(&port.to_be_bytes());
    write_varint(&mut handshake, 0x01); // next state
    let mut out = packet(&handshake);
    out.extend(packet(&[0x00])); // status request
    out
}

/// `McClient::readRawResponse`: collects bytes until the response is whole.
#[derive(Debug, Default)]
pub struct ResponseReader {
    resp: Vec<u8>,
    /// The packet length, once read.
    wanted: Option<i32>,
}

impl ResponseReader {
    /// Adds received bytes; the parsed JSON once the packet is complete.
    pub fn feed(&mut self, bytes: &[u8]) -> Option<Result<Value, String>> {
        self.resp.extend_from_slice(bytes);
        // Prism reads the length only once five bytes are there.
        if self.wanted.is_none() && self.resp.len() >= 5 {
            match read_varint(&mut self.resp) {
                Ok(length) => self.wanted = Some(length),
                Err(e) => return Some(Err(e)),
            }
        }
        let wanted = self.wanted?;
        // A longer one is only a warning in Prism.
        (self.resp.len() as i64 >= i64::from(wanted)).then(|| parse_response(std::mem::take(&mut self.resp)))
    }
}

/// `McClient::parseResponse`: packet ID 0, the JSON length (unused), then
/// the JSON, which may be followed by garbage (`Json::parseUntilGarbage`).
pub fn parse_response(mut resp: Vec<u8>) -> Result<Value, String> {
    let id = read_varint(&mut resp)?;
    if id != 0x00 {
        return Err(format!("Packet ID doesn't match expected value (0x00 vs 0x{id:x})"));
    }
    read_varint(&mut resp)?;
    match serde_json::Deserializer::from_slice(&resp).into_iter::<Value>().next() {
        Some(Ok(doc)) => Ok(doc),
        Some(Err(e)) => Err(e.to_string()),
        None => Err("illegal value".into()),
    }
}

fn socket_error(e: &std::io::Error) -> String {
    use std::io::ErrorKind;
    // Qt's `QAbstractSocket::errorString` for the common ones.
    let text = match e.kind() {
        ErrorKind::ConnectionRefused => "Connection refused".to_owned(),
        ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset => "The remote host closed the connection".to_owned(),
        _ => e.to_string(),
    };
    format!("Socket disconnected: {text}")
}

/// `McClient::getStatusData`: the status JSON of the server at `addr`.
pub async fn query(domain: &str, addr: SocketAddr, timeout: Duration) -> Result<Value, String> {
    let exchange = async {
        let mut socket = tokio::net::TcpStream::connect(addr).await.map_err(|e| socket_error(&e))?;
        socket.write_all(&status_request(domain, addr.port())).await.map_err(|e| socket_error(&e))?;
        socket.flush().await.map_err(|e| socket_error(&e))?;
        let mut reader = ResponseReader::default();
        let mut buf = vec![0; 16 * 1024];
        loop {
            let n = socket.read(&mut buf).await.map_err(|e| socket_error(&e))?;
            if n == 0 {
                return Err(socket_error(&std::io::ErrorKind::UnexpectedEof.into()));
            }
            if let Some(result) = reader.feed(&buf[..n]) {
                return result;
            }
        }
    };
    tokio::time::timeout(timeout, exchange)
        .await
        .unwrap_or_else(|_| Err(format!("Socket disconnected: no answer within {} seconds", timeout.as_secs_f32())))
}

/// `getOnlinePlayers` in `ServerPingTask.cpp`: `players.online` if it is an
/// integral number, else 0.
pub fn online_players(data: &Value) -> i64 {
    match data.get("players").and_then(|p| p.get("online")).and_then(Value::as_f64) {
        Some(v) if v.fract() == 0.0 => v as i32 as i64,
        _ => 0,
    }
}

/// What a status response says. Prism shows only `online`; the rest is
/// parsed for display (D-031).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Status {
    pub online: i64,
    pub max: Option<i64>,
    /// `version.name`, e.g. "Paper 1.21.4".
    pub version: Option<String>,
    /// The `description` as plain text, without formatting codes.
    pub motd: String,
    /// PNG bytes of the `favicon` data URL.
    pub favicon: Option<Vec<u8>>,
}

/// The text of a chat component (a string, an object with `text`/`extra`,
/// or an array), without `§` formatting codes.
fn chat_text(value: &Value, out: &mut String) {
    match value {
        Value::String(s) => out.push_str(s),
        Value::Array(parts) => parts.iter().for_each(|p| chat_text(p, out)),
        Value::Object(o) => {
            if let Some(text) = o.get("text") {
                chat_text(text, out);
            }
            if let Some(Value::Array(extra)) = o.get("extra") {
                extra.iter().for_each(|p| chat_text(p, out));
            }
        }
        _ => {}
    }
}

fn strip_codes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '§' {
            chars.next();
        } else {
            out.push(c);
        }
    }
    out
}

impl Status {
    pub fn from_json(data: &Value) -> Status {
        let mut motd = String::new();
        if let Some(d) = data.get("description") {
            chat_text(d, &mut motd);
        }
        let favicon = data.get("favicon").and_then(Value::as_str).and_then(|f| {
            use base64::Engine;
            let b64 = f.strip_prefix("data:image/png;base64,")?;
            base64::engine::general_purpose::STANDARD.decode(b64.replace(['\r', '\n'], "")).ok()
        });
        Status {
            online: online_players(data),
            max: data.get("players").and_then(|p| p.get("max")).and_then(Value::as_i64),
            version: data.get("version").and_then(|v| v.get("name")).and_then(Value::as_str).map(strip_codes),
            motd: strip_codes(&motd),
            favicon,
        }
    }
}

/// `ServerPingTask::executeTask`: resolves `domain:port`, then asks the server.
pub async fn ping(domain: &str, port: u16, timeout: Duration) -> Result<Status, String> {
    let addr = resolve(domain, port).await?;
    let data = query(domain, addr, timeout).await?;
    Ok(Status::from_json(&data))
}

#[cfg(test)]
mod tests;
