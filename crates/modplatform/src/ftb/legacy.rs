//! Packs of the old FTB launcher: port of Prism 12.0.0's
//! `modplatform/legacy_ftb/*` (`PackFetchTask.cpp`, `PackInstallTask.cpp`,
//! `PrivatePackManager.cpp`) and of the model of
//! `ui/pages/modplatform/legacy_ftb/*` (`ListModel.cpp`'s logos, filter and
//! sorting, `Page.cpp`'s versions and icon name).
//!
//! The lists are XML files on `BuildConfig.LEGACY_FTB_CDN_BASE_URL`
//! (`static/modpacks.xml`, `static/thirdparty.xml`, `static/<code>.xml` for
//! private packs); a pack is one zip. The service is old and may be gone; it
//! is only ever contacted when the user opens the page.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use bora_instance::create::Staging;
use bora_net::{Download, DownloadOutcome, NetJob, Sink};
use tokio_util::sync::CancellationToken;

use super::bad;
use crate::Error;
use crate::mrpack::Created;
use crate::technic::processor::{Components, install_jar_mod};

/// `BuildConfig.LEGACY_FTB_CDN_BASE_URL`
pub const CDN: &str = "https://dist.creeper.host/FTB2/";

/// `LegacyFTB::PackType`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PackType {
    #[default]
    Public,
    ThirdParty,
    Private,
}

/// `LegacyFTB::Modpack`
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LegacyPack {
    pub name: String,
    pub description: String,
    pub author: String,
    pub old_versions: Vec<String>,
    pub current_version: String,
    pub mc_version: String,
    /// `;`-separated.
    pub mods: String,
    pub logo: String,
    pub dir: String,
    /// The zip's name (`url` in the XML).
    pub file: String,
    pub bugged: bool,
    pub broken: bool,
    pub kind: PackType,
    pub pack_code: String,
}

/// `PackFetchTask::parseAndAddPacks`: every `<modpack>` element.
pub fn parse_packs(data: &[u8], kind: PackType) -> Result<Vec<LegacyPack>, Error> {
    let text = String::from_utf8_lossy(data);
    let doc = roxmltree::Document::parse(&text).map_err(|e| bad(format!("Failed to fetch modpack data: {e}")))?;
    let mut out = Vec::new();
    for node in doc.descendants().filter(|n| n.has_tag_name("modpack")) {
        let attr = |name: &str| node.attribute(name).unwrap_or_default().to_owned();
        let mut pack = LegacyPack {
            name: attr("name"),
            current_version: attr("version"),
            mc_version: attr("mcVersion"),
            description: attr("description"),
            mods: attr("mods"),
            logo: attr("logo"),
            author: attr("author"),
            dir: attr("dir"),
            file: attr("url"),
            kind,
            ..Default::default()
        };
        let versions = attr("oldVersions");
        let all: Vec<String> = versions.split(';').map(str::to_owned).collect();
        // "remove empty if the xml is bugged"
        pack.bugged = all.iter().any(String::is_empty);
        pack.old_versions = all.into_iter().filter(|v| !v.is_empty()).collect();
        if pack.old_versions.is_empty() {
            if pack.current_version.is_empty() {
                pack.broken = true;
            } else {
                pack.old_versions.push(pack.current_version.clone());
            }
        }
        out.push(pack);
    }
    Ok(out)
}

/// `Page::onPackSelectionChanged`: the old versions, then the current one if
/// it is not among them.
pub fn versions(pack: &LegacyPack) -> Vec<String> {
    let mut list = pack.old_versions.clone();
    if !list.contains(&pack.current_version) {
        list.push(pack.current_version.clone());
    }
    list
}

/// `FilterModel::filterAcceptsRow`: `#code` finds a private pack by its code.
pub fn matches(pack: &LegacyPack, term: &str) -> bool {
    let term = term.trim();
    match term.strip_prefix('#') {
        _ if term.is_empty() => true,
        Some(code) => pack.pack_code == code,
        None => pack.name.to_lowercase().contains(&term.to_lowercase()),
    }
}

/// Sorted like the FTB App's instances: the newest Minecraft first, or by name.
pub fn sort(packs: &mut [LegacyPack], sorting: super::app::Sorting) {
    use bora_meta::version::Version;
    match sorting {
        super::app::Sorting::ByGameVersion => packs.sort_by(|a, b| Version::new(&b.mc_version).cmp(&Version::new(&a.mc_version))),
        super::app::Sorting::ByName => packs.sort_by(|a, b| super::natural_compare(&a.name, &b.name, true)),
    }
}

/// `Page::suggestCurrent`: the icon's file name, `ftb_` added unless the
/// logo's name starts with `ftb`.
pub fn icon_file(pack: &LegacyPack) -> String {
    if pack.logo.to_lowercase().starts_with("ftb") { pack.logo.clone() } else { format!("ftb_{}", pack.logo) }
}

/// The zip's place: `<dir>/<version with _ for .>/<file>`, under `modpacks/`
/// or `privatepacks/`.
pub fn archive_url(base: &str, pack: &LegacyPack, version: &str) -> String {
    let folder = if pack.kind == PackType::Private { "privatepacks" } else { "modpacks" };
    format!("{base}{folder}/{}/{}/{}", pack.dir, version.replace('.', "_"), pack.file)
}

/// `PrivatePackManager`: the codes in `private_packs.txt`, one per line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrivatePacks {
    path: PathBuf,
    pub codes: Vec<String>,
}

impl PrivatePacks {
    pub fn load(data: &Path) -> PrivatePacks {
        let path = data.join("private_packs.txt");
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let mut codes: Vec<String> = Vec::new();
        for code in text.split('\n').filter(|c| !c.is_empty()) {
            if !codes.iter().any(|c| c == code) {
                codes.push(code.to_owned());
            }
        }
        PrivatePacks { path, codes }
    }

    pub fn add(&mut self, code: &str) -> std::io::Result<()> {
        if !self.codes.iter().any(|c| c == code) {
            self.codes.push(code.to_owned());
        }
        self.save()
    }

    pub fn remove(&mut self, code: &str) -> std::io::Result<()> {
        self.codes.retain(|c| c != code);
        self.save()
    }

    fn save(&self) -> std::io::Result<()> {
        std::fs::write(&self.path, self.codes.join("\n"))
    }
}

/// What a new instance gets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Request {
    pub name: String,
    /// `default` (which becomes `ftb_logo`), or the installed logo's key.
    pub icon: String,
    pub group: Option<String>,
}

pub struct LegacyFtb {
    pub job: Arc<NetJob>,
    /// [`CDN`], with its trailing `/`.
    pub base: String,
}

impl LegacyFtb {
    async fn get(&self, url: &str) -> Result<Vec<u8>, Error> {
        match self.job.run(vec![Download::new(url, Sink::Memory)], None, CancellationToken::new()).await.remove(0)? {
            DownloadOutcome::Memory(bytes) => Ok(bytes),
            _ => Err(bad("FTB's response could not be understood")),
        }
    }

    /// `PackFetchTask::fetch`: the public and the third-party packs.
    pub async fn fetch(&self) -> Result<(Vec<LegacyPack>, Vec<LegacyPack>), Error> {
        let public = self.get(&format!("{}static/modpacks.xml", self.base)).await?;
        let third = self.get(&format!("{}static/thirdparty.xml", self.base)).await?;
        let (public, third) = (parse_packs(&public, PackType::Public), parse_packs(&third, PackType::ThirdParty));
        let mut failed = Vec::new();
        if public.is_err() {
            failed.push("Public Packs");
        }
        if third.is_err() {
            failed.push("Third Party Packs");
        }
        match (public, third) {
            (Ok(public), Ok(third)) => Ok((public, third)),
            _ => Err(bad(format!("Failed to download some pack lists: {}", failed.join("\n- ")))),
        }
    }

    /// `PackFetchTask::fetchPrivate` for one code.
    pub async fn fetch_private(&self, code: &str) -> Result<Vec<LegacyPack>, Error> {
        if code.is_empty() || code.contains(['/', '\\', '?', '#']) || code.contains("..") {
            return Err(bad(format!("invalid pack code {code:?}")));
        }
        let data = self.get(&format!("{}static/{code}.xml", self.base)).await?;
        // A list that cannot be read gives no packs.
        let mut packs = parse_packs(&data, PackType::Private).unwrap_or_default();
        for pack in &mut packs {
            pack.pack_code = code.to_owned();
        }
        Ok(packs)
    }

    /// `ListModel::requestLogo`: `static/<logo>`, cached in `cache`
    /// (Prism's `cache/FTBPacks/logos`).
    pub async fn logo(&self, pack: &LegacyPack, cache: &Path) -> Option<PathBuf> {
        if pack.logo.is_empty() || pack.logo.contains(['/', '\\']) || pack.logo.starts_with('.') {
            return None;
        }
        let path = cache.join(&pack.logo);
        if !path.is_file() {
            let d = Download::new(format!("{}static/{}", self.base, pack.logo), Sink::File(path.clone()));
            self.job.run(vec![d], None, CancellationToken::new()).await.remove(0).ok()?;
        }
        Some(path)
    }

    /// `PackInstallTask`: downloads the zip, extracts it, and finds Forge in
    /// `minecraft/pack.json` or jar mods in `instMods`. Prism keeps the zip
    /// in its metacache; here it is deleted (as D-037).
    pub async fn install(&self, data: &Path, pack: &LegacyPack, version: &str, request: &Request) -> Result<Created, Error> {
        if pack.broken {
            return Err(bad(format!("{} has no valid version", pack.name)));
        }
        let downloads = Staging::new(data)?;
        let archive = downloads.path().join("pack.zip");
        let d = Download::new(archive_url(&self.base, pack, version), Sink::File(archive.clone()));
        self.job.run(vec![d], None, CancellationToken::new()).await.remove(0)?;
        let staging = Staging::new(data)?;
        let unzip = staging.path().join("unzip");
        bora_instance::import::extract(&archive, "", &unzip, &mut |_, _| {}).map_err(|e| bad(format!("Failed to extract modpack: {e}")))?;
        drop(downloads);
        if unzip.join("minecraft").is_dir() {
            std::fs::rename(unzip.join("minecraft"), staging.path().join("minecraft")).map_err(|_| bad("Failed to move unpacked Minecraft!"))?;
        }
        let mut components = Components(Default::default());
        components.set("net.minecraft", &pack.mc_version, true);
        let mut fallback = true;
        let pack_json = staging.path().join("minecraft/pack.json");
        if let Some(v) = std::fs::read(&pack_json).ok().and_then(|d| serde_json::from_slice::<serde_json::Value>(&d).ok()) {
            let libraries = v.get("libraries").and_then(|l| l.as_array()).cloned().unwrap_or_default();
            let forge = libraries.iter().filter_map(|l| l.get("name").and_then(|n| n.as_str())).find(|n| n.starts_with("net.minecraftforge"));
            if let Some(name) = forge {
                // `GradleSpecifier::version`, without the Minecraft version and dashes.
                let version = name.split(':').nth(2).unwrap_or_default().split('@').next().unwrap_or_default();
                let version = if pack.mc_version.is_empty() { version.to_owned() } else { version.replace(&pack.mc_version, "") };
                components.set("net.minecraftforge", &version.replace('-', ""), false);
                std::fs::remove_file(&pack_json)?;
                fallback = false;
            }
        }
        let jar_mods = unzip.join("instMods");
        if jar_mods.is_dir() {
            let mut files: Vec<PathBuf> = std::fs::read_dir(&jar_mods)?.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.is_file()).collect();
            files.sort();
            for file in files {
                install_jar_mod(staging.path(), &mut components, &file)?;
            }
            fallback = false;
        }
        std::fs::remove_dir_all(&unzip)?;
        if fallback {
            return Err(bad("No installation method found!"));
        }
        bora_config::fsx::atomic_write(&staging.path().join("mmc-pack.json"), &components.0.to_bytes())?;
        let icon = match request.icon.as_str() {
            "" | "default" => "ftb_logo",
            icon => icon,
        };
        write_settings(staging.path(), &request.name, icon)?;
        let id = staging.free_id(&request.name);
        staging.place(&id, request.group.as_deref())?;
        Ok(Created { id, name: request.name.clone(), optional: 0 })
    }
}

fn write_settings(staging: &Path, name: &str, icon: &str) -> Result<(), Error> {
    use bora_config::{Flavor, InstanceSettings, SettingsFile};
    let file = SettingsFile::load(&staging.join("instance.cfg"), Flavor::native()).map_err(bora_instance::create::CreateError::from)?;
    let mut inst = InstanceSettings::new(file);
    let mut global = bora_instance::create::default_global(staging)?;
    for (key, value) in [("name", name), ("iconKey", icon)] {
        inst.set(key, value, &mut global).map_err(|e| Error::Create(e.into()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<modpacks>
  <modpack name="FTB Infinity Evolved" author="FTB" version="3.1.0" repoVersion="3_1_0" logo="FTBInfinityLogo.png" url="FTBInfinity.zip" image="i.png" dir="FTBInfinity" mcVersion="1.7.10" serverPack="s.zip" description="Expert mode" mods="Mod A; Mod B" oldVersions="3.1.0;3.0.2;"/>
  <modpack name="Broken" version="" oldVersions="" mcVersion="1.6.4"/>
  <modpack name="Current only" version="1.0" logo="x.png" mcVersion="1.5.2"/>
</modpacks>"#;

    #[test]
    fn pack_lists() {
        let packs = parse_packs(LIST.as_bytes(), PackType::Public).unwrap();
        assert_eq!(packs.len(), 3);
        let p = &packs[0];
        assert_eq!((p.name.as_str(), p.dir.as_str(), p.file.as_str(), p.mc_version.as_str()), ("FTB Infinity Evolved", "FTBInfinity", "FTBInfinity.zip", "1.7.10"));
        assert_eq!((p.old_versions.clone(), p.bugged, p.broken), (vec!["3.1.0".to_owned(), "3.0.2".to_owned()], true, false));
        assert!(packs[1].broken);
        assert_eq!(versions(&packs[2]), ["1.0"]);
        assert_eq!(icon_file(&packs[0]), "FTBInfinityLogo.png");
        assert_eq!(icon_file(&packs[2]), "ftb_x.png");
        assert_eq!(archive_url(CDN, &packs[0], "3.1.0"), "https://dist.creeper.host/FTB2/modpacks/FTBInfinity/3_1_0/FTBInfinity.zip");
        let private = LegacyPack { kind: PackType::Private, pack_code: "abc".into(), dir: "d".into(), file: "f.zip".into(), ..Default::default() };
        assert_eq!(archive_url(CDN, &private, "1.0"), "https://dist.creeper.host/FTB2/privatepacks/d/1_0/f.zip");
        assert!(matches(&private, "#abc") && !matches(&private, "#ab") && matches(&packs[0], "infinity"));
        assert!(parse_packs(b"<modpacks>", PackType::Public).is_err());
        // A version missing from the old ones is added last.
        let mut p = packs[0].clone();
        p.current_version = "3.2.0".into();
        assert_eq!(versions(&p), ["3.1.0", "3.0.2", "3.2.0"]);
    }

    #[test]
    fn private_pack_codes() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("private_packs.txt"), "a\n\nb\na\n").unwrap();
        let mut codes = PrivatePacks::load(dir.path());
        assert_eq!(codes.codes, ["a", "b"]);
        codes.add("c").unwrap();
        codes.remove("a").unwrap();
        assert_eq!(std::fs::read_to_string(dir.path().join("private_packs.txt")).unwrap(), "b\nc");
    }
}
