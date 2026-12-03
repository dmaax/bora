//! `JavaUtils::FindJavaPaths` for Linux and BSD. Windows' registry and macOS'
//! folders are not searched yet.

use std::path::{Path, PathBuf};

fn folders(dir: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    let visible = entries.filter(|e| !e.file_name().to_string_lossy().starts_with('.'));
    let mut found: Vec<PathBuf> = visible.map(|e| e.path()).filter(|p| p.is_dir()).collect();
    found.sort();
    found
}

/// Mojang's launcher nests its runtimes; `bin` marks one.
fn mojang(dir: &Path, depth: u8, out: &mut Vec<PathBuf>) {
    let inside = folders(dir);
    if let Some(bin) = inside.iter().find(|d| d.ends_with("bin")) {
        out.push(bin.join("java"));
    } else if depth > 0 {
        inside.iter().for_each(|d| mojang(d, depth - 1, out));
    }
}

/// Java executables that exist. `root` is `/`, except in tests.
pub fn candidates(root: &Path, env: &dyn Fn(&str) -> Option<String>, java_dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = env("PATH").iter().flat_map(std::env::split_paths).map(|d| d.join("java")).find(|p| p.is_file()).into_iter().collect();
    let mut scan = |dir: &Path, filter: &dyn Fn(&str) -> bool| {
        for folder in folders(dir).iter().filter(|f| filter(&f.file_name().unwrap_or_default().to_string_lossy())) {
            let folder = folder.canonicalize().unwrap_or_else(|_| folder.clone());
            found.extend([folder.join("jre/bin/java"), folder.join("bin/java")]);
        }
    };
    let snap = env("SNAP").map(PathBuf::from);
    for dir in ["usr/java", "usr/lib/jvm", "usr/lib64/jvm", "usr/lib32/jvm", "opt/jdk", "opt/jdks", "opt/ibm", "app/jdk", "usr/local"] {
        for base in [Some(root), snap.as_deref()].into_iter().flatten() {
            scan(&base.join(dir), &|_| true);
        }
    }
    // Gentoo and AOSC OS
    for dir in ["usr/lib64", "usr/lib", "opt"] {
        scan(&root.join(dir), &|n| n.starts_with("openjdk-") || n.starts_with("openj9-"));
    }
    scan(&root.join("usr/lib"), &|n| n == "java" || n.starts_with("java-"));
    // IntelliJ, sdkman, asdf, Gradle
    let home = env("HOME").map(PathBuf::from).unwrap_or_default();
    let dir = |var: &str, default: &str| env(var).map_or_else(|| home.join(default), PathBuf::from);
    scan(&home.join(".jdks"), &|_| true);
    scan(&dir("SDKMAN_DIR", ".sdkman").join("candidates/java"), &|_| true);
    scan(&dir("ASDF_DATA_DIR", ".asdf").join("installs/java"), &|_| true);
    scan(&dir("GRADLE_USER_HOME", ".gradle").join("jdks"), &|_| true);
    scan(java_dir, &|_| true);
    mojang(&home.join(".minecraft/runtime"), 4, &mut found);

    let mut unique = Vec::new();
    for path in found {
        if path.is_file() && !unique.contains(&path) {
            unique.push(path);
        }
    }
    unique
}
