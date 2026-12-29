//! The components of an instance (`mmc-pack.json` + `patches/`), as the
//! version page shows and edits them: port of `ui/pages/instance/VersionPage.cpp`
//! over `minecraft/PackProfile.cpp` (`move`, `remove`, `customize`,
//! `revertToBase`, `install*_internal`, `data`) and `minecraft/Component.cpp`
//! (`isRemovable`, `canBeDisabled`, `isCustomizable`, `isRevertible`, …), with
//! the problems of `ComponentUpdateTask::finalizeComponents`.
//!
//! Changes are saved at once (Prism saves 5 s later, `scheduleSave`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use bora_instance::pack::{ComponentEntry, PackProfileFile};
use bora_meta::version_file::VersionFile;
pub use bora_meta::{Problem, ProblemSeverity};
use serde_json::{Map, Value, json};

/// One row of the version page.
#[derive(Debug, Clone, PartialEq)]
pub struct Component {
    pub uid: String,
    /// `Component::getName`
    pub name: String,
    /// What the version column shows (`PackProfile::data`).
    pub version: String,
    /// `Component::isEnabled`
    pub enabled: bool,
    pub can_be_disabled: bool,
    pub removable: bool,
    pub moveable: bool,
    /// Has a file in `patches/` (`isCustom`).
    pub custom: bool,
    pub customizable: bool,
    pub revertible: bool,
    pub severity: ProblemSeverity,
    pub problems: Vec<Problem>,
}

/// `Component::KNOWN_MODLOADERS`: loaders that do not work together.
const KNOWN_CONFLICTS: [(&str, &[&str]); 4] = [
    ("net.neoforged", &["net.minecraftforge", "net.fabricmc.fabric-loader", "org.quiltmc.quilt-loader"]),
    ("net.minecraftforge", &["net.neoforged", "net.fabricmc.fabric-loader", "org.quiltmc.quilt-loader"]),
    ("net.fabricmc.fabric-loader", &["net.minecraftforge", "net.neoforged", "org.quiltmc.quilt-loader"]),
    ("org.quiltmc.quilt-loader", &["net.minecraftforge", "net.neoforged", "net.fabricmc.fabric-loader"]),
];

struct Instance {
    root: PathBuf,
    meta: PathBuf,
    pack: PackProfileFile,
    auto_update: bool,
}

impl Instance {
    fn open(dir: Option<&Path>, instance: &str) -> Result<Instance> {
        let data = crate::open_data(dir)?;
        let root = crate::find_instance(&data.path, &data.global, instance)?;
        let pack = PackProfileFile::parse(&std::fs::read(root.join("mmc-pack.json")).context("reading mmc-pack.json")?)?;
        let settings = bora_config::InstanceSettings::new(bora_config::SettingsFile::load(&root.join("instance.cfg"), bora_config::Flavor::native())?);
        let auto_update = settings.get("UseLatestMinecraftVersion", &data.global)?.to_bool();
        Ok(Instance { root, meta: data.path.join("meta"), pack, auto_update })
    }

    fn save(&self) -> Result<()> {
        Ok(bora_config::fsx::atomic_write(&self.root.join("mmc-pack.json"), &self.pack.to_bytes())?)
    }

    fn patches(&self) -> PathBuf {
        self.root.join("patches")
    }

    /// `PackProfile::patchFilePathForUid`
    fn patch(&self, uid: &str) -> PathBuf {
        self.patches().join(format!("{uid}.json"))
    }

    fn meta_file(&self, c: &ComponentEntry) -> PathBuf {
        self.meta.join(&c.uid).join(format!("{}.json", c.version))
    }

    fn index(&self, uid: &str) -> Result<usize> {
        self.pack.components.iter().position(|c| c.uid == uid).with_context(|| format!("{uid} is not a component of this instance"))
    }

    /// `Index::hasUid`: the metadata index knows the component.
    fn meta_knows(&self, uid: &str) -> bool {
        std::fs::read(self.meta.join("index.json")).ok().and_then(|d| bora_meta::index::MetaIndex::parse(&d).ok()).is_some_and(|i| i.get(uid).is_some())
    }

    /// `Component::getVersionFile`: the custom file, otherwise the metadata.
    fn version_file(&self, c: &ComponentEntry) -> (bool, Option<VersionFile>) {
        let parse = |path: &Path, patch: bool| std::fs::read(path).ok().and_then(|d| VersionFile::parse(&d, &path.display().to_string(), patch).ok());
        let patch = self.patch(&c.uid);
        if patch.exists() { (true, parse(&patch, true)) } else { (false, parse(&self.meta_file(c), false)) }
    }

    /// `PackProfile::appendComponent` of a component made from a new file in `patches/`.
    fn append(&mut self, file: &Value) -> Result<()> {
        let text = |k: &str| file.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
        let uid = text("uid");
        ensure!(!self.pack.components.iter().any(|c| c.uid == uid), "{uid} is already a component");
        std::fs::create_dir_all(self.patches())?;
        // `versionFileToJson(f).toJson()`
        bora_config::fsx::atomic_write(&self.patch(&uid), bora_qtjson::to_indented(file).as_bytes())?;
        // `Component(parent, uid, file)`: no version of its own, the file's cached.
        self.pack.components.push(ComponentEntry { uid, cached_version: text("version"), cached_name: text("name"), ..Default::default() });
        self.save()
    }
}

/// Without a Java: only the system matters to which files a library has.
pub(crate) fn runtime() -> bora_meta::RuntimeContext {
    bora_meta::RuntimeContext { java_architecture: String::new(), java_real_architecture: String::new(), system: bora_meta::RuntimeContext::current_system().into() }
}

/// `Component::canBeDisabled`
fn can_be_disabled(c: &ComponentEntry) -> bool {
    !c.important && !c.dependency_only
}

/// The components, in order, with what can be done to them.
pub fn list(dir: Option<&Path>, instance: &str) -> Result<Vec<Component>> {
    let inst = Instance::open(dir, instance)?;
    let mut rows: Vec<Component> = Vec::new();
    for c in &inst.pack.components {
        let (custom, file) = inst.version_file(c);
        // `Component::waitLoadMeta` → `updateCachedData`: a loaded file wins over the cache.
        let (name, version) = match &file {
            Some(f) => (f.name.clone(), f.version.clone()),
            None => (c.cached_name.clone(), c.cached_version.clone()),
        };
        let shown = if custom {
            format!("{version} (Custom)")
        } else if c.uid == crate::create::MINECRAFT && inst.auto_update {
            format!("{version} (auto-update)")
        } else {
            version
        };
        let problems = match &file {
            Some(f) => f.problems.clone(),
            None => vec![Problem { severity: ProblemSeverity::Error, message: "Patch is not loaded yet.".into() }],
        };
        rows.push(Component {
            uid: c.uid.clone(),
            name: if name.is_empty() { c.uid.clone() } else { name },
            version: shown,
            enabled: !can_be_disabled(c) || !c.disabled,
            can_be_disabled: can_be_disabled(c),
            removable: !c.important,
            // `Component::isMoveable` is hardcoded to true.
            moveable: true,
            custom,
            customizable: !custom && file.is_some(),
            revertible: custom && inst.meta_knows(&c.uid),
            severity: problems.iter().map(|p| p.severity).max().unwrap_or_default(),
            problems,
        });
    }
    finalize(&inst.pack, &mut rows);
    Ok(rows)
}

/// `ComponentUpdateTask::finalizeComponents`: requirements and known conflicts.
fn finalize(pack: &PackProfileFile, rows: &mut [Component]) {
    let index: HashMap<&str, usize> = pack.components.iter().enumerate().map(|(i, c)| (c.uid.as_str(), i)).collect();
    for (i, c) in pack.components.iter().enumerate() {
        let add = |rows: &mut [Component], severity, message: String| {
            let row = &mut rows[i];
            row.severity = row.severity.max(severity);
            row.problems.push(Problem { severity, message });
        };
        for req in &c.cached_requires {
            let Some(&found) = index.get(req.uid.as_str()) else {
                let version = if req.equals.is_empty() { &req.suggests } else { &req.equals };
                add(rows, ProblemSeverity::Error, format!("{} is missing requirement {} {version}", rows[i].name, req.uid));
                continue;
            };
            let (name, version) = (rows[found].name.clone(), pack.components[found].cached_version.clone());
            if !rows[found].problems.is_empty() {
                let severity = rows[found].severity;
                add(rows, severity, format!("{name}, a dependency of this component, has reported issues"));
            }
            if !req.equals.is_empty() && req.equals != version {
                add(rows, ProblemSeverity::Error, format!("{name}, a dependency of this component, is not the required version {}", req.equals));
            } else if !req.suggests.is_empty() && req.suggests != version {
                add(rows, ProblemSeverity::Warning, format!("{name}, a dependency of this component, is not the suggested version {}", req.suggests));
            }
        }
        for conflict in KNOWN_CONFLICTS.iter().filter(|k| k.0 == c.uid).flat_map(|k| k.1) {
            if let Some(&found) = index.get(conflict)
                && !rows[found].custom
            {
                let message = format!("{} and {} are known to not work together. It is recommended to remove one of them.", rows[i].name, rows[found].name);
                add(rows, ProblemSeverity::Warning, message);
            }
        }
    }
}

/// `Component::setEnabled`: components that cannot be disabled stay enabled.
pub fn set_enabled(dir: Option<&Path>, instance: &str, uid: &str, enabled: bool) -> Result<()> {
    let mut inst = Instance::open(dir, instance)?;
    let i = inst.index(uid)?;
    let c = &mut inst.pack.components[i];
    let disabled = !enabled && can_be_disabled(c);
    if disabled != c.disabled {
        c.disabled = disabled;
        inst.save()?;
    }
    Ok(())
}

/// `PackProfile::move`: swaps with the neighbour. Moving the first one up swaps
/// it with the last one, like Prism; the last one does not move down.
pub fn move_component(dir: Option<&Path>, instance: &str, uid: &str, up: bool) -> Result<()> {
    let mut inst = Instance::open(dir, instance)?;
    let index = inst.index(uid)?;
    let count = inst.pack.components.len();
    let theirs = if up { index.checked_sub(1).unwrap_or(count - 1) } else { (index + 1).min(count - 1) };
    if theirs != index {
        inst.pack.components.swap(index, theirs);
        inst.save()?;
    }
    Ok(())
}

/// `PackProfile::remove` → `removeComponent_internal`: the custom file and the
/// local jar mods go too.
pub fn remove(dir: Option<&Path>, instance: &str, uid: &str) -> Result<()> {
    let mut inst = Instance::open(dir, instance)?;
    let index = inst.index(uid)?;
    let c = inst.pack.components[index].clone();
    ensure!(!c.important, "{} cannot be removed", c.uid);
    let (_, file) = inst.version_file(&c);
    let patch = inst.patch(&c.uid);
    if patch.exists() {
        std::fs::remove_file(&patch).with_context(|| format!("removing {}", patch.display()))?;
    }
    // `preRemoveJarMod`
    let ctx = runtime();
    let jarmods = inst.root.join("jarmods");
    let mut kept = Vec::new();
    for jar_mod in file.iter().flat_map(|f| &f.jar_mods).filter(|l| l.is_local()) {
        let mut files = bora_meta::library::ApplicableFiles::default();
        jar_mod.applicable_files(&ctx, &inst.meta, Some(&jarmods), &mut files);
        if let Some(path) = files.jar.first().filter(|p| p.exists())
            && std::fs::remove_file(path).is_err()
        {
            kept.push(path.display().to_string());
        }
    }
    // Prism keeps the component when a jar mod could not be removed.
    ensure!(kept.is_empty(), "could not remove {}", kept.join(", "));
    inst.pack.components.remove(index);
    inst.save()
}

/// `Component::customize`: the metadata becomes a file in `patches/`.
///
/// D-035: the meta file is copied (re-indented like `QJsonDocument::toJson`)
/// instead of re-serialised through `OneSixVersionFormat::versionFileToJson`,
/// which drops what Prism's model does not keep (`order`, `runtimes`, …).
pub fn customize(dir: Option<&Path>, instance: &str, uid: &str) -> Result<()> {
    let inst = Instance::open(dir, instance)?;
    let c = &inst.pack.components[inst.index(uid)?];
    let (custom, file) = inst.version_file(c);
    ensure!(!custom && file.is_some(), "{uid} cannot be customized");
    let meta: Value = serde_json::from_slice(&std::fs::read(inst.meta_file(c))?)?;
    std::fs::create_dir_all(inst.patches())?;
    bora_config::fsx::atomic_write(&inst.patch(uid), bora_qtjson::to_indented(&meta).as_bytes())?;
    Ok(())
}

/// `Component::revert`: the custom file is deleted; the metadata is used again.
pub fn revert(dir: Option<&Path>, instance: &str, uid: &str) -> Result<()> {
    let inst = Instance::open(dir, instance)?;
    inst.index(uid)?;
    ensure!(inst.patch(uid).exists() && inst.meta_knows(uid), "{uid} cannot be reverted");
    Ok(std::fs::remove_file(inst.patch(uid))?)
}

/// `QUuid::createUuid().toString(QUuid::WithoutBraces)`
fn uuid() -> Result<String> {
    let hex = bora_config::create_instance_uuid().map_err(|e| anyhow::anyhow!("system RNG unavailable: {e}"))?;
    Ok(format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..]))
}

/// `QFileInfo::completeBaseName`
fn base_name(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// `OneSixVersionFormat::libraryToJson` of a local library.
fn local_library(name: String, file_name: Option<String>, display: String) -> Value {
    let mut lib = Map::new();
    lib.insert("name".into(), name.into());
    lib.insert("MMC-hint".into(), "local".into());
    if let Some(f) = file_name {
        lib.insert("MMC-filename".into(), f.into());
    }
    lib.insert("MMC-displayname".into(), display.into());
    Value::Object(lib)
}

/// `PackProfile::installJarMods_internal`: each file is copied to `jarmods/`
/// and gets a `custom.jarmod.<uuid>` component.
pub fn add_jar_mods(dir: Option<&Path>, instance: &str, files: &[PathBuf]) -> Result<()> {
    let mut inst = Instance::open(dir, instance)?;
    let jarmods = inst.root.join("jarmods");
    std::fs::create_dir_all(&jarmods)?;
    for source in files {
        let id = uuid()?;
        let target = format!("{id}.jar");
        std::fs::copy(source, jarmods.join(&target)).with_context(|| format!("copying {}", source.display()))?;
        let lib = local_library(format!("custom.jarmods:{id}:1"), Some(target), base_name(source));
        inst.append(&json!({ "formatVersion": 1, "name": format!("{} (jar mod)", base_name(source)), "uid": format!("custom.jarmod.{id}"), "jarMods": [lib] }))?;
    }
    Ok(())
}

/// `PackProfile::installCustomJar_internal`: the file becomes
/// `libraries/customjar-1.jar`, the main jar of the `customjar` component.
pub fn replace_jar(dir: Option<&Path>, instance: &str, file: &Path) -> Result<()> {
    let mut inst = Instance::open(dir, instance)?;
    let libraries = inst.root.join("libraries");
    std::fs::create_dir_all(&libraries)?;
    // `GradleSpecifier("custom:customjar:1")`: getFileName, artifactId
    let (target, uid) = (libraries.join("customjar-1.jar"), "customjar");
    if inst.pack.components.iter().any(|c| c.uid == uid) {
        // Prism appends a second one, which `insertComponent` refuses; the file is replaced all the same.
        bail!("the Minecraft jar is already replaced; remove that component first");
    }
    std::fs::copy(file, &target).with_context(|| format!("copying {}", file.display()))?;
    let lib = local_library("custom:customjar:1".into(), None, base_name(file));
    inst.append(&json!({ "formatVersion": 1, "name": format!("{} (custom jar)", base_name(file)), "uid": uid, "mainJar": lib }))
}

/// `PackProfile::installAgents_internal`: each file is copied to `libraries/`
/// and gets a `custom.agent.<uuid>` component.
pub fn add_agents(dir: Option<&Path>, instance: &str, files: &[PathBuf]) -> Result<()> {
    let mut inst = Instance::open(dir, instance)?;
    let libraries = inst.root.join("libraries");
    std::fs::create_dir_all(&libraries)?;
    for source in files {
        let id = uuid()?;
        let target = format!("{id}.jar");
        std::fs::copy(source, libraries.join(&target)).with_context(|| format!("copying {}", source.display()))?;
        let lib = local_library(format!("custom.agents:{id}:1"), Some(target), base_name(source));
        inst.append(&json!({ "formatVersion": 1, "name": format!("{} (agent)", base_name(source)), "uid": format!("custom.agent.{id}"), "+agents": [lib] }))?;
    }
    Ok(())
}

/// `NewComponentDialog::updateDialogState`: the uid suggested for a name.
pub fn suggested_uid(name: &str) -> String {
    let proto: String = name.to_lowercase().chars().filter(char::is_ascii_lowercase).collect();
    if proto.is_empty() { String::new() } else { format!("org.multimc.custom.{proto}") }
}

/// `PackProfile::installEmpty`: a component with an empty file of its own.
/// An empty `uid` takes the suggested one.
///
/// D-035b: the uid must match the pattern Prism's version files require; Prism's
/// dialog accepts any text, which is used as a file name.
pub fn add_empty(dir: Option<&Path>, instance: &str, uid: &str, name: &str) -> Result<()> {
    let name = name.trim();
    let uid = Some(uid.trim()).filter(|u| !u.is_empty()).map(str::to_owned).unwrap_or_else(|| suggested_uid(name));
    ensure!(!name.is_empty(), "the component needs a name");
    ensure!(bora_meta::version_file::valid_uid(&uid), "\"{uid}\" is not a valid uid: use letters, digits, '-' and '_', separated by dots");
    let mut inst = Instance::open(dir, instance)?;
    inst.append(&json!({ "formatVersion": 1, "name": name, "uid": uid, "version": "1" }))
}

/// `PackProfile::installComponents`: each file is copied to
/// `patches/<uid>.json` as it is, and the component is appended unless the
/// instance has it already (`insertComponent` refuses it, the file stays and
/// customises that one). The uid is the file's, or its name when it cannot be
/// read (`createErrorVersionFile`). An existing file is not replaced
/// (`QFile::copy`). Returns why files were not imported.
///
/// D-038: a uid that does not match the pattern of Prism's version files is
/// refused, as for empty components (D-035b): Prism uses it as a file name.
pub fn import_components(dir: Option<&Path>, instance: &str, files: &[PathBuf]) -> Result<Vec<String>> {
    let mut inst = Instance::open(dir, instance)?;
    std::fs::create_dir_all(inst.patches())?;
    let mut failed = Vec::new();
    for source in files {
        let data = match std::fs::read(source) {
            Ok(data) => data,
            Err(e) => {
                failed.push(format!("{}: {e}", source.display()));
                continue;
            }
        };
        let file = VersionFile::parse(&data, &source.display().to_string(), false).ok();
        let uid = file.as_ref().map_or_else(|| base_name(source), |f| f.uid.clone());
        if !bora_meta::version_file::valid_uid(&uid) {
            failed.push(format!("{}: \"{uid}\" is not a valid uid", source.display()));
            continue;
        }
        let target = inst.patch(&uid);
        if target.exists() {
            failed.push(format!("{}: {} already exists", source.display(), target.display()));
            continue;
        }
        if let Err(e) = std::fs::write(&target, &data) {
            failed.push(format!("{}: {e}", source.display()));
            continue;
        }
        if !inst.pack.components.iter().any(|c| c.uid == uid) {
            let (name, version) = file.map(|f| (f.name, f.version)).unwrap_or_default();
            inst.pack.components.push(ComponentEntry { uid, cached_version: version, cached_name: name, ..Default::default() });
        }
    }
    inst.save()?;
    Ok(failed)
}

/// `VersionPage::on_actionEdit_triggered`: the file of a custom component, to
/// open in the JSON editor. `None` when it has none.
pub fn patch_file(dir: Option<&Path>, instance: &str, uid: &str) -> Result<Option<PathBuf>> {
    let inst = Instance::open(dir, instance)?;
    inst.index(uid)?;
    let patch = inst.patch(uid);
    Ok(patch.exists().then_some(patch))
}

/// `Application::openJsonEditor`: the program of the `JsonEditor` setting, or
/// (when it is empty) what the system opens the file with.
pub fn json_editor(dir: Option<&Path>) -> Result<Option<String>> {
    let editor = crate::open_data(dir)?.global.get("JsonEditor")?.to_qstring();
    Ok(Some(editor).filter(|e| !e.is_empty()))
}

/// `VersionPage::on_actionReload_triggered` → `PackProfile::reload(Net::Mode::Online)`:
/// the metadata of every component is fetched again and the dependencies
/// resolved; `mmc-pack.json` is written when that changed it.
pub async fn reload(dir: Option<&Path>, instance: &str) -> Result<()> {
    let data = crate::open_data(dir)?;
    let inst = Instance::open(dir, instance)?;
    let meta = crate::create::meta_files(&data).await?;
    let mut pack = inst.pack.clone();
    crate::resolve_components(&mut pack, &inst.patches(), &data.path, &meta, bora_gamefiles::meta_files::NetMode::Online).await?;
    if pack != inst.pack {
        bora_config::fsx::atomic_write(&inst.root.join("mmc-pack.json"), &pack.to_bytes())?;
    }
    Ok(())
}

/// `AccountList::anyAccountIsValid`: an account that owns Minecraft.
fn any_account_is_valid(data: &Path) -> Result<bool> {
    Ok(bora_auth::AccountStore::open(data, bora_auth::Keychain)?.accounts().any(|a| a.owns_minecraft()))
}

/// `VersionPage::on_actionDownload_All_triggered`: `MinecraftInstance::createUpdateTask`
/// without a launch — the game folder, libraries, legacy FML libraries and
/// assets. The components are resolved online first, as a launch does.
pub async fn download_all(dir: Option<&Path>, instance: &str, say: &(dyn Fn(String) + Sync)) -> Result<()> {
    let data = crate::open_data(dir)?;
    ensure!(
        any_account_is_valid(&data.path)?,
        "Cannot download Minecraft or update instances unless you have at least one account added.\nPlease add a Microsoft account."
    );
    say("Loading the components...".into());
    reload(dir, instance).await?;
    let inst = Instance::open(dir, instance)?;
    // `FoldersTask`
    std::fs::create_dir_all(crate::game_root(&inst.root))?;
    let settings = bora_config::InstanceSettings::new(bora_config::SettingsFile::load(&inst.root.join("instance.cfg"), bora_config::Flavor::native())?);
    let stored = |key: &str| settings.get(key, &data.global).map(|v| v.to_qstring()).unwrap_or_default();
    // The libraries of the Java the instance last ran with, as a launch picks them.
    let ctx = bora_meta::RuntimeContext { java_architecture: stored("JavaArchitecture"), java_real_architecture: stored("JavaRealArchitecture"), ..runtime() };
    let built = bora_meta::instance_profile::build(&inst.root, &inst.meta, &ctx)?;
    let client = bora_net::job::build_client(&crate::proxy_from(&data.global)).map_err(|e| anyhow::anyhow!("{e}"))?;
    let cache = std::sync::Arc::new(tokio::sync::Mutex::new(bora_net::MetaCache::with_prism_bases(&data.path)));
    cache.lock().await.load();
    let job = std::sync::Arc::new(bora_net::NetJob::new(client, crate::job_config(&data.global)?, Some(cache.clone())));
    crate::update_game_files(&built, &ctx, &inst.root, &data.path, &data.global, &job, &cache, say).await?;
    say("Downloaded everything".into());
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn instance(pack: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("instances/a");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("instance.cfg"), "[General]\nConfigVersion=1.3\nInstanceType=OneSix\nname=A\n").unwrap();
        fs::write(root.join("mmc-pack.json"), format!(r#"{{"formatVersion":1,"components":[{pack}]}}"#)).unwrap();
        let meta = dir.path().join("meta");
        fs::create_dir_all(meta.join("net.minecraft")).unwrap();
        fs::write(meta.join("index.json"), r#"{"formatVersion":1,"packages":[{"uid":"net.minecraft","name":"Minecraft","sha256":""}]}"#).unwrap();
        fs::write(meta.join("net.minecraft/1.21.4.json"), r#"{"formatVersion":1,"name":"Minecraft","uid":"net.minecraft","version":"1.21.4","order":-2,"mainClass":"net.minecraft.client.main.Main"}"#).unwrap();
        (dir, root)
    }

    const PACK: &str = r#"{"uid":"net.minecraft","version":"1.21.4","important":true,"cachedName":"Minecraft","cachedVersion":"1.21.4"},
        {"uid":"org.lwjgl3","version":"3.3.3","dependencyOnly":true,"cachedName":"LWJGL 3","cachedVersion":"3.3.3"},
        {"uid":"net.fabricmc.fabric-loader","version":"0.16","cachedName":"Fabric Loader","cachedVersion":"0.16","cachedRequires":[{"uid":"net.fabricmc.intermediary"}]},
        {"uid":"net.minecraftforge","version":"54","disabled":true,"cachedName":"Forge","cachedVersion":"54"}"#;

    #[test]
    fn rows_follow_prism_rules() {
        let (dir, _root) = instance(PACK);
        let rows = list(Some(dir.path()), "a").unwrap();
        let row = |i: usize| &rows[i];
        assert_eq!((row(0).name.as_str(), row(0).version.as_str()), ("Minecraft", "1.21.4"));
        assert!(!row(0).removable && !row(0).can_be_disabled && row(0).enabled && row(0).customizable && !row(0).revertible);
        assert_eq!(row(0).severity, ProblemSeverity::None);
        // dependencyOnly: removable, but always enabled
        assert!(row(1).removable && !row(1).can_be_disabled && row(1).enabled && !row(1).customizable);
        assert_eq!(row(1).problems[0].message, "Patch is not loaded yet.");
        // Fabric: missing intermediary, and Forge is a known conflict
        let messages: Vec<_> = row(2).problems.iter().map(|p| p.message.as_str()).collect();
        assert_eq!(messages, [
            "Patch is not loaded yet.",
            "Fabric Loader is missing requirement net.fabricmc.intermediary ",
            "Fabric Loader and Forge are known to not work together. It is recommended to remove one of them.",
        ]);
        assert!(!row(3).enabled && row(3).can_be_disabled);
    }

    #[test]
    fn enable_move_remove() {
        let (dir, root) = instance(PACK);
        let d = Some(dir.path());
        let uids = || list(d, "a").unwrap().into_iter().map(|c| c.uid).collect::<Vec<_>>();
        set_enabled(d, "a", "org.lwjgl3", false).unwrap();
        set_enabled(d, "a", "net.minecraftforge", true).unwrap();
        let pack = PackProfileFile::parse(&fs::read(root.join("mmc-pack.json")).unwrap()).unwrap();
        assert!(!pack.components[1].disabled && !pack.components[3].disabled);

        move_component(d, "a", "org.lwjgl3", true).unwrap();
        assert_eq!(uids()[..2], ["org.lwjgl3", "net.minecraft"]);
        // PackProfile::move: up from the top swaps with the last one
        move_component(d, "a", "org.lwjgl3", true).unwrap();
        assert_eq!(uids(), ["net.minecraftforge", "net.minecraft", "net.fabricmc.fabric-loader", "org.lwjgl3"]);
        move_component(d, "a", "org.lwjgl3", false).unwrap();
        assert_eq!(uids()[3], "org.lwjgl3");

        assert!(remove(d, "a", "net.minecraft").is_err());
        remove(d, "a", "net.minecraftforge").unwrap();
        assert_eq!(uids(), ["net.minecraft", "net.fabricmc.fabric-loader", "org.lwjgl3"]);
    }

    #[test]
    fn customize_and_revert() {
        let (dir, root) = instance(PACK);
        let d = Some(dir.path());
        customize(d, "a", "net.minecraft").unwrap();
        let patch = root.join("patches/net.minecraft.json");
        let text = fs::read_to_string(&patch).unwrap();
        assert!(text.starts_with("{\n    \"formatVersion\": 1,\n    \"mainClass\""), "{text}");
        let row = list(d, "a").unwrap().remove(0);
        assert_eq!(row.version, "1.21.4 (Custom)");
        assert!(row.custom && row.revertible && !row.customizable);
        assert!(customize(d, "a", "net.minecraft").is_err());
        // Not in the metadata index: cannot be reverted.
        fs::write(root.join("patches/org.lwjgl3.json"), "{}").unwrap();
        assert!(revert(d, "a", "org.lwjgl3").is_err());
        revert(d, "a", "net.minecraft").unwrap();
        assert!(!patch.exists());
    }

    #[test]
    fn added_components_are_files_like_prism_writes() {
        let (dir, root) = instance(r#"{"uid":"net.minecraft","version":"1.21.4","important":true}"#);
        let d = Some(dir.path());
        let jar = dir.path().join("Better Things.v2.zip");
        fs::write(&jar, "jar").unwrap();

        add_empty(d, "a", "", "My Thing 2").unwrap();
        let empty = fs::read_to_string(root.join("patches/org.multimc.custom.mything.json")).unwrap();
        assert_eq!(empty, "{\n    \"formatVersion\": 1,\n    \"name\": \"My Thing 2\",\n    \"uid\": \"org.multimc.custom.mything\",\n    \"version\": \"1\"\n}\n");
        assert!(add_empty(d, "a", "org.multimc.custom.mything", "Again").is_err());
        assert!(add_empty(d, "a", "../evil", "Evil").is_err());

        add_jar_mods(d, "a", std::slice::from_ref(&jar)).unwrap();
        replace_jar(d, "a", &jar).unwrap();
        assert!(replace_jar(d, "a", &jar).is_err());
        add_agents(d, "a", &[jar]).unwrap();
        assert!(root.join("libraries/customjar-1.jar").exists());

        let pack = String::from_utf8(fs::read(root.join("mmc-pack.json")).unwrap()).unwrap();
        let pack = PackProfileFile::parse(pack.as_bytes()).unwrap();
        let c = &pack.components;
        assert_eq!((c[1].uid.as_str(), c[1].version.as_str(), c[1].cached_version.as_str(), c[1].cached_name.as_str()), ("org.multimc.custom.mything", "", "1", "My Thing 2"));
        let id = c[2].uid.strip_prefix("custom.jarmod.").unwrap();
        assert_eq!(id.len(), 36);
        let jar_mod = fs::read_to_string(root.join(format!("patches/{}.json", c[2].uid))).unwrap();
        assert_eq!(jar_mod, format!("{{\n    \"formatVersion\": 1,\n    \"jarMods\": [\n        {{\n            \"MMC-displayname\": \"Better Things.v2\",\n            \"MMC-filename\": \"{id}.jar\",\n            \"MMC-hint\": \"local\",\n            \"name\": \"custom.jarmods:{id}:1\"\n        }}\n    ],\n    \"name\": \"Better Things.v2 (jar mod)\",\n    \"uid\": \"custom.jarmod.{id}\"\n}}\n"));
        assert!(root.join(format!("jarmods/{id}.jar")).exists());
        assert_eq!((c[3].uid.as_str(), c[3].cached_name.as_str()), ("customjar", "Better Things.v2 (custom jar)"));
        assert!(c[4].uid.starts_with("custom.agent."));

        // The launch profile sees them.
        let ctx = runtime();
        let built = bora_meta::instance_profile::build(&root, &dir.path().join("meta"), &ctx).unwrap();
        assert_eq!((built.profile.jar_mods.len(), built.profile.agents.len()), (1, 1));
        assert!(built.profile.main_jar.as_ref().is_some_and(|j| j.is_local()));

        // Removing a jar mod removes its file.
        remove(d, "a", &c[2].uid).unwrap();
        assert!(!root.join(format!("jarmods/{id}.jar")).exists());
        assert!(!root.join(format!("patches/{}.json", c[2].uid)).exists());
    }

    #[test]
    fn imported_components_are_copied_as_they_are() {
        let (dir, root) = instance(r#"{"uid":"net.minecraft","version":"1.21.4","important":true}"#);
        let d = Some(dir.path());
        let source = dir.path().join("source");
        fs::create_dir_all(&source).unwrap();
        let good = r#"{"formatVersion":1,"uid":"org.example.thing","name":"Thing","version":"2","+libraries":[]}"#;
        fs::write(source.join("thing.json"), good).unwrap();
        // Not JSON: named after the file, copied all the same (`createErrorVersionFile`).
        fs::write(source.join("broken.thing.json"), "{ nope").unwrap();
        fs::write(source.join("evil.json"), r#"{"uid":"../../evil","name":"Evil"}"#).unwrap();
        // Already a component: the file customises it.
        fs::write(source.join("mc.json"), r#"{"formatVersion":1,"uid":"net.minecraft","name":"Minecraft","version":"1.21.4"}"#).unwrap();
        let files = ["thing.json", "broken.thing.json", "evil.json", "mc.json"].map(|f| source.join(f));
        let failed = import_components(d, "a", &files).unwrap();
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert!(failed[0].contains("\"../../evil\" is not a valid uid"), "{failed:?}");
        assert_eq!(fs::read_to_string(root.join("patches/org.example.thing.json")).unwrap(), good);
        assert_eq!(fs::read_to_string(root.join("patches/broken.thing.json")).unwrap(), "{ nope");
        assert!(!dir.path().join("evil.json").exists() && !root.join("evil.json").exists());
        let rows = list(d, "a").unwrap();
        let shown: Vec<_> = rows.iter().map(|c| (c.uid.as_str(), c.name.as_str(), c.version.as_str())).collect();
        assert_eq!(shown, [
            ("net.minecraft", "Minecraft", "1.21.4 (Custom)"),
            ("org.example.thing", "Thing", "2 (Custom)"),
            ("broken.thing", "broken.thing", " (Custom)"),
        ]);
        // `QFile::copy` does not replace a file.
        let again = import_components(d, "a", &files[..1]).unwrap();
        assert!(again[0].contains("already exists"), "{again:?}");
        assert_eq!(list(d, "a").unwrap().len(), 3);

        assert_eq!(patch_file(d, "a", "org.example.thing").unwrap(), Some(root.join("patches/org.example.thing.json")));
        remove(d, "a", "org.example.thing").unwrap();
        assert!(patch_file(d, "a", "org.example.thing").is_err());
        revert(d, "a", "net.minecraft").unwrap();
        assert_eq!(patch_file(d, "a", "net.minecraft").unwrap(), None);
        assert_eq!(json_editor(d).unwrap(), None);
    }

    /// Serves `body` for every request; returns the base URL and the requested paths.
    async fn serve(body: &'static [u8]) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = log.clone();
        tokio::spawn(async move {
            loop {
                let (socket, _) = listener.accept().await.unwrap();
                let mut socket = tokio::io::BufReader::new(socket);
                let mut line = String::new();
                socket.read_line(&mut line).await.unwrap();
                seen.lock().unwrap().push(line.split(' ').nth(1).unwrap_or_default().to_owned());
                let mut header = String::new();
                while socket.read_line(&mut header).await.unwrap() > 2 {
                    header.clear();
                }
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = socket.write_all(&[head.as_bytes(), body].concat()).await;
            }
        });
        (base, log)
    }

    #[tokio::test]
    async fn download_all_updates_the_game_files_without_a_launch() {
        const JAR: &[u8] = b"library";
        let (dir, root) = instance(r#"{"uid":"net.minecraft","version":"1.21.4","important":true}"#);
        let d = Some(dir.path());
        let (base, log) = serve(JAR).await;
        let sha1 = bora_net::checksum::digest_hex(bora_net::Algorithm::Sha1, JAR);
        fs::create_dir_all(root.join("patches")).unwrap();
        let patch = format!(
            r#"{{"formatVersion":1,"uid":"net.minecraft","name":"Minecraft","version":"1.21.4","mainClass":"Main","libraries":[{{"name":"com.example:lib:1","downloads":{{"artifact":{{"path":"com/example/lib/1/lib-1.jar","url":"{base}/lib.jar","sha1":"{sha1}","size":{}}}}}}}]}}"#,
            JAR.len()
        );
        fs::write(root.join("patches/net.minecraft.json"), patch).unwrap();
        fs::write(dir.path().join("prismlauncher.cfg"), "[General]\nConfigVersion=1.3\nNetworkRetryLimit=0\n").unwrap();

        // `anyAccountIsValid`
        let said = std::sync::Mutex::new(Vec::new());
        let say = |line: String| said.lock().unwrap().push(line);
        let refused = download_all(d, "a", &say).await.unwrap_err();
        assert!(format!("{refused}").starts_with("Cannot download Minecraft or update instances unless you have at least one account added."));
        let accounts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/prism-12/vanilla-1.7.10/after/accounts.json");
        fs::copy(accounts, dir.path().join(bora_auth::store::FILE_NAME)).unwrap();

        download_all(d, "a", &say).await.unwrap();
        assert_eq!(fs::read(dir.path().join("libraries/com/example/lib/1/lib-1.jar")).unwrap(), JAR);
        assert!(root.join("minecraft").is_dir(), "FoldersTask");
        assert_eq!(*log.lock().unwrap(), ["/lib.jar"]);
        assert_eq!(said.lock().unwrap().last().map(String::as_str), Some("Downloaded everything"));
    }
}
