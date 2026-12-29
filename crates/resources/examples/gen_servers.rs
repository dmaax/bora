//! Build a servers.dat to feed the real game (e2e validation helper):
//! `cargo run -p bora-resources --example gen_servers -- <out>`
fn main() {
    let out = std::env::args().nth(1).unwrap_or_else(|| "servers.dat".into());
    let servers = vec![
        bora_resources::servers::Server::new("Hypixel", "mc.hypixel.net"),
        bora_resources::servers::Server::new("Local Test", "127.0.0.1:25565"),
    ];
    bora_resources::servers::save(std::path::Path::new(&out), &servers).unwrap();
    let back = bora_resources::servers::load(std::path::Path::new(&out)).unwrap();
    assert_eq!(back.len(), 2);
    println!("written {out} ({} bytes)", std::fs::metadata(&out).unwrap().len());
}
