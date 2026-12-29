//! `mock-mcauth` — fake Microsoft / Xbox Live / Minecraft Services endpoints.
//!
//! Used to run the real Prism Launcher (oracle) and our own auth code in tests
//! without real Microsoft credentials (GOAL §9). On start it generates a throwaway
//! CA plus one leaf certificate covering every mocked host, writes the CA PEM to
//! `--ca-out`, and serves HTTPS on `--listen` (default `0.0.0.0:443`). Clients
//! must resolve the mocked hosts to this server (e.g. `docker run --add-host`) and
//! trust the CA. Every request is appended as one JSON line to `--log`.
//!
//! Response shapes follow Prism 12.0.0 `launcher/minecraft/auth/Parsers.cpp` and
//! the `steps/*Step.cpp` request flow.

use std::io::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tokio_rustls::rustls;

const HOSTS: &[&str] = &[
    "login.microsoftonline.com",
    "login.live.com",
    "user.auth.xboxlive.com",
    "xsts.auth.xboxlive.com",
    "api.minecraftservices.com",
    "textures.minecraft.net",
];

struct Config {
    listen: String,
    ca_out: String,
    log: Option<String>,
    profile_id: String,
    profile_name: String,
    owns_minecraft: bool,
    has_profile: bool,
    /// XSTS answers 401 with this `XErr`.
    xerr: Option<i64>,
    /// Device-code polls still answered with `authorization_pending`.
    pending: AtomicUsize,
    /// PNG served for every texture.
    texture: Option<Vec<u8>>,
}

fn parse_args() -> Config {
    let mut c = Config {
        listen: "0.0.0.0:443".into(),
        ca_out: "mock-ca.pem".into(),
        log: None,
        profile_id: "c0ffee00c0ffee00c0ffee00c0ffee00".into(),
        profile_name: "MockPlayer".into(),
        owns_minecraft: true,
        has_profile: true,
        xerr: None,
        pending: AtomicUsize::new(0),
        texture: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut val = || it.next().unwrap_or_else(|| panic!("missing value for {a}"));
        match a.as_str() {
            "--listen" => c.listen = val(),
            "--ca-out" => c.ca_out = val(),
            "--log" => c.log = Some(val()),
            "--profile-id" => c.profile_id = val(),
            "--profile-name" => c.profile_name = val(),
            "--no-ownership" => c.owns_minecraft = false,
            "--no-profile" => c.has_profile = false,
            "--xerr" => c.xerr = Some(val().parse().expect("--xerr number")),
            "--pending" => c.pending = AtomicUsize::new(val().parse().expect("--pending number")),
            "--texture" => c.texture = Some(std::fs::read(val()).expect("read --texture")),
            other => panic!("unknown argument {other}"),
        }
    }
    c
}

fn iso(t: time::OffsetDateTime) -> String {
    t.format(&time::format_description::well_known::Rfc3339).expect("format time")
}

struct Request {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

fn respond(cfg: &Config, host: &str, req: &Request) -> (u16, serde_json::Value) {
    let now = time::OffsetDateTime::now_utc();
    let later = now + time::Duration::days(1);
    let path = req.path.split('?').next().unwrap_or("");
    let xtoken = |token: &str| {
        serde_json::json!({
            "IssueInstant": iso(now),
            "NotAfter": iso(later),
            "Token": token,
            "DisplayClaims": { "xui": [ { "uhs": "mockuhs" } ] }
        })
    };
    let body = String::from_utf8_lossy(&req.body);
    match (req.method.as_str(), host, path) {
        ("POST", "login.microsoftonline.com", "/consumers/oauth2/v2.0/devicecode") => (
            200,
            serde_json::json!({
                "device_code": "mock-device-code",
                "user_code": "MOCKCODE",
                "verification_uri": "https://www.microsoft.com/link",
                "expires_in": 900,
                "interval": 1,
                "message": "mock"
            }),
        ),
        ("POST", "login.microsoftonline.com", "/consumers/oauth2/v2.0/token")
            if body.contains("device_code") && cfg.pending.load(Ordering::SeqCst) > 0 =>
        {
            cfg.pending.fetch_sub(1, Ordering::SeqCst);
            (400, serde_json::json!({ "error": "authorization_pending", "error_description": "mock: not yet" }))
        }
        ("POST", "login.microsoftonline.com", "/consumers/oauth2/v2.0/token") if body.contains("refresh_token=expired") => {
            (400, serde_json::json!({ "error": "invalid_grant", "error_description": "mock: expired" }))
        }
        ("POST", "xsts.auth.xboxlive.com", "/xsts/authorize") if cfg.xerr.is_some() => {
            (401, serde_json::json!({ "Identity": "0", "XErr": cfg.xerr, "Message": "", "Redirect": "" }))
        }
        ("GET", "api.minecraftservices.com", "/minecraft/profile") if !cfg.has_profile => (404, serde_json::json!({ "error": "NOT_FOUND" })),
        ("POST", "login.microsoftonline.com" | "login.live.com", "/consumers/oauth2/v2.0/token") => (
            200,
            serde_json::json!({
                "token_type": "Bearer",
                "scope": "XboxLive.SignIn XboxLive.offline_access",
                "expires_in": 86400,
                "ext_expires_in": 86400,
                "access_token": "mock-msa-access-token",
                "refresh_token": "mock-msa-refresh-token"
            }),
        ),
        ("POST", "user.auth.xboxlive.com", "/user/authenticate") => (200, xtoken("mock-xbl-user-token")),
        ("POST", "xsts.auth.xboxlive.com", "/xsts/authorize") => (200, xtoken("mock-xsts-token")),
        ("POST", "api.minecraftservices.com", "/launcher/login") => (
            200,
            serde_json::json!({
                "username": "00000000-0000-0000-0000-000000000000",
                "roles": [],
                "metadata": {},
                "access_token": "mock-minecraft-access-token",
                "expires_in": 86400,
                "token_type": "Bearer"
            }),
        ),
        ("GET", "api.minecraftservices.com", "/entitlements/license") => {
            let items = if cfg.owns_minecraft {
                serde_json::json!([
                    { "name": "product_minecraft", "signature": "mock" },
                    { "name": "game_minecraft", "signature": "mock" }
                ])
            } else {
                serde_json::json!([])
            };
            (200, serde_json::json!({ "items": items, "signature": "mock", "keyId": "1" }))
        }
        ("GET", "api.minecraftservices.com", "/minecraft/profile") => (
            200,
            serde_json::json!({
                "id": cfg.profile_id,
                "name": cfg.profile_name,
                "skins": [ {
                    "id": "mock-skin",
                    "state": "ACTIVE",
                    // Default Steve skin on Mojang's public texture CDN (see GetSkinStep).
                    "url": "https://textures.minecraft.net/texture/1a4af718455d4aab528e7a61f86fa25e6a369d1768dcb13f7df319a713eb810b",
                    "variant": "CLASSIC"
                } ],
                "capes": []
            }),
        ),
        _ => (404, serde_json::json!({ "error": "not mocked", "path": req.path })),
    }
}

async fn read_request<R: tokio::io::AsyncBufRead + Unpin>(r: &mut R) -> std::io::Result<Option<Request>> {
    let mut line = String::new();
    if r.read_line(&mut line).await? == 0 {
        return Ok(None);
    }
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_owned();
    let path = parts.next().unwrap_or_default().to_owned();
    let mut headers = Vec::new();
    loop {
        let mut h = String::new();
        if r.read_line(&mut h).await? == 0 {
            break;
        }
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            headers.push((k.trim().to_owned(), v.trim().to_owned()));
        }
    }
    let len: usize = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0; len.min(1 << 20)];
    r.read_exact(&mut body).await?;
    Ok(Some(Request { method, path, headers, body }))
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let cfg = Arc::new(parse_args());

    let ca_key = rcgen::KeyPair::generate().expect("ca key");
    let mut ca_params = rcgen::CertificateParams::new(Vec::<String>::new()).expect("ca params");
    ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    ca_params.distinguished_name.push(rcgen::DnType::CommonName, "bora test CA (mock-mcauth)");
    ca_params.key_usages = vec![rcgen::KeyUsagePurpose::KeyCertSign, rcgen::KeyUsagePurpose::CrlSign];
    let ca_cert = ca_params.self_signed(&ca_key).expect("ca cert");
    let issuer = rcgen::Issuer::new(ca_params, ca_key);

    let leaf_key = rcgen::KeyPair::generate().expect("leaf key");
    let mut leaf_params = rcgen::CertificateParams::new(HOSTS.iter().map(|h| h.to_string()).collect::<Vec<_>>()).expect("leaf params");
    leaf_params.distinguished_name.push(rcgen::DnType::CommonName, "mock-mcauth");
    let leaf_cert = leaf_params.signed_by(&leaf_key, &issuer).expect("leaf cert");

    std::fs::write(&cfg.ca_out, ca_cert.pem())?;

    let certs = vec![leaf_cert.der().clone(), ca_cert.der().clone()];
    let key = rustls::pki_types::PrivateKeyDer::try_from(leaf_key.serialize_der()).expect("key der");
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("protocol versions")
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .expect("server config");
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(tls));

    let log = Arc::new(Mutex::new(cfg.log.as_ref().map(|p| {
        std::fs::OpenOptions::new().create(true).append(true).open(p).expect("open log")
    })));

    let listener = TcpListener::bind(&cfg.listen).await?;
    eprintln!("mock-mcauth listening on {} (CA written to {})", listener.local_addr()?, cfg.ca_out);
    loop {
        let (sock, _) = listener.accept().await?;
        let acceptor = acceptor.clone();
        let cfg = cfg.clone();
        let log = log.clone();
        tokio::spawn(async move {
            let Ok(tls) = acceptor.accept(sock).await else { return };
            let sni = tls.get_ref().1.server_name().unwrap_or_default().to_owned();
            let mut stream = BufReader::new(tls);
            while let Ok(Some(req)) = read_request(&mut stream).await {
                let host = req.header("host").map(|h| h.split(':').next().unwrap_or(h).to_owned()).unwrap_or_else(|| sni.clone());
                let (status, body) = respond(&cfg, &host, &req);
                if let Some(f) = log.lock().await.as_mut() {
                    let rec = serde_json::json!({
                        "host": host, "method": req.method, "path": req.path,
                        "headers": req.headers.iter().map(|(k, v)| serde_json::json!([k, v])).collect::<Vec<_>>(),
                        "body": String::from_utf8_lossy(&req.body), "status": status, "response": body,
                    });
                    let _ = writeln!(f, "{rec}");
                }
                let (status, payload) = match &cfg.texture {
                    Some(png) if host == "textures.minecraft.net" => (200, png.clone()),
                    _ => (status, body.to_string().into_bytes()),
                };
                let reason = if status == 200 { "OK" } else { "Error" };
                let head = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n",
                    payload.len()
                );
                let w = stream.get_mut();
                if w.write_all(head.as_bytes()).await.is_err() || w.write_all(&payload).await.is_err() {
                    break;
                }
                let _ = w.flush().await;
            }
        });
    }
}
