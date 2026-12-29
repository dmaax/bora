use super::*;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// Examples from <https://wiki.vg/Protocol#VarInt_and_VarLong>.
const VARINTS: &[(i32, &[u8])] = &[
    (0, &[0x00]),
    (1, &[0x01]),
    (2, &[0x02]),
    (127, &[0x7f]),
    (128, &[0x80, 0x01]),
    (255, &[0xff, 0x01]),
    (25565, &[0xdd, 0xc7, 0x01]),
    (2097151, &[0xff, 0xff, 0x7f]),
    (2147483647, &[0xff, 0xff, 0xff, 0xff, 0x07]),
    (-1, &[0xff, 0xff, 0xff, 0xff, 0x0f]),
    (-2147483648, &[0x80, 0x80, 0x80, 0x80, 0x08]),
];

#[test]
fn varints_like_the_protocol() {
    for (value, bytes) in VARINTS {
        let mut out = Vec::new();
        write_varint(&mut out, *value);
        assert_eq!(out, *bytes, "{value}");
        let mut data = bytes.to_vec();
        data.push(0xAA); // the rest stays
        assert_eq!(read_varint(&mut data), Ok(*value), "{value}");
        assert_eq!(data, [0xAA]);
    }
    assert_eq!(read_varint(&mut Vec::new()), Err("No more bytes to read".into()));
    assert_eq!(read_varint(&mut vec![0x80, 0x80]), Err("No more bytes to read".into()));
    // A sixth byte would be needed.
    assert_eq!(read_varint(&mut vec![0x80, 0x80, 0x80, 0x80, 0x80, 0x01]), Err("VarInt is too big".into()));
}

/// D-031: Prism's `writeVarInt` keeps the high bits (`value & ~0x7F`), so
/// everything above 127 goes out wrong; 763 is sent as 640.
#[test]
fn prism_varint_bug_is_not_reproduced() {
    fn prism_write_varint(data: &mut Vec<u8>, mut value: i32) {
        while value & !0x7F != 0 {
            data.push(((value & !0x7F) | 0x80) as u8);
            value >>= 7;
        }
        data.push(value as u8);
    }
    let mut prism = Vec::new();
    prism_write_varint(&mut prism, 763);
    assert_eq!(prism, [0x80, 0x05]);
    assert_eq!(read_varint(&mut prism), Ok(640));

    let mut ours = Vec::new();
    write_varint(&mut ours, PROTOCOL_VERSION);
    assert_eq!(ours, [0xfb, 0x05]);
    // Below 128 both agree, so short packets are the same on the wire.
    for v in [0, 1, 0x7f] {
        let (mut a, mut b) = (Vec::new(), Vec::new());
        prism_write_varint(&mut a, v);
        write_varint(&mut b, v);
        assert_eq!(a, b);
    }
}

#[test]
fn request_bytes() {
    let expected: &[u8] = &[
        // handshake: length 16, id 0, protocol 763, "localhost", 25565, next state 1
        16, 0x00, 0xfb, 0x05, 9, b'l', b'o', b'c', b'a', b'l', b'h', b'o', b's', b't', 0x63, 0xdd, 0x01,
        // status request: length 1, id 0
        1, 0x00,
    ];
    assert_eq!(status_request("localhost", 25565), expected);
    // The length is in UTF-8 bytes (D-031).
    let idn = status_request("bücher.example", 1);
    assert_eq!(idn[4], "bücher.example".len() as u8);
}

/// A status response packet with `json` as its payload.
fn response(json: &str) -> Vec<u8> {
    let mut payload = Vec::new();
    write_varint(&mut payload, 0x00);
    write_varint(&mut payload, json.len() as i32);
    payload.extend_from_slice(json.as_bytes());
    let mut out = Vec::new();
    write_varint(&mut out, payload.len() as i32);
    out.extend(payload);
    out
}

#[test]
fn reader_waits_for_the_whole_packet() {
    let bytes = response(r#"{"players":{"max":20,"online":3}}"#);
    let mut reader = ResponseReader::default();
    for b in &bytes[..bytes.len() - 1] {
        assert!(reader.feed(&[*b]).is_none());
    }
    let json = reader.feed(&bytes[bytes.len() - 1..]).unwrap().unwrap();
    assert_eq!(online_players(&json), 3);

    // Fewer than five bytes in all: Prism never reads the length.
    let mut reader = ResponseReader::default();
    assert!(reader.feed(&[3, 0, 1, b'1']).is_none());

    // Garbage after the JSON is dropped (`parseUntilGarbage`).
    let mut bytes = response(r#"{"players":{"online":7}}"#);
    bytes.extend_from_slice(b"\x00garbage");
    assert_eq!(online_players(&ResponseReader::default().feed(&bytes).unwrap().unwrap()), 7);
}

#[test]
fn bad_responses() {
    let mut bytes = response("{}");
    bytes[1] = 0x01;
    assert_eq!(ResponseReader::default().feed(&bytes).unwrap(), Err("Packet ID doesn't match expected value (0x00 vs 0x1)".into()));
    let bytes = response("{\"players\":");
    assert!(ResponseReader::default().feed(&bytes).unwrap().is_err());
    let bytes = [0xff, 0xff, 0xff, 0xff, 0xff, 0xff];
    assert_eq!(ResponseReader::default().feed(&bytes).unwrap(), Err("VarInt is too big".into()));
}

#[test]
fn online_players_like_prism() {
    let v = |s: &str| serde_json::from_str::<Value>(s).unwrap();
    assert_eq!(online_players(&v(r#"{"players":{"online":12}}"#)), 12);
    assert_eq!(online_players(&v(r#"{"players":{"online":12.0}}"#)), 12);
    // Not an integer, missing, or not an object: 0, and still a success.
    assert_eq!(online_players(&v(r#"{"players":{"online":1.5}}"#)), 0);
    assert_eq!(online_players(&v(r#"{"players":{"online":"12"}}"#)), 0);
    assert_eq!(online_players(&v(r#"{"players":{}}"#)), 0);
    assert_eq!(online_players(&v(r#"{}"#)), 0);
    assert_eq!(online_players(&v(r#"[]"#)), 0);
}

#[test]
fn status_fields() {
    let json = serde_json::json!({
        "version": {"name": "§aPaper 1.21.4", "protocol": 769},
        "players": {"max": 100, "online": 5},
        "description": {"text": "", "extra": [{"text": "§6A "}, "B", {"text": "C", "extra": [{"text": "!"}]}]},
        "favicon": "data:image/png;base64,iVBORw0KGgo=",
    });
    let status = Status::from_json(&json);
    assert_eq!(status.online, 5);
    assert_eq!(status.max, Some(100));
    assert_eq!(status.version.as_deref(), Some("Paper 1.21.4"));
    assert_eq!(status.motd, "A BC!");
    assert_eq!(status.favicon.as_deref(), Some(&b"\x89PNG\r\n\x1a\n"[..]));
    assert_eq!(Status::from_json(&serde_json::json!({"description": "plain"})).motd, "plain");
}

/// What a vanilla 1.21.4 server (offline mode, Docker, local) answered to
/// `status_request`, byte for byte: see `fixtures/README`.
#[test]
fn captured_vanilla_response() {
    let bytes = include_bytes!("../fixtures/vanilla-1.21.4-status.bin");
    let mut reader = ResponseReader::default();
    let json = bytes.chunks(7).find_map(|c| reader.feed(c)).unwrap().unwrap();
    let status = Status::from_json(&json);
    assert_eq!(status.online, 0);
    assert_eq!(status.max, Some(20));
    assert_eq!(status.version.as_deref(), Some("1.21.4"));
    assert_eq!(json["version"]["protocol"], 769);
    assert_eq!(status.motd, "Bora ping fixture");
    assert!(status.favicon.is_none());
}

/// A server on 127.0.0.1 that checks the request and answers with `answer`,
/// in pieces.
async fn mock(answer: Vec<u8>) -> (u16, tokio::task::JoinHandle<Vec<u8>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let task = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let want = status_request("127.0.0.1", port).len();
        let mut got = vec![0; want];
        socket.read_exact(&mut got).await.unwrap();
        for piece in answer.chunks(3) {
            socket.write_all(piece).await.unwrap();
            socket.flush().await.unwrap();
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        got
    });
    (port, task)
}

#[tokio::test]
async fn pings_a_mock_server() {
    let (port, server) = mock(response(r#"{"version":{"name":"1.21.4","protocol":769},"players":{"max":20,"online":2},"description":"hi"}"#)).await;
    let status = ping("127.0.0.1", port, Duration::from_secs(5)).await.unwrap();
    assert_eq!((status.online, status.max, status.motd.as_str()), (2, Some(20), "hi"));
    assert_eq!(server.await.unwrap(), status_request("127.0.0.1", port));
}

#[tokio::test]
async fn closed_early_and_refused() {
    let (port, _server) = mock(vec![10, 0]).await;
    let e = ping("127.0.0.1", port, Duration::from_secs(5)).await.unwrap_err();
    assert_eq!(e, "Socket disconnected: The remote host closed the connection");

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let e = ping("127.0.0.1", port, Duration::from_secs(5)).await.unwrap_err();
    assert_eq!(e, "Socket disconnected: Connection refused");
}

#[tokio::test]
async fn silent_server_times_out() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let _server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        tokio::time::sleep(Duration::from_secs(30)).await;
        drop(socket);
    });
    let started = std::time::Instant::now();
    let e = ping("127.0.0.1", port, Duration::from_millis(200)).await.unwrap_err();
    assert!(e.contains("no answer within 0.2 seconds"), "{e}");
    assert!(started.elapsed() < Duration::from_secs(5));
}

fn srv(priority: u16, weight: u16, target: &str) -> SrvRecord {
    SrvRecord { priority, weight, port: 25565, target: target.into() }
}

#[test]
fn srv_order_like_qt() {
    // By priority; zero weights first; then the weight decides.
    let mut records = vec![srv(20, 0, "c"), srv(10, 60, "b1"), srv(10, 40, "b2"), srv(10, 0, "a")];
    // Thresholds: 0 picks the first record ("a", weight 0), then 61 of 0..=100
    // passes b1 (60) and stops at b2 (100), then b1 remains.
    let mut draws = vec![0, 61, 0, 0].into_iter();
    let mut asked = Vec::new();
    sort_srv(&mut records, |n| {
        asked.push(n);
        draws.next().unwrap()
    });
    let order: Vec<_> = records.iter().map(|r| r.target.as_str()).collect();
    assert_eq!(order, ["a", "b2", "b1", "c"]);
    assert_eq!(asked, [101, 101, 61, 1]);

    let mut one = vec![srv(1, 1, "x")];
    sort_srv(&mut one, |_| unreachable!());
}

#[tokio::test]
async fn resolution_after_srv() {
    // The first SRV record wins, port included.
    let found = Ok(vec![SrvRecord { priority: 0, weight: 5, port: 25570, target: "127.0.0.1".into() }, srv(1, 0, "127.0.0.9")]);
    assert_eq!(resolve_after_srv("mc.example.invalid", 25565, found).await, Ok("127.0.0.1:25570".parse().unwrap()));
    // No record or a failed lookup: the domain and port as given.
    assert_eq!(resolve_after_srv("127.0.0.2", 25599, Ok(vec![])).await, Ok("127.0.0.2:25599".parse().unwrap()));
    assert_eq!(resolve_after_srv("127.0.0.3", 1, Err("NXDOMAIN".into())).await, Ok("127.0.0.3:1".parse().unwrap()));
    assert_eq!(resolve_after_srv("", 1, Ok(vec![])).await, Err("A record lookup failed".into()));
    // Addresses are not looked up at all.
    assert_eq!(resolve("::1", 7).await, Ok("[::1]:7".parse().unwrap()));
}
