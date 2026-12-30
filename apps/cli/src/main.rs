//! `bora-cli` — headless launcher CLI (thin front-end over `bora-engine`).
//!
//! ```text
//! bora-cli [-d|--dir DIR] launch <instance-id> [--profile NAME | --offline NAME] [--net-offline] [--jars DIR]
//! bora-cli [-d|--dir DIR] login | accounts | logout <name>
//! ```
//!
//! The launch pipeline itself lives in `bora-engine` (shared with the GUI);
//! this file only parses arguments and reports through stdout/stderr.

use std::path::PathBuf;

use bora_engine::{LaunchOptions, Player, account};

#[tokio::main]
async fn main() {
    let code = match run(parse_args()).await {
        Ok(code) => code,
        Err(e) => {
            eprintln!("[launcher] error: {e:#}");
            1
        }
    };
    std::process::exit(code);
}

enum Command {
    Launch(LaunchOptions),
    Login(Option<PathBuf>),
    Accounts(Option<PathBuf>),
    Logout(Option<PathBuf>, String),
}

async fn run(command: Command) -> anyhow::Result<i32> {
    match command {
        Command::Launch(opts) => return bora_engine::run_launch(opts).await,
        Command::Login(dir) => {
            let account = account::login(dir.as_deref(), |c| println!("Open {} and enter the code {}", c.url, c.code)).await?;
            match account.has_profile {
                true => println!("Logged in as {}", account.name),
                false => println!("Logged in. This account has no Minecraft profile yet: set it up in the launcher, or launch to choose a name."),
            }
        }
        Command::Accounts(dir) => {
            for a in account::list(dir.as_deref())? {
                let kind = if a.offline { " [offline]" } else if !a.owns_minecraft { " [demo only]" } else { "" };
                println!("{}{kind}{}", a.label(), if a.default { " (default)" } else { "" });
            }
        }
        Command::Logout(dir, name) => account::logout(dir.as_deref(), &name).await?,
    }
    Ok(0)
}

fn usage() -> ! {
    eprintln!("usage: bora-cli [-d DIR] launch <instance-id> [--profile NAME | --offline NAME] [--net-offline] [--jars DIR]\n       bora-cli [-d DIR] login | accounts | logout <name>");
    std::process::exit(2)
}

fn parse_args() -> Command {
    let mut it = std::env::args().skip(1);
    let (mut dir, mut jars, mut player, mut net_offline) = (None, None, None, false);
    let mut words = Vec::new();
    while let Some(arg) = it.next() {
        let mut value = || it.next().unwrap_or_else(|| usage());
        match arg.as_str() {
            "-d" | "--dir" => dir = Some(PathBuf::from(value())),
            "--jars" => jars = Some(PathBuf::from(value())),
            "--offline" if player.is_none() => player = Some(Player::Offline(value())),
            "--profile" if player.is_none() => player = Some(Player::Account(Some(value()))),
            "--net-offline" => net_offline = true,
            a if a.starts_with('-') => usage(),
            _ => words.push(arg),
        }
    }
    let launch_only = jars.is_some() || player.is_some() || net_offline;
    match words.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["launch", instance] => {
            let player = player.unwrap_or(Player::Account(None));
            Command::Launch(LaunchOptions { dir, instance: instance.to_owned(), player, net_offline, jars, join_server: None, join_world: None, kill: None })
        }
        ["login"] if !launch_only => Command::Login(dir),
        ["accounts"] if !launch_only => Command::Accounts(dir),
        ["logout", name] if !launch_only => Command::Logout(dir, name.to_owned()),
        _ => usage(),
    }
}
