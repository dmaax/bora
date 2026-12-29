//! Uploading logs to a paste service: port of `net/PasteUpload.cpp`,
//! `logs/AnonymizeLog.cpp` and the upload part of `ui/GuiUtil.cpp`
//! (`uploadPaste`, `truncateLogForMclogs`), with the settings `PastebinType`
//! and `PastebinCustomAPIBase` (`Application.cpp`, `ui/pages/global/APIPage.cpp`).

use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use bora_net::{Download, DownloadOutcome, NetJob, Sink};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

/// `PasteUpload::TypeValue`, numbered as `PastebinType` stores it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteType {
    /// 0x0.st
    NullPointer = 0,
    /// hastebin.com
    Hastebin = 1,
    /// paste.gg
    PasteGG = 2,
    /// mclo.gs, the default
    Mclogs = 3,
}

/// The services in the order of the combo box of `APIPage`.
pub const CHOICES: [PasteType; 4] = [PasteType::Mclogs, PasteType::NullPointer, PasteType::PasteGG, PasteType::Hastebin];

impl PasteType {
    /// `Type(int)`; invalid values are `None` (and reset to the default by `Application`).
    pub fn from_int(v: i64) -> Option<PasteType> {
        [PasteType::NullPointer, PasteType::Hastebin, PasteType::PasteGG, PasteType::Mclogs].into_iter().find(|t| *t as i64 == v)
    }

    /// `Type::mapping`
    pub fn name(self) -> &'static str {
        match self {
            PasteType::NullPointer => "0x0.st",
            PasteType::Hastebin => "hastebin",
            PasteType::PasteGG => "paste.gg",
            PasteType::Mclogs => "mclo.gs",
        }
    }

    /// `g_PasteTypes`
    pub fn default_base(self) -> &'static str {
        match self {
            PasteType::NullPointer => "https://0x0.st",
            PasteType::Hastebin => "https://hst.sh",
            PasteType::PasteGG => "https://paste.gg",
            PasteType::Mclogs => "https://api.mclo.gs",
        }
    }

    fn endpoint_path(self) -> &'static str {
        match self {
            PasteType::NullPointer => "",
            PasteType::Hastebin => "/documents",
            PasteType::PasteGG => "/api/v1/pastes",
            PasteType::Mclogs => "/1/log",
        }
    }
}

/// `anonymizeRules`: (case-insensitive prefix, the character that ends the
/// hidden part, replacement, whether the match may not follow the text `\w`).
///
/// The rules for Linux and macOS have the lookbehind `(?<!\\w)`, which is the
/// two characters `\w` rather than a word character; it is ported as written.
const RULES: [(&str, u8, &str, bool); 7] = [
    ("C:\\Users\\", b'\\', "C:\\Users\\********\\", false),
    ("C:/Users/", b'/', "C:/Users/********/", false),
    ("/home/", b'/', "/home/********/", true),
    ("/Users/", b'/', "/Users/********/", true),
    ("(Session ID is ", b')', "(Session ID is <SESSION_TOKEN>)", false),
    ("new refresh token: \"", b'"', "new refresh token: \"<TOKEN>\"", false),
    ("\"device_code\" :  \"", b'"', "\"device_code\" :  \"<DEVICE_CODE>\"", false),
];

/// One rule as `QString::replace(QRegularExpression, …)` applies
/// `prefix[^end]+end`: every non-overlapping match, leftmost first.
fn replace_rule(text: &str, prefix: &str, end: u8, with: &str, guarded: bool) -> String {
    let bytes = text.as_bytes();
    let prefix = prefix.as_bytes();
    let mut out = String::with_capacity(text.len());
    let (mut copied, mut at) = (0, 0);
    while at + prefix.len() <= bytes.len() {
        let starts = bytes[at..at + prefix.len()].eq_ignore_ascii_case(prefix);
        let behind = guarded && at >= 2 && bytes[at - 2..at].eq_ignore_ascii_case(b"\\w");
        if starts && !behind {
            let hidden = at + prefix.len();
            let stop = bytes[hidden..].iter().position(|b| *b == end).map(|n| hidden + n);
            if let Some(stop) = stop.filter(|s| *s > hidden) {
                // Only ASCII is matched, so these are character boundaries.
                out.push_str(&text[copied..at]);
                out.push_str(with);
                copied = stop + 1;
                at = stop + 1;
                continue;
            }
        }
        at += 1;
    }
    out.push_str(&text[copied..]);
    out
}

/// `anonymizeLog`: user folders and session secrets are hidden.
pub fn anonymize(log: &str) -> String {
    RULES.iter().fold(log.to_owned(), |text, (prefix, end, with, guarded)| replace_rule(&text, prefix, *end, with, *guarded))
}

/// `g_MaxMclogsLines`, `g_InitialMclogsLines`, `g_FinalMclogsLines`
pub const MAX_MCLOGS_LINES: usize = 25_000;
const INITIAL_MCLOGS_LINES: usize = 10_000;
const FINAL_MCLOGS_LINES: usize = 14_900;

/// `truncateLogForMclogs`: the first 10000 and the last 14901 lines.
pub fn truncate_for_mclogs(log: &str) -> String {
    let lines: Vec<&str> = log.split('\n').collect();
    if lines.len() <= MAX_MCLOGS_LINES {
        return log.to_owned();
    }
    let mut out = lines[..INITIAL_MCLOGS_LINES].join("\n");
    out += "\n\n\n\n\n\n\n\n\n\n\
            ------------------------------------------------------------\n\
            ----------------------- Log truncated ----------------------\n\
            ------------------------------------------------------------\n\
            ----- Middle portion omitted to fit mclo.gs size limits ----\n\
            ------------------------------------------------------------\n\
            \n\n\n\n\n\n\n\n\n\n";
    // `lines.mid(lines.size() - g_FinalMclogsLines - 1)`
    out += &lines[lines.len() - FINAL_MCLOGS_LINES - 1..].join("\n");
    out
}

/// The service the settings choose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    pub kind: PasteType,
    /// `PastebinCustomAPIBase`, or the service's default.
    pub base: String,
}

impl Service {
    /// `uploadPaste`: the host the confirmation names; an error when the base is no URL.
    pub fn host(&self) -> Result<String> {
        let url = url::Url::parse(&self.base).map_err(|_| anyhow!("baseURL is not valid"))?;
        Ok(url.host_str().unwrap_or_default().to_owned())
    }

    /// mclo.gs keeps only its first 25000 lines: `uploadPaste` offers to cut the middle.
    pub fn may_truncate(&self, log: &str) -> bool {
        self.kind == PasteType::Mclogs && log.matches('\n').count() > MAX_MCLOGS_LINES
    }
}

/// The paste service of the settings. As `Application`'s constructor does at
/// start: an old `PastebinURL` other than 0x0.st's is a custom 0x0 server, and
/// an invalid `PastebinType` means the default.
pub fn service(dir: Option<&Path>) -> Result<Service> {
    let global = crate::open_data(dir)?.global;
    let text = |key: &str| global.get(key).map(|v| v.to_qstring());
    let old = text("PastebinURL")?;
    let (kind, base) = if !old.is_empty() && old != "https://0x0.st" {
        (PasteType::NullPointer, old)
    } else {
        match PasteType::from_int(global.get("PastebinType")?.to_int()) {
            Some(kind) => (kind, text("PastebinCustomAPIBase")?),
            None => (PasteType::Mclogs, String::new()),
        }
    };
    let base = if base.is_empty() { kind.default_base().to_owned() } else { base };
    Ok(Service { kind, base })
}

/// What `Type::make` sends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub url: String,
    pub content_type: String,
    pub body: Vec<u8>,
}

/// `QHttpMultiPart`'s boundary: "boundary_.oOo._" and random base64.
fn boundary() -> String {
    let random = bora_config::create_instance_uuid().unwrap_or_default();
    format!("boundary_.oOo._{random}")
}

/// `QUrlQuery::addQueryItem("content", log).toString()`.
///
/// D-038a: every byte but the unreserved ones is percent-encoded, so a `+` in
/// the log stays a `+`; Qt leaves it as it is and mclo.gs reads it as a space.
fn form_value(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// `Type::make`: the anonymised log as the service wants it. `base` is the
/// setting or the default.
pub fn request(service: &Service, log: &str, now: jiff::Timestamp) -> Request {
    let log = anonymize(log);
    let kind = service.kind;
    // "HACK: … the official instance paste.gg doesn't follow that??"
    let url = if kind == PasteType::PasteGG && service.base == kind.default_base() {
        "https://api.paste.gg/v1/pastes".to_owned()
    } else {
        format!("{}{}", service.base, kind.endpoint_path())
    };
    let (content_type, body) = match kind {
        PasteType::NullPointer => {
            let boundary = boundary();
            let mut body = format!("--{boundary}\r\nContent-Type: text/plain\r\nContent-Disposition: form-data; name=\"file\"; filename=\"log.txt\"\r\n\r\n").into_bytes();
            body.extend_from_slice(log.as_bytes());
            body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
            (format!("multipart/form-data; boundary=\"{boundary}\""), body)
        }
        PasteType::Hastebin => ("text/plain".to_owned(), log.into_bytes()),
        PasteType::Mclogs => ("application/x-www-form-urlencoded".to_owned(), format!("content={}", form_value(&log)).into_bytes()),
        PasteType::PasteGG => {
            // `QDateTime::currentDateTimeUtc().addDays(100).toString(Qt::ISODate)`
            let expires = now.checked_add(jiff::SignedDuration::from_hours(24 * 100)).unwrap_or(now).strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
            let doc = json!({
                "expires": expires,
                "files": [{ "name": "log.txt", "content": { "format": "text", "value": log } }],
            });
            ("application/json".to_owned(), bora_qtjson::to_indented(&doc).into_bytes())
        }
    };
    Request { url, content_type, body }
}

/// The `parseFunc` of `Type::make`: the link to the paste.
pub fn parse_response(service: &Service, url: &str, response: &[u8]) -> Result<String> {
    let kind = service.kind;
    if kind == PasteType::NullPointer {
        return Ok(String::from_utf8_lossy(response).trim().to_owned());
    }
    let server = match kind {
        PasteType::Hastebin => "hastebin",
        PasteType::Mclogs => "mclogs",
        _ => "pasteGG",
    };
    let doc: Value = serde_json::from_slice(response)
        .map_err(|e| anyhow!("Failed to parse response from {server} server: expected JSON but got an invalid response. Error: {e}"))?;
    let text = |key: &str| doc.get(key).and_then(Value::as_str);
    let malformed = || anyhow!("Error: {url} returned a malformed response body");
    match kind {
        PasteType::Hastebin => Ok(format!("{}/{}", service.base, text("key").ok_or_else(malformed)?)),
        PasteType::Mclogs => match doc.get("success").and_then(Value::as_bool) {
            Some(true) => Ok(text("url").unwrap_or_default().to_owned()),
            Some(false) => bail!("Error: {url} returned an error: {}", text("error").unwrap_or_default()),
            None => Err(malformed()),
        },
        _ => match text("status") {
            Some("success") => Ok(format!("{}/p/anonymous/{}", service.base, doc.pointer("/result/id").and_then(Value::as_str).unwrap_or_default())),
            Some(_) => bail!("Error: {url} returned an error code: {}\nError message: {}", text("error").unwrap_or_default(), text("message").unwrap_or("none")),
            None => Err(malformed()),
        },
    }
}

/// `uploadPaste` once the user agreed: uploads `log` (cut for mclo.gs when
/// `truncate`) and returns the link.
pub async fn upload(dir: Option<&Path>, log: &str, truncate: bool) -> Result<String> {
    let data = crate::open_data(dir)?;
    let service = service(dir)?;
    service.host()?;
    let log = if truncate { truncate_for_mclogs(log) } else { log.to_owned() };
    let request = request(&service, &log, jiff::Timestamp::now());
    let client = bora_net::job::build_client(&crate::proxy_from(&data.global)).map_err(|e| anyhow!("{e}"))?;
    let job = Arc::new(NetJob::new(client, crate::job_config(&data.global)?, None));
    let mut d = Download::new(request.url.clone(), Sink::Memory);
    d.body = Some(request.body);
    d.headers.push(("Content-Type".into(), request.content_type));
    let response = match job.run(vec![d], None, CancellationToken::new()).await.remove(0).context("Failed to upload logs!")? {
        DownloadOutcome::Memory(bytes) => bytes,
        _ => bail!("Failed to upload logs!"),
    };
    let link = parse_response(&service, &request.url, &response)?;
    if link.is_empty() {
        bail!("The upload link is empty");
    }
    Ok(link)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    #[test]
    fn private_information_is_hidden() {
        let log = "Java is C:\\Users\\Alice\\java.exe and c:/users/Bob/x and /home/carol/.minecraft and /Users/dave/Library\n\
                   (Session ID is token:abc:def) new refresh token: \"secret\" \"device_code\" :  \"XYZ\"\n\
                   kept: /home/ alone, \\w/home/erin/ after the text \\w, /home/frank/";
        assert_eq!(
            anonymize(log),
            "Java is C:\\Users\\********\\java.exe and C:/Users/********/x and /home/********/.minecraft and /Users/********/Library\n\
             (Session ID is <SESSION_TOKEN>) new refresh token: \"<TOKEN>\" \"device_code\" :  \"<DEVICE_CODE>\"\n\
             kept: /home/********/home/erin/ after the text \\w, /home/********/"
        );
        // `[^/]+` may span lines, and needs one character.
        assert_eq!(anonymize("/home//x/home/a\nb/c"), "/home//x/home/********/c");
        assert_eq!(anonymize("über /HOME/zoë/ ok"), "über /home/********/ ok");
        assert_eq!(anonymize("x\\w/home/erin/ \\W/Users/erin/"), "x\\w/home/erin/ \\W/Users/erin/");
    }

    #[test]
    fn long_logs_are_cut_for_mclogs() {
        let log: String = (0..30_000).map(|i| format!("{i}\n")).collect();
        let service = Service { kind: PasteType::Mclogs, base: String::new() };
        assert!(service.may_truncate(&log));
        assert!(!Service { kind: PasteType::Hastebin, ..service.clone() }.may_truncate(&log));
        let cut = truncate_for_mclogs(&log);
        let lines: Vec<&str> = cut.split('\n').collect();
        assert_eq!((lines[0], lines[9_999], lines[10_000]), ("0", "9999", ""));
        assert!(cut.contains("\n----- Middle portion omitted to fit mclo.gs size limits ----\n"));
        // 30001 parts (the last one empty): the last 14901 of them.
        assert_eq!(lines[lines.len() - 14_901], "15100");
        // 9999 + 25 + 14900 line breaks.
        assert_eq!(lines.len(), 24_925);
        assert_eq!(truncate_for_mclogs("a\nb"), "a\nb");
    }

    fn data(config: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("prismlauncher.cfg"), format!("[General]\nConfigVersion=1.3\nNetworkRetryLimit=0\n{config}")).unwrap();
        dir
    }

    #[test]
    fn the_settings_choose_the_service() {
        let service = |config: &str| super::service(Some(data(config).path())).unwrap();
        assert_eq!(service(""), Service { kind: PasteType::Mclogs, base: "https://api.mclo.gs".into() });
        assert_eq!(service("PastebinType=2\n").base, "https://paste.gg");
        assert_eq!(service("PastebinType=1\nPastebinCustomAPIBase=https://h.example\n"), Service { kind: PasteType::Hastebin, base: "https://h.example".into() });
        assert_eq!(service("PastebinType=9\nPastebinCustomAPIBase=https://x.example\n").kind, PasteType::Mclogs);
        assert_eq!(service("PastebinType=9\nPastebinCustomAPIBase=https://x.example\n").base, "https://api.mclo.gs");
        assert_eq!(service("PastebinURL=https://my.paste\n"), Service { kind: PasteType::NullPointer, base: "https://my.paste".into() });
        assert_eq!(service("PastebinURL=https://0x0.st\n").kind, PasteType::Mclogs);
        assert_eq!(service("").host().unwrap(), "api.mclo.gs");
        assert!(Service { kind: PasteType::Mclogs, base: "not a url".into() }.host().is_err());
    }

    struct Seen {
        path: String,
        content_type: String,
        body: Vec<u8>,
    }

    /// Answers every POST with `reply`; returns the base URL and what was sent.
    async fn server(reply: &'static str) -> (String, Arc<Mutex<Vec<Seen>>>) {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let log = Arc::new(Mutex::new(Vec::new()));
        let seen = log.clone();
        tokio::spawn(async move {
            loop {
                let (socket, _) = listener.accept().await.unwrap();
                let mut socket = tokio::io::BufReader::new(socket);
                let mut line = String::new();
                socket.read_line(&mut line).await.unwrap();
                let path = line.split(' ').nth(1).unwrap_or_default().to_owned();
                assert!(line.starts_with("POST "), "{line}");
                let (mut header, mut length, mut content_type) = (String::new(), 0, Vec::new());
                while socket.read_line(&mut header).await.unwrap() > 2 {
                    let lower = header.to_lowercase();
                    if let Some(n) = lower.strip_prefix("content-length:") {
                        length = n.trim().parse().unwrap();
                    }
                    if lower.starts_with("content-type:") {
                        content_type.push(header["content-type:".len()..].trim().to_owned());
                    }
                    header.clear();
                }
                let mut body = vec![0; length];
                socket.read_exact(&mut body).await.unwrap();
                assert_eq!(content_type.len(), 1, "one Content-Type: {content_type:?}");
                seen.lock().unwrap().push(Seen { path, content_type: content_type.remove(0), body });
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", reply.len());
                let _ = socket.write_all(format!("{head}{reply}").as_bytes()).await;
            }
        });
        (base, log)
    }

    const LOG: &str = "[12:00:00] [main/INFO]: Hello from /home/alice/.minecraft & 1+1=2\n";

    async fn upload_to(kind: PasteType, reply: &'static str) -> (Result<String>, Seen, String) {
        let (base, seen) = server(reply).await;
        let dir = data(&format!("PastebinType={}\nPastebinCustomAPIBase={base}\n", kind as i64));
        let link = upload(Some(dir.path()), LOG, false).await;
        let one = seen.lock().unwrap().pop().unwrap();
        (link, one, base)
    }

    #[tokio::test]
    async fn mclogs() {
        let (link, seen, _) = upload_to(PasteType::Mclogs, r#"{"success":true,"id":"abc","url":"https://mclo.gs/abc","raw":"https://api.mclo.gs/1/raw/abc"}"#).await;
        assert_eq!(link.unwrap(), "https://mclo.gs/abc");
        assert_eq!((seen.path.as_str(), seen.content_type.as_str()), ("/1/log", "application/x-www-form-urlencoded"));
        let body = String::from_utf8(seen.body).unwrap();
        assert_eq!(body, "content=%5B12%3A00%3A00%5D%20%5Bmain%2FINFO%5D%3A%20Hello%20from%20%2Fhome%2F%2A%2A%2A%2A%2A%2A%2A%2A%2F.minecraft%20%26%201%2B1%3D2%0A");
        let (failed, ..) = upload_to(PasteType::Mclogs, r#"{"success":false,"error":"Required POST argument 'content' is empty."}"#).await;
        let e = format!("{:#}", failed.unwrap_err());
        assert!(e.starts_with("Error: http://") && e.ends_with("/1/log returned an error: Required POST argument 'content' is empty."), "{e}");
        let (bad, ..) = upload_to(PasteType::Mclogs, "<html>").await;
        assert!(format!("{:#}", bad.unwrap_err()).starts_with("Failed to parse response from mclogs server: expected JSON but got an invalid response."));
    }

    #[tokio::test]
    async fn null_pointer() {
        let (link, seen, _) = upload_to(PasteType::NullPointer, "https://0x0.st/abc.txt\n").await;
        assert_eq!(link.unwrap(), "https://0x0.st/abc.txt");
        assert_eq!(seen.path, "/");
        let boundary = seen.content_type.strip_prefix("multipart/form-data; boundary=\"").and_then(|b| b.strip_suffix('"')).unwrap().to_owned();
        assert!(boundary.starts_with("boundary_.oOo._"));
        let expected = format!(
            "--{boundary}\r\nContent-Type: text/plain\r\nContent-Disposition: form-data; name=\"file\"; filename=\"log.txt\"\r\n\r\n{}\r\n--{boundary}--\r\n",
            anonymize(LOG)
        );
        assert_eq!(String::from_utf8(seen.body).unwrap(), expected);
        let (empty, ..) = upload_to(PasteType::NullPointer, "  \n").await;
        assert_eq!(format!("{:#}", empty.unwrap_err()), "The upload link is empty");
    }

    #[tokio::test]
    async fn hastebin() {
        let (link, seen, base) = upload_to(PasteType::Hastebin, r#"{"key":"ofocudaxim"}"#).await;
        assert_eq!(link.unwrap(), format!("{base}/ofocudaxim"));
        assert_eq!((seen.path.as_str(), seen.content_type.as_str()), ("/documents", "text/plain"));
        assert_eq!(seen.body, anonymize(LOG).into_bytes());
        let (bad, ..) = upload_to(PasteType::Hastebin, r#"{"message":"Document exceeds maximum length."}"#).await;
        assert!(format!("{:#}", bad.unwrap_err()).ends_with("/documents returned a malformed response body"));
    }

    #[tokio::test]
    async fn paste_gg() {
        let (link, seen, base) = upload_to(PasteType::PasteGG, r#"{"status":"success","result":{"id":"9b1b2e5f","name":null,"files":[]}}"#).await;
        assert_eq!(link.unwrap(), format!("{base}/p/anonymous/9b1b2e5f"));
        assert_eq!((seen.path.as_str(), seen.content_type.as_str()), ("/api/v1/pastes", "application/json"));
        let body: Value = serde_json::from_slice(&seen.body).unwrap();
        assert_eq!(body["files"], json!([{ "name": "log.txt", "content": { "format": "text", "value": anonymize(LOG) } }]));
        let expires: jiff::Timestamp = body["expires"].as_str().unwrap().parse().unwrap();
        let days = (expires.as_second() - jiff::Timestamp::now().as_second()) as f64 / 86_400.0;
        assert!((99.9..=100.0).contains(&days), "{days}");
        // `QJsonDocument::toJson`: indented, keys in order.
        assert!(String::from_utf8(seen.body).unwrap().starts_with("{\n    \"expires\": \""));
        let (failed, ..) = upload_to(PasteType::PasteGG, r#"{"status":"error","error":"bad_request"}"#).await;
        assert!(format!("{:#}", failed.unwrap_err()).ends_with("/api/v1/pastes returned an error code: bad_request\nError message: none"));
    }

    #[test]
    fn paste_gg_has_its_own_api_host() {
        let service = Service { kind: PasteType::PasteGG, base: PasteType::PasteGG.default_base().into() };
        assert_eq!(request(&service, "x", jiff::Timestamp::UNIX_EPOCH).url, "https://api.paste.gg/v1/pastes");
        let link = parse_response(&service, "https://api.paste.gg/v1/pastes", br#"{"status":"success","result":{"id":"q"}}"#).unwrap();
        assert_eq!(link, "https://paste.gg/p/anonymous/q");
        let mclogs = Service { kind: PasteType::Mclogs, base: PasteType::Mclogs.default_base().into() };
        assert_eq!(request(&mclogs, "x", jiff::Timestamp::UNIX_EPOCH).url, "https://api.mclo.gs/1/log");
        assert_eq!(request(&service, "x", jiff::Timestamp::UNIX_EPOCH).body, b"{\n    \"expires\": \"1970-04-11T00:00:00Z\",\n    \"files\": [\n        {\n            \"content\": {\n                \"format\": \"text\",\n                \"value\": \"x\"\n            },\n            \"name\": \"log.txt\"\n        }\n    ]\n}\n");
    }
}
