//! `mock-curseforge [FIXTURES] [ADDRESS] [KEY]`: serves the mock CurseForge
//! API (`<address>/v1`) until killed. Defaults: this repository's
//! `tests/fixtures/curseforge`, `127.0.0.1:8484`, `mock-key`.

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let fixtures = args.first().map(std::path::PathBuf::from).unwrap_or_else(bora_mock_curseforge::fixtures);
    let address = args.get(1).cloned().unwrap_or_else(|| "127.0.0.1:8484".into());
    let key = args.get(2).cloned().unwrap_or_else(|| "mock-key".into());
    let listener = tokio::net::TcpListener::bind(&address).await.unwrap_or_else(|e| panic!("{address}: {e}"));
    eprintln!("mock CurseForge API at http://{address}/v1 (key {key}), fixtures {}", fixtures.display());
    let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    bora_mock_curseforge::run(listener, &fixtures, &key, log).await;
}
