fn main() {
    slint_build::compile("ui/app.slint").unwrap();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        windows_resources();
    }
}

/// The icon, manifest and version information of `bora.exe` (Prism:
/// `program_info/prismlauncher.rc.in` and `.manifest.in`), from
/// `packaging/windows` and the names in `packaging/bora.conf` (D-048).
fn windows_resources() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    for f in ["bora.conf", "windows/bora.rc.in", "windows/bora.manifest.in", "icons/bora.ico"] {
        println!("cargo:rerun-if-changed={}", root.join(f).display());
    }
    let conf = std::fs::read_to_string(root.join("bora.conf")).unwrap();
    let mut vars: Vec<(String, String)> = conf
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().trim_matches('"').to_owned()))
        .collect();
    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    // x.y.z (the pre-release part dropped) and a fourth number, 0
    let mut parts: Vec<String> = version.split(['.', '-', '+']).take(3).map(|p| p.parse::<u16>().unwrap_or(0).to_string()).collect();
    parts.resize(3, "0".into());
    parts.push("0".into());
    let slash = |p: std::path::PathBuf| p.display().to_string().replace('\\', "/");
    vars.push(("VERSION4".into(), parts.join(".")));
    vars.push(("VERSION4_COMMA".into(), parts.join(",")));
    vars.push(("ICON".into(), slash(root.join("icons/bora.ico"))));
    vars.push(("MANIFEST".into(), slash(out.join("bora.manifest"))));
    let fill = |template: &str| vars.iter().fold(template.to_owned(), |t, (k, v)| t.replace(&format!("@{k}@"), v));
    std::fs::write(out.join("bora.manifest"), fill(&std::fs::read_to_string(root.join("windows/bora.manifest.in")).unwrap())).unwrap();
    std::fs::write(out.join("bora.rc"), fill(&std::fs::read_to_string(root.join("windows/bora.rc.in")).unwrap())).unwrap();
    embed_resource::compile(out.join("bora.rc"), embed_resource::NONE).manifest_required().unwrap();
}
