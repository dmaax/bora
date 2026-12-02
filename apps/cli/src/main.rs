//! `rl` — headless launcher CLI (thin front-end over `rl-engine`).
//!
//! ```text
//! rl [-d|--dir DIR] launch <instance-id> --offline <player> [--net-offline] [--jars DIR]
//! ```
//!
//! The launch pipeline itself lives in `rl-engine` (shared with the GUI);
//! this file only parses arguments and reports through stdout/stderr.

use std::path::PathBuf;

use rl_engine::LaunchOptions;

const NAME: &str = "RustLauncher"; // working name, D-012

#[tokio::main]
async fn main() {
    let opts = parse_args();
    let code = match rl_engine::run_launch(opts).await {
        Ok(code) => code,
        Err(e) => {
            eprintln!("[launcher] error: {e:#}");
            1
        }
    };
    std::process::exit(code);
}

struct Args {
    dir: Option<PathBuf>,
    instance: String,
    offline_name: String,
    net_offline: bool,
    jars: Option<PathBuf>,
}

fn usage() -> ! {
    eprintln!("usage: rl [-d DIR] launch <instance-id> --offline <player> [--net-offline] [--jars DIR]");
    std::process::exit(2)
}

fn parse_args() -> LaunchOptions {
    let mut it = std::env::args().skip(1);
    let mut a = Args { dir: None, instance: String::new(), offline_name: String::new(), net_offline: false, jars: None };
    let mut command = None;
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-d" | "--dir" => a.dir = Some(it.next().unwrap_or_else(|| usage()).into()),
            "--offline" => a.offline_name = it.next().unwrap_or_else(|| usage()),
            "--net-offline" => a.net_offline = true,
            "--jars" => a.jars = Some(it.next().unwrap_or_else(|| usage()).into()),
            "launch" if command.is_none() => command = Some("launch"),
            other if command == Some("launch") && a.instance.is_empty() => a.instance = other.to_owned(),
            _ => usage(),
        }
    }
    if command != Some("launch") || a.instance.is_empty() || a.offline_name.is_empty() {
        usage();
    }
    let _ = NAME; // data-dir resolution happens in the engine
    LaunchOptions { dir: a.dir, instance: a.instance, offline_name: a.offline_name, net_offline: a.net_offline, jars: a.jars }
}