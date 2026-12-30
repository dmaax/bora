//! `bora-updater`: Prism's `prismlauncher_updater`
//! (`updater/prismupdater/updater_main.cpp`, `PrismUpdater.cpp`), headless.
//! The program flow is `bora_update::updater`; this file reads the command
//! line, finds the data dir and sets up the logs.

// no console window when the launcher starts it (Prism: add_executable(… WIN32 …))
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use bora_update::install::UpdateLog;
use bora_update::updater::{self, Context, Options};

/// The data dir when neither `--dir`, `BORA_DATA_DIR` nor portable mode
/// names one: the launcher's default (`bora_paths`).
fn default_data(root: &Path) -> PathBuf {
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
    let cwd = std::env::current_dir().unwrap_or_default();
    let env = |k: &str| std::env::var(k).ok();
    let read = |p: &Path| std::fs::read_to_string(p).ok();
    bora_paths::follow_location(
        bora_paths::resolve(&bora_paths::Inputs {
            os: bora_paths::Os::current(),
            app_name: "Bora",
            dir_arg: None,
            root_path: root,
            cwd: &cwd,
            env: &env,
            exists: &|p: &Path| p.exists(),
            home: &home,
        }),
        &read,
    )
    .path
}

/// `logs/BoraUpdater[-CheckOnly]-0.log`, keeping two older ones (Prism:
/// "enough history to track both launches of the updater during a portable install").
fn open_log(data: &Path, check_only: bool) -> Option<std::fs::File> {
    let logs = data.join("logs");
    std::fs::create_dir_all(&logs).ok()?;
    let name = |i: u32| logs.join(format!("BoraUpdater{}-{i}.log", if check_only { "-CheckOnly" } else { "" }));
    let _ = std::fs::rename(name(1), name(2));
    let _ = std::fs::rename(name(0), name(1));
    std::fs::File::create(name(0)).ok()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().skip(1).any(|a| a == "-h" || a == "--help") {
        print!("{}", updater::HELP);
        return;
    }
    if args.iter().skip(1).any(|a| a == "-v" || a == "--version") {
        println!("Bora Updater {}\n{}", env!("CARGO_PKG_VERSION"), option_env!("BORA_GIT_COMMIT").unwrap_or_default());
        return;
    }
    let opts = match Options::parse(&args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}\n\n{}", updater::HELP);
            std::process::exit(updater::EXIT_FAILED);
        }
    };
    let exe = std::env::current_exe().unwrap_or_default();
    let exe = bora_paths::canonical(&exe).unwrap_or(exe);
    let root = exe.parent().map(Path::to_owned).unwrap_or_default();
    let env = |k: &str| std::env::var(k).ok();
    let ctx = Context::detect(&exe, &opts, default_data(&root), &env);

    let file = Arc::new(Mutex::new(open_log(&ctx.data, opts.check_only)));
    let to_console = opts.debug;
    let debug = {
        let file = file.clone();
        move |msg: &str| {
            if let Ok(mut f) = file.lock()
                && let Some(f) = f.as_mut()
            {
                let _ = writeln!(f, "{msg}");
            }
            if to_console {
                eprintln!("{msg}");
            }
        }
    };
    debug(&format!("Bora Updater, version {}", ctx.version));
    debug(&format!("Data dir: {}", ctx.data.display()));
    debug(&format!("Application root path: {}", ctx.root.display()));
    debug(&format!("Portable install: {}", ctx.portable));
    debug(&format!("Signing key: {}", if ctx.key.is_some() { "built in" } else { "none (updates are refused)" }));
    let log = UpdateLog::new(&ctx.data, Box::new(debug.clone()));
    let outcome = tokio::runtime::Builder::new_current_thread().enable_all().build().map(|rt| rt.block_on(updater::run(&ctx, &opts, &log)));
    let outcome = match outcome {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(updater::EXIT_FAILED);
        }
    };
    if !outcome.stdout.is_empty() {
        print!("{}", outcome.stdout);
        let _ = std::io::stdout().flush();
    }
    if let Some(e) = &outcome.error
        && !to_console
    {
        // the reason, for whoever started us (with --debug it is already there)
        eprintln!("{e}");
    }
    debug(&format!("updater shutting down with exit code {}", outcome.code));
    std::process::exit(outcome.code);
}
