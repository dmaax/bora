//! Technic modpacks: port of Prism 12.0.0's `modplatform/technic/*`
//! (`SingleZipPackInstallTask.cpp`, `SolderPackInstallTask.cpp`,
//! `SolderPackManifest.cpp`, [`processor`] = `TechnicPackProcessor.cpp`) and of
//! the network side of `ui/pages/modplatform/technic/*` (`TechnicModel.cpp`'s
//! search, `TechnicPage.cpp`'s pack metadata and Solder versions,
//! `TechnicData.h`).
//!
//! The platform API is `api.technicpack.net` with `build=multimc`
//! (`BuildConfig.TECHNIC_API_BUILD`, the build Prism reports; it is not a
//! credential). The `TechnicClientID` setting is empty by default, like in
//! Prism, which then sends no `cid` (D-037).

pub mod processor;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use bora_instance::create::Staging;
use bora_net::{Algorithm, Download, DownloadOutcome, JobEvent, NetJob, Sink};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::Error;
use crate::mrpack::Created;

/// `BuildConfig.TECHNIC_API_BASE_URL`
pub const API: &str = "https://api.technicpack.net/";
/// `BuildConfig.TECHNIC_API_BUILD`
pub const BUILD: &str = "multimc";

fn bad(what: impl std::fmt::Display) -> Error {
    Error::Pack(what.to_string())
}

fn not_understood() -> Error {
    bad("Technic's response could not be understood")
}

/// Percent-encoding of a query value or path part. Prism puts the search
/// term into the URL as typed (D-037).
fn encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// `Technic::Modpack` as the search gives it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Modpack {
    pub slug: String,
    pub name: String,
    /// `null` when the pack has no logo.
    pub logo_url: String,
    /// `<slug>.<suffix>`, or `null`.
    pub logo_name: String,
}

/// The pack's metadata (`TechnicPage::suggestCurrent`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Details {
    /// The zip to download, or the Solder API (without trailing `/`).
    pub url: String,
    pub solder: bool,
    pub minecraft: String,
    pub website: String,
    pub author: String,
    /// HTML.
    pub description: String,
    pub version: String,
}

/// `TechnicSolder::Pack`
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SolderPack {
    pub recommended: String,
    pub latest: String,
    pub builds: Vec<String>,
}

/// `TechnicSolder::PackBuildMod`
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BuildMod {
    pub name: String,
    pub version: String,
    pub md5: String,
    pub url: String,
}

/// `TechnicSolder::PackBuild`
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PackBuild {
    pub minecraft: String,
    pub mods: Vec<BuildMod>,
}

/// The versions the page offers: newest first, and the one selected.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Versions {
    pub list: Vec<String>,
    pub selected: String,
}

/// `ListModel::searchMode`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    List,
    Single,
}

fn require_str(v: &Value, key: &str) -> Result<String, Error> {
    v.get(key).and_then(Value::as_str).map(str::to_owned).ok_or_else(not_understood)
}

/// `Json::requireArray` of strings.
fn require_strings(v: &Value, key: &str) -> Result<Vec<String>, Error> {
    v.get(key).and_then(Value::as_array).ok_or_else(not_understood)?.iter().map(|s| s.as_str().map(str::to_owned).ok_or_else(not_understood)).collect()
}

/// `TechnicSolder::loadPack`
pub fn parse_solder_pack(data: &[u8]) -> Result<SolderPack, Error> {
    let v: Value = serde_json::from_slice(data).map_err(|_| not_understood())?;
    Ok(SolderPack { recommended: require_str(&v, "recommended")?, latest: require_str(&v, "latest")?, builds: require_strings(&v, "builds")? })
}

/// `TechnicSolder::loadPackBuild`
pub fn parse_pack_build(data: &[u8]) -> Result<PackBuild, Error> {
    let v: Value = serde_json::from_slice(data).map_err(|_| not_understood())?;
    let mods = v.get("mods").and_then(Value::as_array).ok_or_else(not_understood)?;
    let mods = mods
        .iter()
        .map(|m| {
            m.as_object().ok_or_else(not_understood)?;
            Ok(BuildMod {
                name: require_str(m, "name")?,
                version: m.get("version").and_then(Value::as_str).unwrap_or_default().to_owned(),
                md5: require_str(m, "md5")?,
                url: require_str(m, "url")?,
            })
        })
        .collect::<Result<_, Error>>()?;
    Ok(PackBuild { minecraft: require_str(&v, "minecraft")?, mods })
}

/// `QFileInfo(QUrl(url).fileName()).suffix()`
fn url_suffix(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or_default();
    let file = path.rsplit('/').next().unwrap_or_default();
    file.rsplit_once('.').map(|(_, s)| s.to_owned()).unwrap_or_default()
}

fn logo(slug: &str, url: Option<&str>) -> (String, String) {
    match url {
        None | Some("null") => ("null".into(), "null".into()),
        Some(url) => (url.to_owned(), format!("{slug}.{}", url_suffix(url))),
    }
}

/// `searchRequestFinished`. `None` = the `Single` lookup found nothing.
pub fn parse_search(data: &[u8], mode: Mode) -> Result<Vec<Modpack>, Error> {
    let root: Value = serde_json::from_slice(data).map_err(|_| not_understood())?;
    root.as_object().ok_or_else(not_understood)?;
    let mut out = Vec::new();
    match mode {
        Mode::List => {
            for pack in root.get("modpacks").and_then(Value::as_array).ok_or_else(not_understood)? {
                pack.as_object().ok_or_else(not_understood)?;
                let (name, slug) = (require_str(pack, "name")?, require_str(pack, "slug")?);
                if slug == "vanilla" {
                    continue;
                }
                // `toString("null")`: only a string counts.
                let (logo_url, logo_name) = logo(&slug, Some(pack.get("iconUrl").and_then(Value::as_str).unwrap_or("null")));
                out.push(Modpack { slug, name, logo_url, logo_name });
            }
        }
        // An invalid API URL gives an error.
        Mode::Single if root.get("error").is_some() => {}
        Mode::Single => {
            let (name, slug) = (require_str(&root, "displayName")?, require_str(&root, "name")?);
            let icon = match root.get("icon") {
                Some(icon) => Some(require_str(icon, "url")?),
                None => None,
            };
            let (logo_url, logo_name) = match icon {
                Some(url) => (url.clone(), format!("{slug}.{}", url_suffix(&url))),
                None => ("null".into(), "null".into()),
            };
            out.push(Modpack { slug, name, logo_url, logo_name });
        }
    }
    Ok(out)
}

/// The pack's metadata from `modpack/<slug>` (the `succeeded` handler in
/// `TechnicPage::suggestCurrent`).
pub fn parse_details(data: &[u8]) -> Result<Details, Error> {
    let obj: Value = serde_json::from_slice(data).map_err(|_| not_understood())?;
    let text = |key: &str| obj.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
    let invalid = || bad("Technic gave no valid url or solder for this pack");
    let (mut url, solder) = match (obj.get("url").ok_or_else(invalid)?, obj.get("solder")) {
        (Value::String(url), _) => (url.clone(), false),
        (_, Some(Value::String(solder))) => (solder.clone(), true),
        _ => return Err(invalid()),
    };
    // `metadataLoaded`: trailing slashes of a Solder URL go.
    if solder {
        while url.ends_with('/') {
            url.pop();
        }
    }
    Ok(Details { url, solder, minecraft: text("minecraft"), website: text("platformUrl"), author: text("user"), description: text("description"), version: text("version") })
}

/// `onSolderLoaded` + `metadataLoaded`: the builds newest first, the
/// recommended one selected; the pack's version alone if Solder fails.
pub fn versions(details: &Details, solder: Option<&[u8]>) -> Versions {
    let fallback = || Versions { list: vec![details.version.clone()], selected: details.version.clone() };
    match solder.map(parse_solder_pack) {
        Some(Ok(pack)) => {
            let list: Vec<String> = pack.builds.into_iter().rev().collect();
            // `setCurrentText`: an unknown text leaves the first one selected.
            let selected = if list.contains(&pack.recommended) { pack.recommended } else { list.first().cloned().unwrap_or_default() };
            Versions { list, selected }
        }
        _ => fallback(),
    }
}

/// `ListModel::performSearch`: the URL for a search term.
pub fn search_url(base: &str, client_id: &str, term: &str) -> (String, Mode) {
    let (mut url, mode) = if term.is_empty() {
        (format!("{base}trending?build={BUILD}"), Mode::List)
    } else if let Some(rest) = term.strip_prefix("http://api.technicpack.net/modpack/") {
        (format!("https://api.technicpack.net/modpack/{rest}?build={BUILD}"), Mode::Single)
    } else if term.starts_with("https://api.technicpack.net/modpack/") {
        (format!("{term}?build={BUILD}"), Mode::Single)
    } else if let Some(slug) = term.strip_prefix('#') {
        (format!("{base}modpack/{}?build={BUILD}", encode(slug)), Mode::Single)
    } else {
        (format!("{base}search?build={BUILD}&q={}", encode(term)), Mode::List)
    };
    if !client_id.is_empty() {
        url += &format!("&cid={}", encode(client_id));
    }
    (url, mode)
}

/// What a new instance gets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Request {
    pub name: String,
    /// `default`, or the key of the pack's installed logo.
    pub icon: String,
    pub group: Option<String>,
}

pub struct Technic {
    pub job: Arc<NetJob>,
    /// [`API`], with its trailing `/`.
    pub base: String,
    /// `TechnicClientID`; empty = none.
    pub client_id: String,
}

impl Technic {
    async fn get(&self, url: &str) -> Result<Vec<u8>, Error> {
        match self.job.run(vec![Download::new(url, Sink::Memory)], None, CancellationToken::new()).await.remove(0)? {
            DownloadOutcome::Memory(bytes) => Ok(bytes),
            _ => Err(not_understood()),
        }
    }

    /// Trending packs for an empty term; a pack by its API URL or `#slug`.
    pub async fn search(&self, term: &str) -> Result<Vec<Modpack>, Error> {
        let (url, mode) = search_url(&self.base, &self.client_id, term);
        parse_search(&self.get(&url).await?, mode)
    }

    pub async fn details(&self, slug: &str) -> Result<Details, Error> {
        parse_details(&self.get(&format!("{}modpack/{}?build={BUILD}", self.base, encode(slug))).await?)
    }

    /// The versions to choose from: Solder's builds, or the pack's one version.
    pub async fn versions(&self, slug: &str, details: &Details) -> Versions {
        if !details.solder {
            return versions(details, None);
        }
        let data = self.get(&format!("{}/modpack/{}", details.url, encode(slug))).await;
        versions(details, Some(data.as_deref().unwrap_or_default()))
    }

    /// Downloads the logo to `cache` (Prism's `cache/TechnicPacks/logos`),
    /// unless it is there already.
    pub async fn logo(&self, pack: &Modpack, cache: &Path) -> Option<PathBuf> {
        if pack.logo_name == "null" || pack.logo_name.contains(['/', '\\']) || pack.logo_name.starts_with('.') {
            return None;
        }
        let path = cache.join(&pack.logo_name);
        if !path.is_file() {
            let d = Download::new(&pack.logo_url, Sink::File(path.clone()));
            self.job.run(vec![d], None, CancellationToken::new()).await.remove(0).ok()?;
        }
        Some(path)
    }

    /// `TechnicPage::selectVersion`: installs `version` of the pack; a pack
    /// that is not on Solder has only one.
    pub async fn install(&self, data: &Path, slug: &str, details: &Details, version: &str, request: &Request, progress: &dyn Fn(usize, usize)) -> Result<Created, Error> {
        if details.solder {
            self.install_solder(data, slug, details, version, request, progress).await
        } else {
            install_zip(&self.job, data, &details.url, &details.minecraft, request, progress).await
        }
    }

    /// `SolderPackInstallTask`: `<solder>/modpack/<slug>/<version>`; each mod's
    /// zip is extracted into the game folder, in order, then processed.
    pub async fn install_solder(&self, data: &Path, slug: &str, details: &Details, version: &str, request: &Request, progress: &dyn Fn(usize, usize)) -> Result<Created, Error> {
        let manifest = self.get(&format!("{}/modpack/{}/{}", details.url, encode(slug), encode(version))).await?;
        let build = parse_pack_build(&manifest).map_err(|e| bad(format!("Could not understand pack manifest:\n{e}")))?;
        let minecraft = if build.minecraft.is_empty() { details.minecraft.as_str() } else { build.minecraft.as_str() };
        let downloads = Staging::new(data)?;
        let files: Vec<PathBuf> = (0..build.mods.len()).map(|i| downloads.path().join(i.to_string())).collect();
        let jobs = build
            .mods
            .iter()
            .zip(&files)
            .map(|(m, path)| {
                let d = Download::new(&m.url, Sink::File(path.clone()));
                if m.md5.is_empty() { d } else { d.checksum(Algorithm::Md5, &m.md5) }
            })
            .collect();
        run_counted(&self.job, jobs, progress).await?;
        let staging = Staging::new(data)?;
        let game = staging.path().join("minecraft");
        std::fs::create_dir_all(&game)?;
        for file in &files {
            bora_instance::import::extract(file, "", &game, &mut |_, _| {}).map_err(|e| bad(format!("Failed to extract modpack: {e}")))?;
        }
        drop(downloads);
        finish(staging, request, minecraft)
    }
}

/// Runs the downloads, reporting how many are done; the first error fails.
pub(crate) async fn run_counted(job: &NetJob, downloads: Vec<Download>, progress: &dyn Fn(usize, usize)) -> Result<(), Error> {
    let total = downloads.len();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let count = async {
        let mut done = 0;
        while let Some(event) = rx.recv().await {
            if matches!(event, JobEvent::Finished { result: Ok(_), .. }) {
                done += 1;
                progress(done, total);
            }
        }
    };
    let (results, ()) = tokio::join!(job.run(downloads, Some(tx), CancellationToken::new()), count);
    for result in results {
        result?;
    }
    Ok(())
}

fn finish(staging: Staging, request: &Request, minecraft: &str) -> Result<Created, Error> {
    let icon = if request.icon.is_empty() { "default" } else { request.icon.as_str() };
    processor::process(staging.path(), &request.name, icon, minecraft)?;
    let id = staging.free_id(&request.name);
    staging.place(&id, request.group.as_deref())?;
    Ok(Created { id, name: request.name.clone(), optional: 0 })
}

/// `SingleZipPackInstallTask`: downloads the zip, extracts all of it into the
/// game folder and processes it. Prism keeps the zip in its metacache; here it
/// is deleted afterwards (D-037).
pub async fn install_zip(job: &NetJob, data: &Path, url: &str, minecraft: &str, request: &Request, progress: &dyn Fn(usize, usize)) -> Result<Created, Error> {
    let downloads = Staging::new(data)?;
    let archive = downloads.path().join("pack.zip");
    run_counted(job, vec![Download::new(url, Sink::File(archive.clone()))], progress).await?;
    let staging = Staging::new(data)?;
    let game = staging.path().join("minecraft");
    std::fs::create_dir_all(&game)?;
    bora_instance::import::extract(&archive, "", &game, &mut |_, _| {}).map_err(|e| bad(format!("Failed to extract modpack: {e}")))?;
    drop(downloads);
    finish(staging, request, minecraft)
}

/// `InstanceImportTask::processTechnic`: a Technic pack from a file or a
/// folder goes into the game folder; its Minecraft version is not known.
pub fn import(data: &Path, source: &bora_instance::import::Source, request: &Request, progress: &mut dyn FnMut(usize, usize)) -> Result<Created, Error> {
    use bora_instance::import::{Source, copy_folder, extract};
    let staging = Staging::new(data)?;
    let game = staging.path().join("minecraft");
    std::fs::create_dir_all(&game)?;
    let result = match source {
        Source::Archive(archive) => extract(archive, "", &game, progress).map(drop),
        Source::Folder(folder) => copy_folder(folder, "", &game, &mut |done| progress(done, 0)).map(drop),
    };
    result.map_err(|e| bad(format!("Failed to extract modpack: {e}")))?;
    finish(staging, request, "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_urls() {
        let url = |term: &str| search_url(API, "", term);
        assert_eq!(url(""), ("https://api.technicpack.net/trending?build=multimc".into(), Mode::List));
        assert_eq!(url("tekkit legends"), ("https://api.technicpack.net/search?build=multimc&q=tekkit%20legends".into(), Mode::List));
        assert_eq!(url("#tekkitmain"), ("https://api.technicpack.net/modpack/tekkitmain?build=multimc".into(), Mode::Single));
        assert_eq!(url("http://api.technicpack.net/modpack/x"), ("https://api.technicpack.net/modpack/x?build=multimc".into(), Mode::Single));
        assert_eq!(url("https://api.technicpack.net/modpack/x"), ("https://api.technicpack.net/modpack/x?build=multimc".into(), Mode::Single));
        // A client ID goes on every search.
        assert_eq!(search_url(API, "abc", "").0, "https://api.technicpack.net/trending?build=multimc&cid=abc");
        assert_eq!(search_url(API, "abc", "#x").0, "https://api.technicpack.net/modpack/x?build=multimc&cid=abc");
    }

    #[test]
    fn search_results() {
        let list = br#"{"modpacks":[{"name":"Vanilla","slug":"vanilla"},{"name":"Tekkit","slug":"tekkit","iconUrl":"https://cdn.example/x/icon.png?1"},{"name":"No logo","slug":"plain","iconUrl":null}]}"#;
        let found = parse_search(list, Mode::List).unwrap();
        assert_eq!(
            found,
            [
                Modpack { slug: "tekkit".into(), name: "Tekkit".into(), logo_url: "https://cdn.example/x/icon.png?1".into(), logo_name: "tekkit.png".into() },
                Modpack { slug: "plain".into(), name: "No logo".into(), logo_url: "null".into(), logo_name: "null".into() },
            ]
        );
        assert!(parse_search(br#"{"modpacks":[{"slug":"x"}]}"#, Mode::List).is_err());
        let single = br#"{"name":"tekkit","displayName":"Tekkit","icon":{"url":"https://cdn.example/icon.jpg"}}"#;
        assert_eq!(parse_search(single, Mode::Single).unwrap()[0].logo_name, "tekkit.jpg");
        assert!(parse_search(br#"{"error":"Modpack does not exist"}"#, Mode::Single).unwrap().is_empty());
    }

    #[test]
    fn details_and_versions() {
        let zip = br#"{"url":"https://example/pack.zip","solder":null,"minecraft":"1.7.10","platformUrl":"https://www.technicpack.net/modpack/x","user":"me","description":"<b>d</b>","version":"1.0"}"#;
        let d = parse_details(zip).unwrap();
        assert_eq!((d.url.as_str(), d.solder, d.minecraft.as_str(), d.author.as_str()), ("https://example/pack.zip", false, "1.7.10", "me"));
        assert_eq!(versions(&d, None), Versions { list: vec!["1.0".into()], selected: "1.0".into() });
        let solder = br#"{"url":null,"solder":"https://solder.example/api//","version":"2"}"#;
        let d = parse_details(solder).unwrap();
        assert_eq!((d.url.as_str(), d.solder), ("https://solder.example/api", true));
        assert!(parse_details(br#"{"solder":"x"}"#).is_err());
        assert!(parse_details(br#"{"url":null,"solder":null}"#).is_err());

        let pack = br#"{"recommended":"1.1","latest":"1.2","builds":["1.0","1.1","1.2"]}"#;
        assert_eq!(versions(&d, Some(pack)), Versions { list: vec!["1.2".into(), "1.1".into(), "1.0".into()], selected: "1.1".into() });
        // A broken answer leaves the pack's own version.
        assert_eq!(versions(&d, Some(b"{}")), Versions { list: vec!["2".into()], selected: "2".into() });
    }

    #[test]
    fn pack_builds() {
        let build = br#"{"minecraft":"1.12.2","mods":[{"name":"a","version":"1","md5":"00","url":"https://x/a.zip"},{"name":"b","md5":"","url":"https://x/b.zip"}]}"#;
        let b = parse_pack_build(build).unwrap();
        assert_eq!(b.minecraft, "1.12.2");
        assert_eq!(b.mods[1], BuildMod { name: "b".into(), version: String::new(), md5: String::new(), url: "https://x/b.zip".into() });
        // md5 is required, even if empty.
        assert!(parse_pack_build(br#"{"minecraft":"1","mods":[{"name":"a","url":"u"}]}"#).is_err());
        assert!(parse_pack_build(br#"{"mods":[]}"#).is_err());
    }
}
