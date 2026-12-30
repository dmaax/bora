//! What a URL given to the launcher asks for: the command line's `-I` and
//! positional URLs, the URL scheme handlers the packages register
//! (`bora://`, `modrinth://`, `curseforge://`, D-048a) and the `import`
//! messages of later starts.
//!
//! Port of `MainWindow::processURLs` (`ui/MainWindow.cpp`) up to the point
//! where Prism downloads or opens something, and of
//! `ModrinthAPI::getModpackIdFromUrl` (`modplatform/modrinth/ModrinthAPI.cpp`).
//! Prism's `BuildConfig.LAUNCHER_APP_BINARY_NAME` scheme is ours, `bora`.

use url::Url;

/// Our own URL scheme (Prism: `prismlauncher`, its binary name).
pub const SCHEME: &str = "bora";

/// What to do with one URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// A local file, a `file://` URL or a URL to download: the import dialog.
    Import(String),
    /// `bora://import?url=…` (or `prismlauncher://import…`, which Prism
    /// accepts from any fork): the http(s) target, imported once the user
    /// agrees to download it from `host`.
    ExternalImport { host: String, url: String },
    /// `modrinth://modpack/<id>`: the Modrinth modpacks, searched for `#<id>`.
    ModrinthPack(String),
    /// `curseforge://install?addonId=…&fileId=…` or
    /// `bora://install?platform=curseforge&addonId=…&fileId=…`.
    CurseForge { addon: String, file: String },
    /// A message box (`CustomMessageBox::selectable(…, tr("Error"), …)`).
    Error(String),
    /// Nothing to do (Prism logs it with `qDebug` and goes on).
    Ignore(String),
}

/// `QUrl::fromPercentEncoding`: `%XX` decoded, invalid escapes kept.
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = ((bytes[i + 1] as char).to_digit(16), (bytes[i + 2] as char).to_digit(16))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `QUrlQuery::allQueryItemValues(key)`, decoded (`+` stays a `+`, as in Qt).
fn query_values(url: &Url, key: &str) -> Vec<String> {
    url.query()
        .unwrap_or_default()
        .split('&')
        .filter_map(|item| {
            let (k, v) = item.split_once('=').unwrap_or((item, ""));
            (percent_decode(k) == key).then(|| percent_decode(v))
        })
        .collect()
}

/// `QUrl::fromUserInput` for what an import link points to: a URL with a
/// scheme as it is, anything else as `http://…`.
fn from_user_input(text: &str) -> Option<Url> {
    if text.contains("://") {
        return Url::parse(text).ok();
    }
    Url::parse(&format!("http://{text}")).ok()
}

/// `ModrinthAPI::getModpackIdFromUrl`: `modrinth://modpack/<id>`, one path
/// segment.
pub fn modrinth_pack_id(url: &Url) -> Option<String> {
    if !url.scheme().eq_ignore_ascii_case("modrinth") || !url.host_str().is_some_and(|h| h.eq_ignore_ascii_case("modpack")) {
        return None;
    }
    let path = percent_decode(url.path());
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    match segments[..] {
        [id] => Some(id.trim().to_owned()).filter(|id| !id.is_empty()),
        _ => None,
    }
}

/// Whether `text` is a URL with a scheme of its own (not a local path such
/// as `C:\pack.zip` or `pack.zip`).
fn has_scheme(text: &str) -> bool {
    text.split_once("://").is_some_and(|(scheme, _)| {
        scheme.len() > 1 && scheme.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    })
}

/// `processURLs` for one URL.
pub fn classify(text: &str) -> Action {
    let text = text.trim();
    if text.is_empty() {
        return Action::Ignore("empty URL".into());
    }
    // "The isLocalFile() check below doesn't work as intended without an explicit scheme."
    if !has_scheme(text) || text.get(..7).is_some_and(|s| s.eq_ignore_ascii_case("file://")) {
        return Action::Import(text.to_owned());
    }
    let Ok(url) = Url::parse(text) else { return Action::Import(text.to_owned()) };
    let scheme = url.scheme().to_ascii_lowercase();
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    if scheme == "modrinth" {
        return match modrinth_pack_id(&url) {
            Some(id) => Action::ModrinthPack(id),
            None => Action::Error(
                "Unsupported Modrinth link.\n\nBora currently only supports modpack links such as modrinth://modpack/fabulously-optimized.".into(),
            ),
        };
    }
    let external = host == "import" || url.path().get(..7).is_some_and(|p| p.eq_ignore_ascii_case("/import"));
    if scheme == "curseforge" || (scheme == SCHEME && host == "install") {
        if scheme == SCHEME {
            let platform = query_values(&url, "platform").into_iter().next().unwrap_or_default();
            if platform.to_lowercase() != "curseforge" {
                return Action::Ignore(format!("Invalid mod distribution platform: {platform}"));
            }
        }
        let (addon, file) = (query_values(&url, "addonId"), query_values(&url, "fileId"));
        return match (addon.into_iter().next(), file.into_iter().next()) {
            (Some(addon), Some(file)) => Action::CurseForge { addon, file },
            _ => Action::Ignore(format!("Invalid curseforge link: {text}")),
        };
    }
    if scheme == SCHEME && !external {
        // Prism hands it to the browser login (oauthReplyRecieved); Bora logs
        // in with a device code and has no redirect to us.
        return Action::Ignore(format!("Not an import link: {text}"));
    }
    if (scheme == "prismlauncher" || scheme == SCHEME) && external {
        // preferred: bora://import?url=ENCODED; also bora://import/ENCODED
        let mut target = query_values(&url, "url").into_iter().next().unwrap_or_default();
        if target.is_empty() {
            let path = url.path();
            let rest = if path.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("/import/")) {
                &path[8..]
            } else if host == "import" && path.starts_with('/') {
                &path[1..]
            } else {
                path
            };
            if !rest.is_empty() && rest != "/import" {
                target = rest.to_owned();
            }
        }
        if target.is_empty() {
            return Action::Error("Invalid import link: missing 'url' parameter.".into());
        }
        let decoded = percent_decode(&target);
        return match from_user_input(decoded.trim()) {
            Some(t) if t.scheme() == "https" || t.scheme() == "http" => {
                Action::ExternalImport { host: t.host_str().unwrap_or_default().to_owned(), url: t.to_string() }
            }
            _ => Action::Error("Invalid import link: URL must be http(s).".into()),
        };
    }
    Action::Import(text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn import(url: &str, host: &str) -> Action {
        Action::ExternalImport { host: host.into(), url: url.into() }
    }

    #[test]
    fn local_files_and_downloads_go_to_the_import_dialog() {
        for text in ["pack.zip", "/tmp/my pack.mrpack", "C:\\Users\\me\\pack.zip", "file:///tmp/a%20b.zip", "https://example.org/pack.mrpack"] {
            assert_eq!(classify(text), Action::Import(text.into()), "{text}");
        }
        assert!(matches!(classify("  "), Action::Ignore(_)));
    }

    #[test]
    fn modrinth_links_like_get_modpack_id_from_url() {
        assert_eq!(classify("modrinth://modpack/fabulously-optimized"), Action::ModrinthPack("fabulously-optimized".into()));
        assert_eq!(classify("MODRINTH://ModPack/1KVo5zza/"), Action::ModrinthPack("1KVo5zza".into()));
        assert_eq!(classify("modrinth://modpack/a%20b"), Action::ModrinthPack("a b".into()));
        for bad in ["modrinth://mod/sodium", "modrinth://modpack/", "modrinth://modpack/a/b"] {
            assert!(matches!(classify(bad), Action::Error(e) if e.starts_with("Unsupported Modrinth link.")), "{bad}");
        }
    }

    #[test]
    fn curseforge_links() {
        let cf = Action::CurseForge { addon: "123".into(), file: "456".into() };
        assert_eq!(classify("curseforge://install?addonId=123&fileId=456"), cf);
        assert_eq!(classify("bora://install?platform=CurseForge&addonId=123&fileId=456"), cf);
        assert!(matches!(classify("bora://install?platform=modrinth&addonId=1&fileId=2"), Action::Ignore(m) if m.contains("platform: modrinth")));
        assert!(matches!(classify("curseforge://install?addonId=123"), Action::Ignore(m) if m.starts_with("Invalid curseforge link")));
    }

    #[test]
    fn import_links_any_prism_fork_accepts() {
        let want = import("https://example.org/packs/a%20b.mrpack", "example.org");
        assert_eq!(classify("bora://import?url=https%3A%2F%2Fexample.org%2Fpacks%2Fa%2520b.mrpack"), import("https://example.org/packs/a%20b.mrpack", "example.org"));
        assert_eq!(classify("prismlauncher://import?url=https%3A%2F%2Fexample.org%2Fpacks%2Fa%20b.mrpack"), want);
        // the alternative forms: the target in the path
        assert_eq!(classify("bora://import/https%3A%2F%2Fexample.org%2Fp.zip"), import("https://example.org/p.zip", "example.org"));
        assert_eq!(classify("bora://x/import/https%3A%2F%2Fexample.org%2Fp.zip"), import("https://example.org/p.zip", "example.org"));
        // QUrl::fromUserInput: no scheme is http
        assert_eq!(classify("bora://import?url=example.org%2Fp.zip"), import("http://example.org/p.zip", "example.org"));
        assert_eq!(classify("bora://import"), Action::Error("Invalid import link: missing 'url' parameter.".into()));
        assert_eq!(classify("bora://import?url=file%3A%2F%2F%2Fetc%2Fpasswd"), Action::Error("Invalid import link: URL must be http(s).".into()));
        // other bora:// links are no imports (Prism: the browser login's reply)
        assert!(matches!(classify("bora://oauth/microsoft?code=x"), Action::Ignore(_)));
    }

    #[test]
    fn percent_decoding_like_qurl() {
        assert_eq!(percent_decode("a%20b%2"), "a b%2");
        assert_eq!(percent_decode("%zz%41"), "%zzA");
        assert_eq!(percent_decode("100%"), "100%");
    }
}
