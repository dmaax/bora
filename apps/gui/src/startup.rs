//! The launch options of the command line, as Prism's (`Application.cpp`:
//! `-l/--launch`, `-s/--server`, `-w/--world`, `-a/--profile`,
//! `-o/--offline`) — what shortcuts run — and `performMainStartupAction`.

use std::path::Path;

use slint::Model;

use crate::MainWindow;

/// What `--launch` asks for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Launch {
    /// An instance id or uuid.
    pub instance: String,
    pub server: Option<String>,
    pub world: Option<String>,
    pub profile: Option<String>,
    pub offline: Option<String>,
}

/// `QCommandLineParser` on the launch options (`-x value`, `--long value`,
/// `--long=value`); other arguments are left alone. `Err` when a launch
/// option is given without `--launch`, which Prism refuses.
pub fn parse(args: &[String]) -> Result<Option<Launch>, String> {
    let mut found = Launch::default();
    let mut launch = false;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        let (name, inline) = match arg.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n, Some(v.to_owned())),
            _ => (arg, None),
        };
        let slot = match name {
            "-l" | "--launch" => None,
            "-s" | "--server" => Some(&mut found.server),
            "-w" | "--world" => Some(&mut found.world),
            "-a" | "--profile" => Some(&mut found.profile),
            "-o" | "--offline" => Some(&mut found.offline),
            _ => {
                i += 1;
                continue;
            }
        };
        let value = match inline {
            Some(v) => v,
            None => {
                i += 1;
                args.get(i).cloned().ok_or_else(|| format!("Missing value after '{arg}'."))?
            }
        };
        match slot {
            Some(slot) => *slot = Some(value),
            None => {
                launch = true;
                found.instance = value;
            }
        }
        i += 1;
    }
    let others = found.server.is_some() || found.world.is_some() || found.profile.is_some() || found.offline.is_some();
    if launch && !found.instance.is_empty() {
        return Ok(Some(found));
    }
    if others {
        return Err("--server, --profile and --offline can only be used in combination with --launch!".into());
    }
    Ok(None)
}

/// `-I/--import <url>` (repeatable) and the positional `[URL...]`
/// (`Application.cpp`: "same as -I / --import"), in order.
pub fn imports(args: &[String]) -> Vec<String> {
    const VALUED: [&str; 15] =
        ["-d", "--dir", "-l", "--launch", "-s", "--server", "-w", "--world", "-a", "--profile", "-o", "--offline", "-I", "--import", "--show"];
    let mut out = Vec::new();
    let mut i = 1;
    while i < args.len() {
        let arg = args[i].as_str();
        if let Some(v) = arg.strip_prefix("--import=") {
            out.push(v.to_owned());
        } else if arg == "-I" || arg == "--import" {
            i += 1;
            out.extend(args.get(i).cloned());
        } else if VALUED.contains(&arg) {
            i += 1;
        } else if !arg.starts_with('-') {
            out.push(arg.to_owned());
        }
        i += 1;
    }
    out
}

/// `performMainStartupAction`: the instance is selected and launched, with the
/// server or world, the account (none by that name: no launch) or the offline
/// name asked for. Prism shows no main window then; here it is the window
/// with the console (D-036).
pub fn launch(ui: &MainWindow, data: &Path, launch: &Launch, select: &dyn Fn(Option<&str>)) {
    let id = match bora_engine::shortcuts::resolve_id(Some(data), &launch.instance) {
        Ok(Some(id)) => id,
        Ok(None) => return ui.set_status_text(format!("There is no instance '{}'", launch.instance).into()),
        Err(e) => return ui.set_status_text(format!("{e:#}").into()),
    };
    select(Some(&id));
    let accounts = ui.get_accounts();
    if let Some(profile) = &launch.profile {
        let Some(index) = accounts.iter().position(|a| a.as_str() == profile) else {
            return ui.set_status_text(format!("There is no account with the profile name '{profile}'").into());
        };
        ui.set_player_index(index as i32);
    } else if let Some(name) = &launch.offline {
        ui.set_player_index(accounts.row_count() as i32);
        ui.set_offline_name(name.as_str().into());
    }
    if let Some(server) = &launch.server {
        ui.set_join_server(server.as_str().into());
    } else if let Some(world) = &launch.world {
        ui.set_join_world(world.as_str().into());
    }
    ui.invoke_launch_selected();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn launch_options_like_prism() {
        assert_eq!(parse(&args(&["bora"])), Ok(None));
        assert_eq!(parse(&args(&["bora", "-d", "/data"])), Ok(None));
        // what a shortcut runs
        let got = parse(&args(&["bora", "--launch", "0123abcd", "--server", "mc.example.org", "--profile", "Steve"])).unwrap().unwrap();
        assert_eq!(got, Launch { instance: "0123abcd".into(), server: Some("mc.example.org".into()), profile: Some("Steve".into()), ..Default::default() });
        let got = parse(&args(&["bora", "-l", "pack", "-w", "My World", "-o", "Alex"])).unwrap().unwrap();
        assert_eq!(got, Launch { instance: "pack".into(), world: Some("My World".into()), offline: Some("Alex".into()), ..Default::default() });
        assert_eq!(parse(&args(&["bora", "--launch=pack"])).unwrap().unwrap().instance, "pack");
        assert!(parse(&args(&["bora", "--server", "x"])).is_err());
        assert!(parse(&args(&["bora", "--launch"])).is_err());
    }

    #[test]
    fn import_urls_like_prism() {
        assert!(imports(&args(&["bora", "-d", "/data", "--launch", "x"])).is_empty());
        let got = imports(&args(&["bora", "-I", "a.zip", "--dir", "/d", "b.mrpack", "--import=https://x.org/c.zip", "--alive"]));
        assert_eq!(got, ["a.zip", "b.mrpack", "https://x.org/c.zip"]);
    }
}
