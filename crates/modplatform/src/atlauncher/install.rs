//! Installing an ATLauncher pack version: port of Prism 12.0.0's
//! `modplatform/atlauncher/ATLPackInstallTask.cpp`.
//!
//! Prism asks its questions (`UserInteractionSupport`) while the task runs;
//! here the caller answers them first ([`Choices`]): the optional mods
//! ([`super::optional`]), the loader version when the pack lets the user
//! choose ([`loader_choice`]) and the local files of mods that cannot be
//! downloaded ([`blocked_mods`]). The answers are used where Prism asks.
//!
//! Metadata lookups go through [`Meta`]. Prism's `getComponentVersion`
//! (`Index::getLoadedVersion`) never fails: a version it cannot load is
//! still returned, without data. So a "forge" mod always becomes the
//! `net.minecraftforge` component (its jar is downloaded and not used), a
//! LiteLoader library always becomes `com.mumfrey.liteloader`, and
//! metadata that cannot be loaded only means no library is left out and no
//! main class or tweaker is known to come from a component.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::io::Read;
use std::path::{Path, PathBuf};

use bora_config::{Flavor, InstanceSettings, SettingsFile};
use bora_instance::create::Staging;
use bora_instance::managed::ManagedPack;
use bora_instance::pack::{ComponentEntry, PackProfileFile};
use bora_meta::gradle::GradleSpecifier;
use bora_meta::index::VersionList;
use bora_meta::version::Version;
use bora_meta::version_file::VersionFile;
use bora_net::{Algorithm, Download, Sink};
use serde_json::{Map, Value, json};

use super::{Atl, DownloadType, LoaderType, ModType, PackVersion, PathRule, PathRules, VersionLibrary, VersionMod, bad, encode, safe_name};
use crate::Error;
use crate::blocked::BlockedMod;
use crate::mrpack::Created;
use crate::technic::processor::{Components, install_jar_mod, uuid};

/// Prism's metadata index (`APPLICATION->metadataIndex()`).
pub trait Meta {
    /// `Index::get(uid)` after `waitToLoad`; `None` when it cannot be loaded.
    fn list(&self, uid: &str) -> impl Future<Output = Option<VersionList>>;
    /// `getComponentVersion(uid, version)->data()`.
    fn version(&self, uid: &str, version: &str) -> impl Future<Output = Option<VersionFile>>;
}

/// `ATLauncher::InstallMode`. Prism only ever creates new instances
/// (`Install`); the others clear the pack's files first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InstallMode {
    #[default]
    Install,
    Reinstall,
    Update,
}

/// The answers to Prism's questions.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Choices {
    /// `chooseOptionalMods`: the selected names; `None` = cancelled (needed
    /// only when the pack has optional mods).
    pub optional: Option<Vec<String>>,
    /// `chooseVersion`, when [`loader_choice`] asks for one.
    pub loader_version: Option<String>,
    /// `BlockedModsDialog`: the mod's URL → the file the user has; `None` =
    /// the dialog was cancelled (needed only when there are such mods).
    pub blocked: Option<HashMap<String, PathBuf>>,
}

/// What a new instance gets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Request {
    pub name: String,
    /// `default`, or the key of the pack's installed logo.
    pub icon: String,
    pub group: Option<String>,
}

/// The message to show before installing (`onDownloadSucceeded`).
pub fn message(version: &PackVersion, mode: InstallMode) -> &str {
    match mode {
        InstallMode::Install => &version.messages.install,
        InstallMode::Reinstall | InstallMode::Update => &version.messages.update,
    }
}

/// `getVersionForLoader`: when the pack lets the user choose the loader
/// version, its component and the Minecraft version to filter by (none for
/// Fabric, whose versions do not depend on one).
pub fn loader_choice(version: &PackVersion) -> Option<(&'static str, Option<&str>)> {
    let loader = &version.loader;
    if !loader.choose || loader.recommended || loader.latest {
        return None;
    }
    let minecraft = (loader.kind != LoaderType::Fabric).then_some(version.minecraft.as_str());
    loader.kind.uid().map(|uid| (uid, minecraft))
}

fn minecraft_of(v: &bora_meta::index::VersionEntry) -> Option<&str> {
    v.requires.iter().find(|r| r.uid == "net.minecraft").map(|r| r.equals.as_str())
}

/// The versions the chooser lists (`setExactFilter(ParentVersionRole, …)`).
pub fn choosable<'a>(list: &'a VersionList, minecraft: Option<&str>) -> Vec<&'a str> {
    list.versions.iter().filter(|v| minecraft.is_none() || minecraft_of(v) == minecraft).map(|v| v.version.as_str()).collect()
}

/// `AtlUserInteractionSupportImpl::chooseVersion`'s preselection: the first
/// recommended version for this Minecraft.
pub fn suggested(list: &VersionList, minecraft: Option<&str>) -> Option<String> {
    list.versions.iter().filter(|v| minecraft.is_none() || minecraft_of(v) == minecraft).find(|v| v.recommended).map(|v| v.version.clone())
}

/// The mods to install for this selection that must be downloaded by hand
/// (`DownloadType::Browser`), in pack order.
pub fn blocked_mods<'a>(version: &'a PackVersion, selected: &[String]) -> Vec<&'a VersionMod> {
    version.mods.iter().filter(|m| wanted(m, selected) && m.download == DownloadType::Browser).collect()
}

/// [`blocked_mods`] as `BlockedModsDialog` lists them (md5, the file name).
pub fn blocked_list(version: &PackVersion, selected: &[String]) -> Vec<BlockedMod> {
    blocked_mods(version, selected)
        .into_iter()
        .map(|m| BlockedMod { name: m.file.clone(), website_url: m.url.clone(), hash: m.md5.clone(), ..Default::default() })
        .collect()
}

/// The dialog's answer as [`Choices::blocked`]: the found files by URL.
pub fn blocked_answer(mods: &[BlockedMod]) -> HashMap<String, PathBuf> {
    mods.iter().filter_map(|m| m.local.clone().map(|p| (m.website_url.clone(), p))).collect()
}

/// Client mods that are not optional or were selected.
fn wanted(m: &VersionMod, selected: &[String]) -> bool {
    m.client && (!m.optional || selected.contains(&m.name))
}

// ---------------------------------------------------------------- paths

/// `QDir::cleanPath` with `/`.
fn clean_path(path: &str) -> String {
    let absolute = path.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.last().is_some_and(|p| *p != "..") => {
                parts.pop();
            }
            ".." if absolute => {}
            part => parts.push(part),
        }
    }
    let joined = parts.join("/");
    if absolute { format!("/{joined}") } else if joined.is_empty() { ".".into() } else { joined }
}

fn path_str(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// `FS::PathCombine`
fn combine(a: &str, b: &str) -> String {
    if a.is_empty() {
        return b.to_owned();
    }
    if b.is_empty() {
        return a.to_owned();
    }
    clean_path(&format!("{a}/{b}"))
}

/// `FS::getSafePathInRoot`: `entry` (its invalid characters replaced) below
/// `root`, or `None` when it would leave it. A backslash also separates.
fn safe_in_root(root: &Path, entry: &str) -> Option<PathBuf> {
    let entry = crate::clean(entry).replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for part in entry.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.iter().fold(root.to_owned(), |p, part| p.join(part)))
}

/// `FS::deletePath`
fn delete_path(path: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Everything below `dir`, folders included (`QDirListing`, recursive).
/// Links are listed, not followed (D-039).
fn listing(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
        out.push(path.clone());
        if is_dir {
            listing(&path, out);
        }
    }
}

fn default_rules() -> (PathRules, PathRules) {
    let rule = |target: &str| PathRule { base: "root".into(), target: target.into() };
    // https://wiki.atlauncher.com/pack-admin/xml/delete and …/keep
    let deletes = PathRules { files: Vec::new(), folders: vec![rule("mods%s%"), rule("configs%s%"), rule("bin%s%")] };
    let keeps = PathRules {
        files: vec![rule("mods%s%PortalGunSounds.pak"), rule("config%s%NEI.cfg"), rule("options.txt"), rule("servers.dat")],
        folders: vec![rule("mods%s%rei_minimap%s%"), rule("mods%s%VoxelMods%s%")],
    };
    (deletes, keeps)
}

/// `deleteExistingFiles`: before a reinstall or update, the pack's files go
/// from `<staging>/minecraft`, except those it keeps.
pub fn delete_existing_files(staging: &Path, version: &PackVersion) {
    let (mut deletes, mut keeps) = default_rules();
    deletes.files.extend(version.deletes.files.iter().cloned());
    deletes.folders.extend(version.deletes.folders.iter().cloned());
    keeps.files.extend(version.keeps.files.iter().cloned());
    keeps.folders.extend(version.keeps.folders.iter().cloned());

    let minecraft = path_str(&staging.join("minecraft"));
    let base = |base: &str| match base {
        "root" => minecraft.clone(),
        "config" => combine(&minecraft, "config"),
        // "Unrecognised base path"
        _ => minecraft.clone(),
    };
    let system = |target: &str| target.replace("%s%", "/");
    let keep = |full: &str| {
        keeps.files.iter().any(|k| full == combine(&base(&k.base), &system(&k.target))) || keeps.folders.iter().any(|k| full.starts_with(&combine(&base(&k.base), &system(&k.target))))
    };
    let mut delete = HashSet::new();
    for item in &deletes.files {
        let Some(full) = safe_in_root(Path::new(&base(&item.base)), &system(&item.target)) else { continue };
        let full = clean_path(&path_str(&full));
        if !keep(&full) {
            delete.insert(full);
        }
    }
    for item in &deletes.folders {
        let Some(full) = safe_in_root(Path::new(&base(&item.base)), &system(&item.target)) else { continue };
        let mut entries = Vec::new();
        listing(&full, &mut entries);
        for entry in entries {
            let entry = path_str(&entry);
            if !keep(&entry) {
                delete.insert(entry);
            }
        }
    }
    for item in delete {
        let _ = delete_path(Path::new(&item));
    }
}

// ---------------------------------------------------------------- mods

/// Where a mod type goes (`getDirForModType`), below `minecraft/`.
#[derive(Debug)]
enum Dir {
    /// Handled elsewhere, or ignored.
    None,
    Path(String),
}

fn dir_for_mod_type(kind: ModType, raw: &str, minecraft: &str) -> Result<Dir, Error> {
    Ok(Dir::Path(
        match kind {
            ModType::Root | ModType::Extract | ModType::Decomp | ModType::TexturePackExtract | ModType::ResourcePackExtract | ModType::Mcpc => return Ok(Dir::None),
            // Forge that is not found becomes a jar mod.
            ModType::Forge | ModType::Jar => "jarmods".into(),
            ModType::Mods => "mods".into(),
            ModType::Flan => "Flan".into(),
            ModType::Dependency => format!("mods/{minecraft}"),
            ModType::Ic2Lib => "mods/ic2".into(),
            ModType::DenLib => "mods/denlib".into(),
            ModType::Coremods => "coremods".into(),
            ModType::Plugins => "plugins".into(),
            ModType::TexturePack => "texturepacks".into(),
            ModType::ResourcePack => "resourcepacks".into(),
            ModType::ShaderPack => "shaderpacks".into(),
            // "Unsupported mod type"
            ModType::Millenaire => return Ok(Dir::None),
            ModType::Unknown => return Err(bad(format!("Unknown mod type: {raw}"))),
        },
    ))
}

/// `QFileInfo(file)`: `<completeBaseName>-<md5>.<suffix>`, the mod's name in
/// Prism's cache; the order of the files to extract and copy.
fn cache_name(file: &str, md5: &str) -> String {
    let name = file.rsplit(['/', '\\']).next().unwrap_or_default();
    let (base, suffix) = name.rsplit_once('.').unwrap_or((name, ""));
    format!("{base}-{md5}.{suffix}")
}

fn is_extract(kind: ModType) -> bool {
    matches!(kind, ModType::Extract | ModType::TexturePackExtract | ModType::ResourcePackExtract)
}

/// The work `downloadMods` lines up.
#[derive(Default)]
struct Plan {
    /// Cache name → URL and checksum.
    downloads: BTreeMap<String, (String, String)>,
    /// Key (cache name, or the user's file) → mod; `QMap`s: sorted, last wins.
    extract: BTreeMap<String, VersionMod>,
    decomp: BTreeMap<String, VersionMod>,
    copy: BTreeMap<String, PathBuf>,
    jarmods: Vec<PathBuf>,
    components: BTreeMap<String, String>,
}

impl Plan {
    /// The part of `downloadMods` shared by downloaded and blocked mods;
    /// `key` is where the file is.
    fn place(&mut self, m: &VersionMod, key: String, game: &Path, minecraft: &str) -> Result<bool, Error> {
        if is_extract(m.kind) {
            self.extract.insert(key, m.clone());
        } else if m.kind == ModType::Decomp {
            self.decomp.insert(key, m.clone());
        } else {
            let Dir::Path(rel) = dir_for_mod_type(m.kind, &m.kind_raw, minecraft)? else { return Ok(false) };
            let path = safe_in_root(&game.join(&rel), &m.file).ok_or_else(|| bad(format!("Blocked path traversal in {}", m.file)))?;
            if m.kind == ModType::Forge {
                // `getComponentVersion` never fails (see the module comment).
                self.components.insert("net.minecraftforge".into(), m.version.clone());
                return Ok(true);
            }
            if m.kind == ModType::Jar {
                self.jarmods.push(path.clone());
            }
            self.copy.insert(key, path);
        }
        Ok(true)
    }
}

/// `downloadMods` up to the start of the downloads.
fn plan(atl: &Atl, version: &PackVersion, choices: &Choices, game: &Path) -> Result<Plan, Error> {
    let has_optional = version.mods.iter().any(|m| m.optional);
    let selected = match (&choices.optional, has_optional) {
        (_, false) => Vec::new(),
        (Some(selected), true) => selected.clone(),
        (None, true) => return Err(bad("Aborted")),
    };
    let mut plan = Plan::default();
    let mut blocked = Vec::new();
    for m in version.mods.iter().filter(|m| wanted(m, &selected)) {
        let url = match m.download {
            DownloadType::Server => format!("{}{}", atl.download, m.url),
            DownloadType::Direct => m.url.clone(),
            DownloadType::Browser => {
                blocked.push(m);
                continue;
            }
            DownloadType::Unknown => return Err(bad(format!("Unknown download type: {}", m.download_raw))),
        };
        let cache = cache_name(&m.file, &m.md5);
        let download = (url, m.md5.clone());
        // Types that go nowhere are not downloaded.
        if !is_extract(m.kind) && m.kind != ModType::Decomp && matches!(dir_for_mod_type(m.kind, &m.kind_raw, &version.minecraft)?, Dir::None) {
            continue;
        }
        plan.downloads.insert(cache.clone(), download);
        plan.place(m, cache, game, &version.minecraft)?;
    }
    if !blocked.is_empty() {
        let Some(files) = &choices.blocked else { return Err(bad("Unknown download type: browser")) };
        for m in blocked {
            // Mods the user did not find are left out.
            let Some(local) = files.get(&m.url) else { continue };
            plan.place(m, path_str(local), game, &version.minecraft)?;
        }
    }
    Ok(plan)
}

/// `MMCZip::extractFile`: one entry, written to `target`.
fn extract_file(archive: &Path, name: &str, target: &Path) -> Result<(), Error> {
    // A minimal (empty) zip.
    if std::fs::metadata(archive)?.len() == 22 {
        return Ok(());
    }
    let mut zip = zip::ZipArchive::new(std::fs::File::open(archive)?).map_err(bad)?;
    let index = zip.index_for_name(name).ok_or_else(|| bad(format!("{name} is not in the archive")))?;
    let mut entry = zip.by_index(index).map_err(bad)?;
    if entry.is_symlink() || entry.is_dir() {
        return Err(bad(format!("{name} is not a file")));
    }
    let mut data = Vec::new();
    entry.read_to_end(&mut data)?;
    std::fs::create_dir_all(target.parent().unwrap_or(target))?;
    std::fs::write(target, data)?;
    Ok(())
}

/// `extractMods`: archives are extracted, then single files taken out, then
/// the rest copied to their folders.
fn extract_mods(plan: &Plan, files: &HashMap<String, PathBuf>, game: &Path, minecraft: &str) -> Result<(), Error> {
    let file = |key: &String| files.get(key).cloned().unwrap_or_else(|| PathBuf::from(key));
    for (key, m) in &plan.extract {
        let dir = match m.kind {
            ModType::Extract => match dir_for_mod_type(m.extract_to, &m.extract_to_raw, minecraft)? {
                Dir::Path(p) => p,
                Dir::None => String::new(),
            },
            ModType::TexturePackExtract => "texturepacks/extracted".into(),
            _ => "resourcepacks/extracted".into(),
        };
        let target = game.join(&dir);
        let mut folder = String::new();
        if m.kind == ModType::Extract {
            folder = m.extract_folder.strip_prefix('/').unwrap_or(&m.extract_folder).to_owned();
            safe_in_root(&target, &folder).ok_or_else(|| bad(format!("Blocked path traversal in {}", m.extract_folder)))?;
        }
        std::fs::create_dir_all(&target)?;
        bora_instance::import::extract(&file(key), &folder, &target, &mut |_, _| {}).map_err(|e| bad(format!("{}: {e}", m.file)))?;
    }
    for (key, m) in &plan.decomp {
        let dir = match dir_for_mod_type(m.decomp_type, &m.decomp_type_raw, minecraft)? {
            Dir::Path(p) => p,
            Dir::None => String::new(),
        };
        let target = safe_in_root(&game.join(&dir), &m.decomp_file).ok_or_else(|| bad(format!("Blocked path traversal in {}", m.decomp_file)))?;
        extract_file(&file(key), &m.decomp_file, &target)?;
    }
    for (key, to) in &plan.copy {
        // A file from Configs.zip is replaced by the mod.
        delete_path(to)?;
        std::fs::create_dir_all(to.parent().unwrap_or(game))?;
        std::fs::copy(file(key), to)?;
    }
    Ok(())
}

// ---------------------------------------------------------------- components

/// `detectLibrary`: a Maven name from the server path or the file name.
pub fn detect_library(library: &VersionLibrary) -> String {
    // `mid(0, lastIndexOf)`: everything when there is no slash.
    let split = |s: &str| match s.rfind('/') {
        Some(i) => (s[..i].to_owned(), s[i + 1..].to_owned()),
        None => (s.to_owned(), s.to_owned()),
    };
    if !library.server.is_empty() && library.server.split('/').count() >= 3 {
        let (location_and_version, _file) = split(&library.server);
        let (location, version) = split(&location_and_version);
        let (group, artefact) = split(&location);
        return format!("{}:{artefact}:{version}", group.replace('/', "."));
    }
    if let Some(i) = library.file.rfind('-') {
        let (name, version) = (&library.file[..i], library.file[i + 1..].replace(".jar", ""));
        match name {
            "guava" => return format!("com.google.guava:guava:{version}"),
            "commons-lang3" => return format!("org.apache.commons:commons-lang3:{version}"),
            _ => {}
        }
    }
    format!("org.multimc.atlauncher:{}:1", library.md5)
}

/// LiteLoader jars by md5 → their `com.mumfrey.liteloader` version.
const LITELOADER: [(&str, &str); 29] = [
    ("61179803bcd5fb7790789b790908663d", "1.12-SNAPSHOT"),
    ("1420785ecbfed5aff4a586c5c9dd97eb", "1.12.2-SNAPSHOT"),
    ("073f68e2fcb518b91fd0d99462441714", "1.6.2_03"),
    ("10a15b52fc59b1bfb9c05b56de1097d6", "1.6.2_02"),
    ("b52f90f08303edd3d4c374e268a5acf1", "1.6.2_04"),
    ("ea747e24e03e24b7cad5bc8a246e0319", "1.6.2_01"),
    ("55785ccc82c07ff0ba038fe24be63ea2", "1.7.10_01"),
    ("63ada46e033d0cb6782bada09ad5ca4e", "1.7.10_04"),
    ("7983e4b28217c9ae8569074388409c86", "1.7.10_03"),
    ("c09882458d74fe0697c7681b8993097e", "1.7.10_02"),
    ("db7235aefd407ac1fde09a7baba50839", "1.7.10_00"),
    ("6e9028816027f53957bd8fcdfabae064", "1.8"),
    ("5e732dc446f9fe2abe5f9decaec40cde", "1.10-SNAPSHOT"),
    ("3a98b5ed95810bf164e71c1a53be568d", "1.11.2-SNAPSHOT"),
    ("ba8e6285966d7d988a96496f48cbddaa", "1.8.9-SNAPSHOT"),
    ("8524af3ac3325a82444cc75ae6e9112f", "1.11-SNAPSHOT"),
    ("53639d52340479ccf206a04f5e16606f", "1.5.2_01"),
    ("1fcdcf66ce0a0806b7ad8686afdce3f7", "1.6.4_00"),
    ("531c116f71ae2b11033f9a11a0f8e668", "1.6.4_01"),
    ("4009eeb99c9068f608d3483a6439af88", "1.7.2_03"),
    ("66f343354b8417abce1a10d557d2c6e9", "1.7.2_04"),
    ("ab554c21f28fbc4ae9b098bcb5f4cceb", "1.7.2_05"),
    ("e1d76a05a3723920e2f80a5e66c45f16", "1.7.2_02"),
    ("00318cb0c787934d523f63cdfe8ddde4", "1.9-SNAPSHOT"),
    ("986fd1ee9525cb0dcab7609401cef754", "1.9.4-SNAPSHOT"),
    ("571ad5e6edd5ff40259570c9be588bb5", "1.9.4"),
    ("1cdd72f7232e45551f16cc8ffd27ccf3", "1.10.2-SNAPSHOT"),
    ("8a7c21f32d77ee08b393dd3921ced8eb", "1.10.2"),
    ("b9bef8abc8dc309069aeba6fbbe58980", "1.12.1-SNAPSHOT"),
];

/// Writes `patches/<uid>.json` (`OneSixVersionFormat::versionFileToJson`)
/// and appends the component (`Component(profile, uid, file)`).
fn write_patch(root: &Path, components: &mut Components, uid: &str, patch: Map<String, Value>) -> Result<(), Error> {
    let name = patch.get("name").and_then(Value::as_str).unwrap_or_default().to_owned();
    std::fs::write(root.join("patches").join(format!("{uid}.json")), bora_qtjson::to_indented(&Value::Object(patch)))?;
    components.0.components.push(ComponentEntry { uid: uid.to_owned(), cached_name: name, ..Default::default() });
    Ok(())
}

struct Task<'a, M: Meta> {
    atl: &'a Atl,
    meta: &'a M,
    root: &'a Path,
    pack_name: &'a str,
    version_name: &'a str,
    version: &'a PackVersion,
    minecraft: Option<VersionFile>,
    to_install: BTreeMap<String, String>,
}

impl<M: Meta> Task<'_, M> {
    /// The data of the components already decided on (`m_componentsToInstall`).
    async fn installed_data(&self) -> Vec<VersionFile> {
        let mut out = Vec::new();
        for (uid, version) in &self.to_install {
            out.extend(self.meta.version(uid, version).await);
        }
        out
    }

    /// `createLibrariesComponent`: the pack's libraries, before Minecraft;
    /// those the components already have in the same or a newer version
    /// (`>=`, as Prism compares) are left out.
    async fn libraries_component(&mut self, components: &mut Components) -> Result<(), Error> {
        if self.version.libraries.is_empty() {
            return Ok(());
        }
        let mut exempt: Vec<GradleSpecifier> = Vec::new();
        for data in self.installed_data().await.iter().chain(self.minecraft.as_ref()) {
            exempt.extend(data.libraries.iter().map(|l| l.name.clone()));
        }
        let uid = format!("org.multimc.atlauncher.{}", uuid()?);
        std::fs::create_dir_all(self.root.join("patches"))?;
        let mut libraries = Vec::new();
        for lib in &self.version.libraries {
            if let Some((_, version)) = LITELOADER.iter().find(|(md5, _)| *md5 == lib.md5) {
                self.to_install.insert("com.mumfrey.liteloader".into(), (*version).into());
                continue;
            }
            let spec = GradleSpecifier::parse(&detect_library(lib));
            let mut is_exempt = false;
            for existing in &exempt {
                if spec.match_name(existing) {
                    is_exempt = Version::new(&spec.version) >= Version::new(&existing.version);
                }
            }
            if is_exempt {
                continue;
            }
            let url = match lib.download {
                DownloadType::Server => format!("{}{}", self.atl.download, lib.url),
                DownloadType::Direct => lib.url.clone(),
                DownloadType::Browser | DownloadType::Unknown => return Err(bad(format!("Unknown or unsupported download type: {}", lib.download_raw))),
            };
            libraries.push(json!({ "name": spec.serialize(), "MMC-absoluteUrl": url }));
        }
        if libraries.is_empty() {
            return Ok(());
        }
        let mut patch = Map::new();
        patch.insert("name".into(), format!("{} {} (libraries)", self.pack_name, self.version_name).into());
        patch.insert("formatVersion".into(), 1.into());
        patch.insert("libraries".into(), libraries.into());
        write_patch(self.root, components, &uid, patch)
    }

    /// `getVersionForLoader`
    async fn loader_version(&self, uid: &str, chosen: Option<&String>) -> Result<String, Error> {
        let loader = &self.version.loader;
        if loader.recommended || loader.latest {
            let list = self.meta.list(uid).await.unwrap_or_default();
            for v in &list.versions {
                // Fabric does not depend on a Minecraft version.
                if loader.kind != LoaderType::Fabric && minecraft_of(v) != Some(self.version.minecraft.as_str()) {
                    continue;
                }
                if loader.recommended && !v.recommended {
                    continue;
                }
                return Ok(v.version.clone());
            }
            return Err(bad(format!("Failed to find version for {} loader", loader.kind.as_str())));
        }
        if loader.choose {
            // Prism stops without a word when nothing is chosen (D-039).
            return chosen.filter(|v| !v.is_empty()).cloned().ok_or_else(|| bad("No loader version was chosen"));
        }
        if loader.version.is_empty() {
            return Err(bad("No loader version set for modpack!"));
        }
        Ok(loader.version.clone())
    }

    /// `createPackComponent`: the pack's main class and tweakers, unless a
    /// component already has them.
    async fn pack_component(&self, components: &mut Components) -> Result<(), Error> {
        let (main, args) = (&self.version.main_class, &self.version.extra_arguments);
        if main.value.is_empty() && args.value.is_empty() {
            return Ok(());
        }
        let (mut main_class, mut extra) = (main.value.clone(), args.value.clone());
        // `depends` names any mod of the pack, selected or not.
        let names: HashSet<&str> = self.version.mods.iter().map(|m| m.name.as_str()).collect();
        if !main.depends.is_empty() && !names.contains(main.depends.as_str()) {
            main_class.clear();
        }
        if !args.depends.is_empty() && !names.contains(args.depends.as_str()) {
            extra.clear();
        }
        if main_class.is_empty() && extra.is_empty() {
            return Ok(());
        }
        let uid = format!("org.multimc.atlauncher.{}", uuid()?);
        std::fs::create_dir_all(self.root.join("patches"))?;
        let (mut main_classes, mut tweakers) = (Vec::new(), Vec::new());
        for data in self.installed_data().await {
            if !data.main_class.is_empty() {
                main_classes.push(data.main_class.clone());
            }
            tweakers.extend(data.add_tweakers.iter().cloned());
        }
        let mut patch = Map::new();
        patch.insert("name".into(), format!("{} {}", self.pack_name, self.version_name).into());
        patch.insert("formatVersion".into(), 1.into());
        if !main_class.is_empty() && !main_classes.contains(&main_class) {
            patch.insert("mainClass".into(), main_class.into());
        }
        // `arg.remove("--tweakClass=")` changes `arg`, and a known tweaker
        // skips `previous = arg`: kept as Prism does it.
        let mut add = Vec::new();
        let mut previous = String::new();
        for arg in extra.split(' ') {
            let mut arg = arg.to_owned();
            if arg.starts_with("--tweakClass=") || previous == "--tweakClass" {
                arg = arg.replace("--tweakClass=", "");
                if tweakers.contains(&arg) {
                    continue;
                }
                add.push(Value::from(arg.clone()));
            }
            previous = arg;
        }
        if !patch.contains_key("mainClass") && add.is_empty() {
            return Ok(());
        }
        if !add.is_empty() {
            patch.insert("+tweakers".into(), add.into());
        }
        write_patch(self.root, components, &uid, patch)
    }
}

impl Atl {
    /// `PackInstallTask`, from the parsed `Configs.json` on: configs, mods,
    /// components, `instance.cfg`. The new instance is `instances/<id>`.
    #[allow(clippy::too_many_arguments)]
    pub async fn install<M: Meta>(
        &self,
        data: &Path,
        pack_name: &str,
        version_name: &str,
        version: &PackVersion,
        choices: &Choices,
        meta: &M,
        request: &Request,
        mode: InstallMode,
        progress: &dyn Fn(usize, usize),
    ) -> Result<Created, Error> {
        let staging = Staging::new(data)?;
        let root = staging.path().to_owned();
        let game = root.join("minecraft");
        std::fs::create_dir_all(&game)?;
        if mode != InstallMode::Install {
            delete_existing_files(&root, version);
        }
        let minecraft = meta.version("net.minecraft", &version.minecraft).await;
        let downloads = Staging::new(data)?;

        // `installConfigs` + `extractConfigs`
        if !version.no_configs {
            let url = format!("{}packs/{}/versions/{}/Configs.zip", self.download, safe_name(pack_name), encode(version_name));
            let archive = downloads.path().join("Configs.zip");
            let d = Download::new(url, Sink::File(archive.clone()));
            let d = if version.configs.sha1.is_empty() { d } else { d.checksum(Algorithm::Sha1, &version.configs.sha1) };
            crate::technic::run_counted(&self.job, vec![d], progress).await?;
            // Prism ignores a failed extraction; unsafe entries fail here (D-039).
            bora_instance::import::extract(&archive, "", &game, &mut |_, _| {}).map_err(|e| bad(format!("Failed to extract configs: {e}")))?;
        }

        // `downloadMods` + `onModsDownloaded` + `extractMods`
        let plan = plan(self, version, choices, &game)?;
        let mut files = HashMap::new();
        let mut jobs = Vec::new();
        for (i, (cache, (url, md5))) in plan.downloads.iter().enumerate() {
            let path = downloads.path().join(format!("mod-{i}"));
            let d = Download::new(url, Sink::File(path.clone()));
            jobs.push(if md5.is_empty() { d } else { d.checksum(Algorithm::Md5, md5) });
            files.insert(cache.clone(), path);
        }
        crate::technic::run_counted(&self.job, jobs, progress).await?;
        extract_mods(&plan, &files, &game, &version.minecraft).map_err(|e| bad(format!("Failed to extract mods...\n{e}")))?;
        drop(downloads);

        // `install`
        let mut components = Components(PackProfileFile::default());
        let mut task = Task { atl: self, meta, root: &root, pack_name, version_name, version, minecraft, to_install: plan.components.clone() };
        task.libraries_component(&mut components).await?;
        components.set("net.minecraft", &version.minecraft, true);
        if let Some(uid) = version.loader.kind.uid() {
            let loader = task.loader_version(uid, choices.loader_version.as_ref()).await?;
            components.set(uid, &loader, false);
        }
        for (uid, v) in &task.to_install {
            components.set(uid, v, false);
        }
        for jar in &plan.jarmods {
            install_jar_mod(&root, &mut components, jar)?;
        }
        task.pack_component(&mut components).await?;
        bora_config::fsx::atomic_write(&root.join("mmc-pack.json"), &components.0.to_bytes())?;

        let mut inst = InstanceSettings::new(SettingsFile::load(&root.join("instance.cfg"), Flavor::native()).map_err(bad)?);
        let mut global = bora_instance::create::default_global(&root)?;
        let icon = if request.icon.is_empty() { "default" } else { request.icon.as_str() };
        inst.set("name", request.name.as_str(), &mut global).map_err(bad)?;
        inst.set("iconKey", icon, &mut global).map_err(bad)?;
        let pack = ManagedPack {
            kind: "atlauncher".into(),
            id: safe_name(pack_name),
            name: pack_name.to_owned(),
            version_id: version_name.to_owned(),
            version_name: version_name.to_owned(),
        };
        bora_instance::managed::set(&mut inst, &pack, &mut global)?;
        drop(global);

        let id = staging.free_id(&request.name);
        staging.place(&id, request.group.as_deref())?;
        Ok(Created { id, name: request.name.clone(), optional: 0 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library(server: &str, file: &str, md5: &str) -> VersionLibrary {
        VersionLibrary { server: server.into(), file: file.into(), md5: md5.into(), ..Default::default() }
    }

    #[test]
    fn libraries_are_detected() {
        assert_eq!(detect_library(&library("org/ow2/asm/asm-all/5.0.3/asm-all-5.0.3.jar", "x", "m")), "org.ow2.asm:asm-all:5.0.3");
        // Two slashes: the group is the artefact.
        assert_eq!(detect_library(&library("asm/5.0/asm.jar", "x", "m")), "asm:asm:5.0");
        assert_eq!(detect_library(&library("a/b", "guava-17.0.jar", "m")), "com.google.guava:guava:17.0");
        assert_eq!(detect_library(&library("", "commons-lang3-3.1.jar", "m")), "org.apache.commons:commons-lang3:3.1");
        assert_eq!(detect_library(&library("", "other-1.0.jar", "abc")), "org.multimc.atlauncher:abc:1");
        assert_eq!(detect_library(&library("", "plain.jar", "abc")), "org.multimc.atlauncher:abc:1");
    }

    #[test]
    fn mod_folders_and_cache_names() {
        let dir = |k: ModType| match dir_for_mod_type(k, "raw", "1.7.10").unwrap() {
            Dir::Path(p) => Some(p),
            Dir::None => None,
        };
        assert_eq!(dir(ModType::Forge).as_deref(), Some("jarmods"));
        assert_eq!(dir(ModType::Dependency).as_deref(), Some("mods/1.7.10"));
        assert_eq!(dir(ModType::Ic2Lib).as_deref(), Some("mods/ic2"));
        assert_eq!(dir(ModType::Flan).as_deref(), Some("Flan"));
        assert_eq!(dir(ModType::Mcpc), None);
        assert_eq!(dir(ModType::Millenaire), None);
        assert!(dir_for_mod_type(ModType::Unknown, "weird", "1").unwrap_err().to_string().contains("Unknown mod type: weird"));
        assert_eq!(cache_name("mods/a.b.jar", "00"), "a.b-00.jar");
        assert_eq!(cache_name("plain", ""), "plain-.");
    }

    #[test]
    fn paths_in_root() {
        let root = Path::new("/r");
        assert_eq!(safe_in_root(root, "a/../b.jar"), Some(PathBuf::from("/r/b.jar")));
        assert_eq!(safe_in_root(root, "/abs.jar"), Some(PathBuf::from("/r/abs.jar")));
        assert_eq!(safe_in_root(root, ""), Some(PathBuf::from("/r")));
        assert_eq!(safe_in_root(root, "../x"), None);
        assert_eq!(safe_in_root(root, "a\\..\\..\\x"), None);
        assert_eq!(clean_path("/a/b/../c/"), "/a/c");
        assert_eq!(combine("/m", "mods/"), "/m/mods");
    }

    #[test]
    fn loader_choices() {
        let mut v = PackVersion { minecraft: "1.12.2".into(), ..Default::default() };
        v.loader.kind = LoaderType::Forge;
        assert_eq!(loader_choice(&v), None);
        v.loader.choose = true;
        assert_eq!(loader_choice(&v), Some(("net.minecraftforge", Some("1.12.2"))));
        v.loader.kind = LoaderType::Fabric;
        assert_eq!(loader_choice(&v), Some(("net.fabricmc.fabric-loader", None)));
        // Recommended and latest win over choosing.
        v.loader.recommended = true;
        assert_eq!(loader_choice(&v), None);
    }

    #[test]
    fn existing_files_are_deleted_except_kept_ones() {
        let tmp = tempfile::tempdir().unwrap();
        let game = tmp.path().join("minecraft");
        for f in ["mods/a.jar", "mods/PortalGunSounds.pak", "mods/rei_minimap/x", "mods/rei_minimap2/y", "bin/b", "config/NEI.cfg", "config/c.cfg", "config/sub/d", "options.txt", "saves/w"] {
            std::fs::create_dir_all(game.join(f).parent().unwrap()).unwrap();
            std::fs::write(game.join(f), "").unwrap();
        }
        let mut v = PackVersion::default();
        v.deletes.files.push(PathRule { base: "config".into(), target: "c.cfg".into() });
        v.deletes.files.push(PathRule { base: "root".into(), target: "..%s%..%s%escape".into() });
        v.deletes.folders.push(PathRule { base: "config".into(), target: "sub%s%".into() });
        v.keeps.files.push(PathRule { base: "root".into(), target: "mods%s%a.jar".into() });
        std::fs::write(tmp.path().join("escape"), "").unwrap();
        delete_existing_files(tmp.path(), &v);
        let left = |f: &str| game.join(f).exists();
        assert!(left("mods/a.jar") && left("mods/PortalGunSounds.pak") && left("mods/rei_minimap/x"));
        // A string prefix: "rei_minimap2" is kept too.
        assert!(left("mods/rei_minimap2/y"));
        assert!(!left("bin/b") && !left("config/c.cfg") && !left("config/sub/d"));
        assert!(left("config/NEI.cfg") && left("options.txt") && left("saves/w") && left("config/sub"));
        assert!(tmp.path().join("escape").exists());
    }
}
