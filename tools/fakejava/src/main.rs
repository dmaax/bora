//! `fakejava` — stands in for a JVM in differential (oracle) tests.
//!
//! * Invoked as Prism's Java checker (`... -jar <path>/JavaCheck.jar`): prints the
//!   three properties Prism parses and exits 0.
//! * Otherwise behaves like the launcher part: reads the launch script from stdin
//!   until a `launch` or `abort` line (or EOF), then writes one JSON record
//!   `{argv, env, cwd, stdin, checker:false}` and exits with `FAKEJAVA_EXIT_CODE`
//!   (default 0).
//!
//! Every invocation (checker included) appends a record to the file named by
//! `FAKEJAVA_OUT` (JSON lines). Reported properties are configurable through
//! `FAKEJAVA_VERSION`, `FAKEJAVA_VENDOR` and `FAKEJAVA_ARCH`.
//!
//! A running game can be imitated: after `launch`, the lines of
//! `FAKEJAVA_STDOUT` (`\n` separates them; e.g. `Setting user: Player`) are
//! printed, then it sleeps `FAKEJAVA_SLEEP_MS` milliseconds before exiting.
//! An `abort` line exits with 1, like NewLaunch's `ExitCode.ABORT`.

use std::io::{BufRead, Write};

fn main() {
    let argv: Vec<String> = std::env::args().collect();
    let is_checker = argv.windows(2).any(|w| w[0] == "-jar" && w[1].ends_with("JavaCheck.jar"));
    let env_or = |k: &str, d: &str| std::env::var(k).unwrap_or_else(|_| d.to_owned());

    let mut stdin_text = String::new();
    let mut aborted = false;
    if is_checker {
        println!("os.arch={}", env_or("FAKEJAVA_ARCH", "amd64"));
        println!("java.version={}", env_or("FAKEJAVA_VERSION", "21.0.5"));
        println!("java.vendor={}", env_or("FAKEJAVA_VENDOR", "Eclipse Adoptium"));
    } else {
        let stdin = std::io::stdin();
        for line in stdin.lock().lines() {
            let Ok(line) = line else { break };
            stdin_text.push_str(&line);
            stdin_text.push('\n');
            if line == "launch" || line == "abort" {
                aborted = line == "abort";
                break;
            }
        }
    }

    // The jar-modded minecraft.jar (ModMinecraftJar) only exists while the
    // "game" runs — Prism deletes it again at launch finalization. Record its
    // entries so the built jar can be compared against the oracle's.
    let main_jar = if is_checker { None } else { main_jar_record(&argv) };

    if let Ok(out) = std::env::var("FAKEJAVA_OUT") {
        let env: serde_json::Map<String, serde_json::Value> =
            std::env::vars().map(|(k, v)| (k, serde_json::Value::String(v))).collect();
        let mut record = serde_json::json!({
            "checker": is_checker,
            "argv": argv,
            "env": env,
            "cwd": std::env::current_dir().map(|p| p.display().to_string()).unwrap_or_default(),
            "stdin": stdin_text,
        });
        if let Some(entries) = &main_jar {
            record["main_jar"] = serde_json::json!(entries);
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(out) {
            let _ = writeln!(f, "{record}");
        }
    }

    if !is_checker {
        if aborted {
            std::process::exit(1);
        }
        let stdout = env_or("FAKEJAVA_STDOUT", "");
        for line in stdout.replace("\\n", "\n").lines().filter(|l| !l.is_empty()) {
            println!("{line}");
        }
        let _ = std::io::stdout().flush();
        let sleep: u64 = env_or("FAKEJAVA_SLEEP_MS", "0").parse().unwrap_or(0);
        std::thread::sleep(std::time::Duration::from_millis(sleep));
        let code: i32 = env_or("FAKEJAVA_EXIT_CODE", "0").parse().unwrap_or(0);
        std::process::exit(code);
    }
}

/// `(name, size, crc32)` for every entry, in central-directory order.
fn zip_entries(path: &str) -> Option<Vec<(String, u64, u32)>> {
    use std::io::Read;
    let mut zip = zip::ZipArchive::new(std::fs::File::open(path).ok()?).ok()?;
    let mut out = Vec::with_capacity(zip.len());
    for i in 0..zip.len() {
        let mut e = zip.by_index(i).ok()?;
        let mut data = Vec::new();
        e.read_to_end(&mut data).ok()?;
        out.push((e.name().to_owned(), e.size(), e.crc32()));
    }
    Some(out)
}

fn main_jar_record(argv: &[String]) -> Option<Vec<(String, u64, u32)>> {
    // The classpath arrives as a single argument; split it like the JVM would.
    let path = argv
        .iter()
        .flat_map(|a| a.split(':'))
        .find(|a| a.contains("bin/minecraft.jar"))?;
    match zip_entries(path) {
        Some(x) => Some(x),
        None => {
            // Debug aid: keep the jar Prism built for offline inspection.
            let _ = std::fs::copy(path, "/work/main-jar-copy.bin");
            eprintln!("fakejava: could not read {path}");
            None
        }
    }
}
