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

use std::io::{BufRead, Write};

fn main() {
    let argv: Vec<String> = std::env::args().collect();
    let is_checker = argv.windows(2).any(|w| w[0] == "-jar" && w[1].ends_with("JavaCheck.jar"));
    let env_or = |k: &str, d: &str| std::env::var(k).unwrap_or_else(|_| d.to_owned());

    let mut stdin_text = String::new();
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
                break;
            }
        }
    }

    if let Ok(out) = std::env::var("FAKEJAVA_OUT") {
        let env: serde_json::Map<String, serde_json::Value> =
            std::env::vars().map(|(k, v)| (k, serde_json::Value::String(v))).collect();
        let record = serde_json::json!({
            "checker": is_checker,
            "argv": argv,
            "env": env,
            "cwd": std::env::current_dir().map(|p| p.display().to_string()).unwrap_or_default(),
            "stdin": stdin_text,
        });
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(out) {
            let _ = writeln!(f, "{record}");
        }
    }

    if !is_checker {
        let code: i32 = env_or("FAKEJAVA_EXIT_CODE", "0").parse().unwrap_or(0);
        std::process::exit(code);
    }
}
