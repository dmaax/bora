//! Port of Prism 12.0.0's vanilla instance creation
//! (`minecraft/VanillaInstanceCreationTask.cpp` + `InstanceList.cpp`'s
//! staging/commit): build the instance in a staging folder under the data
//! root, then move it into `instances/`.
//!
//! Staging layout (`InstanceList::getStagedInstancePath`): the data root's
//! `.staging`-style temp dir; on failure the folder is deleted again
//! (`childFailed`/`childAborted`). Commit (`commitStagedInstance`) moves the
//! staging folder to `instances/<id>` and records the group.
//!
//! The `instance.cfg` written here goes through the same settings machinery
//! as a loaded instance, so the file is byte-compatible with Prism's
//! (verified against the oracle fixtures by the existing tests).

use std::path::{Path, PathBuf};

use crate::managed::ManagedPack;

/// What a created instance starts as (`VanillaCreationTask`).
#[derive(Debug, Clone)]
pub struct VanillaCreate {
    /// `net.minecraft` version, e.g. `1.21.4` (always `important`).
    pub minecraft_version: String,
    /// Optional loader component (`net.fabricmc.fabric-loader`, …) and
    /// version.
    pub loader: Option<(String, String)>,
    /// Display name (`setName`).
    pub name: String,
    /// Icon key (`setIconKey`), default `default`.
    pub icon_key: String,
    /// Group to record in `instgroups.json` on commit.
    pub group: Option<String>,
    /// The modpack it comes from.
    pub managed: Option<ManagedPack>,
}

/// Staging + commit of a vanilla instance (`InstanceList::addInstance`
/// around `VanillaCreationTask::executeTask`).
///
/// * `data_root` — the launcher data dir (`instances/` lives there)
/// * `id` — the folder name the instance commits as
///
/// Returns the committed instance dir.
pub fn create_vanilla(data_root: &Path, id: &str, create: &VanillaCreate) -> Result<PathBuf, CreateError> {
    Staging::new(data_root)?.commit(id, create)
}

/// The folder for an instance of this name, if it is free.
pub fn folder_name(name: &str) -> String {
    let clean: String = name.chars().map(|c| if c.is_control() || "<>:\"|?*!\\/".contains(c) { '-' } else { c }).collect();
    match clean.trim().trim_start_matches('.') {
        "" => "instance".to_owned(),
        base => base.to_owned(),
    }
}

/// `FS::DirNameFromString`: an unused name in `parent`.
pub fn free_name(parent: &Path, name: &str) -> String {
    let base = folder_name(name);
    let mut free = base.clone();
    for n in 1.. {
        if !parent.join(&free).exists() {
            break;
        }
        free = format!("{base}({n})");
    }
    free
}

/// An instance being built; deleted on drop unless committed.
#[derive(Debug)]
pub struct Staging {
    data_root: PathBuf,
    path: PathBuf,
}

impl Staging {
    pub fn new(data_root: &Path) -> Result<Staging, CreateError> {
        let key = bora_config::create_instance_uuid().map_err(std::io::Error::other)?;
        let path = data_root.join(".staging").join(key);
        std::fs::create_dir_all(&path)?;
        Ok(Staging { data_root: data_root.to_owned(), path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// An unused folder name for this instance name.
    pub fn free_id(&self, name: &str) -> String {
        free_name(&self.data_root.join("instances"), name)
    }

    /// Writes the instance's files and moves it to `instances/<id>`.
    pub fn commit(self, id: &str, create: &VanillaCreate) -> Result<PathBuf, CreateError> {
        self.target(id)?;
        build_staged(&self.path, create)?;
        self.place(id, create.group.as_deref())
    }

    fn target(&self, id: &str) -> Result<PathBuf, CreateError> {
        if id.is_empty() || id.contains('/') || id.contains('\\') || id == "." || id == ".." {
            return Err(CreateError::BadId(id.to_owned()));
        }
        let target = self.data_root.join("instances").join(id);
        if target.exists() {
            return Err(CreateError::Exists(target));
        }
        Ok(target)
    }

    /// Moves the finished instance to `instances/<id>`.
    pub fn place(self, id: &str, group: Option<&str>) -> Result<PathBuf, CreateError> {
        let target = self.target(id)?;
        let instances = self.data_root.join("instances");
        std::fs::create_dir_all(&instances)?;
        // commitStagedInstance; its retries only handle antivirus locks on Windows.
        std::fs::rename(&self.path, &target)?;
        if let Some(group) = group {
            let (mut groups, _src) = crate::groups::GroupList::load(&self.data_root, &instances)?;
            groups.groups.entry(group.to_owned()).or_default().instances.insert(id.to_owned());
            bora_config::fsx::atomic_write(&crate::groups::GroupList::path(&self.data_root), &groups.to_bytes())?;
        }
        Ok(target)
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// The staged build itself: `instance.cfg` + `mmc-pack.json`.
fn build_staged(staging: &Path, create: &VanillaCreate) -> Result<(), CreateError> {
    use bora_config::{Flavor, InstanceSettings, SettingsFile};

    // instance.cfg — written through the settings machinery (ConfigVersion,
    // InstanceType, name, iconKey), matching BaseInstance's registrations.
    let cfg_path = staging.join("instance.cfg");
    let mut inst = InstanceSettings::new(SettingsFile::load(&cfg_path, Flavor::native())?);
    let mut global = default_global(staging)?;
    // `std::make_unique<MinecraftInstance>(…)` in `VanillaCreationTask::executeTask`:
    // uuid and InstanceType, as for imports (oracle technic-import).
    construct_minecraft_instance(&mut inst, &mut global)?;

    inst.set("name", create.name.as_str(), &mut global)?;
    inst.set("iconKey", create.icon_key.as_str(), &mut global)?;
    if let Some(pack) = &create.managed {
        crate::managed::set(&mut inst, pack, &mut global)?;
    }
    drop(global);

    // mmc-pack.json — buildingFromScratch + setComponentVersion("net.minecraft",
    // version, important=true) + the optional loader.
    let mut pack = crate::pack::PackProfileFile { components: Vec::new() };
    pack.components.push(crate::pack::ComponentEntry {
        uid: "net.minecraft".into(),
        version: create.minecraft_version.clone(),
        important: true,
        ..Default::default()
    });
    if let Some((loader_uid, loader_version)) = &create.loader {
        pack.components.push(crate::pack::ComponentEntry {
            uid: loader_uid.clone(),
            version: loader_version.clone(),
            ..Default::default()
        });
    }
    let pack_path = staging.join("mmc-pack.json");
    bora_config::fsx::atomic_write(&pack_path, &pack.to_bytes()).map_err(CreateError::Io)?;
    Ok(())
}

/// What constructing a `MinecraftInstance` on a staged `instance.cfg` writes:
/// `BaseInstance`'s constructor gives it a `uuid` when it has none
/// (`BaseInstance.cpp:89-96`), `MinecraftInstance`'s sets `InstanceType` to
/// `OneSix` (`MinecraftInstance.cpp:250`).
pub fn construct_minecraft_instance(inst: &mut bora_config::InstanceSettings, global: &mut bora_config::GlobalSettings) -> Result<(), CreateError> {
    if inst.get("uuid", global)?.to_qstring().is_empty() {
        let uuid = bora_config::create_instance_uuid().map_err(std::io::Error::other)?;
        inst.set("uuid", uuid, global)?;
    }
    if inst.get("InstanceType", global)?.to_qstring() != "OneSix" {
        inst.set("InstanceType", "OneSix", global)?;
    }
    Ok(())
}

/// A minimal global settings object for the staged instance.cfg writes.
/// The vanilla-create path in Prism creates the instance against the
/// application's global settings; the only values written here (name,
/// iconKey) are local, so a default global suffices — and `instance.cfg`
/// round-trips through the oracle-verified machinery either way.
pub fn default_global(missing_dir: &Path) -> Result<bora_config::GlobalSettings, CreateError> {
    use bora_config::{DynamicDefaults, Flavor, GlobalSettings, SettingsFile};
    // A missing file loads empty (like Qt); the not-yet-there global cfg
    // inside the data dir is exactly that.
    let file = SettingsFile::load(&missing_dir.join("prismlauncher.cfg"), Flavor::native())?;
    Ok(GlobalSettings::new(
        file,
        DynamicDefaults {
            console_font: "Monospace".into(),
            console_font_size: 11,
            max_mem_alloc: 4096,
            downloads_dir: String::new(),
            auto_java: false,
            jvisualvm_path: String::new(),
        },
    ))
}

#[derive(Debug, thiserror::Error)]
pub enum CreateError {
    #[error("invalid instance id {0:?}")]
    BadId(String),
    #[error("instance already exists: {}", .0.display())]
    Exists(PathBuf),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Ini(#[from] bora_config::IniError),
    #[error(transparent)]
    Settings(#[from] bora_config::SettingsError),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_vanilla_instance() {
        let dir = tempfile::tempdir().unwrap();
        let create = VanillaCreate {
            minecraft_version: "1.21.4".into(),
            loader: None,
            name: "Test 1.21.4".into(),
            icon_key: "default".into(),
            group: Some("Vanilla".into()),
            managed: None,
        };
        let path = create_vanilla(dir.path(), "test", &create).unwrap();
        assert!(path.join("instance.cfg").exists());
        assert!(path.join("mmc-pack.json").exists());
        // MinecraftInstance's constructor: a uuid and InstanceType=OneSix
        let cfg = std::fs::read_to_string(path.join("instance.cfg")).unwrap();
        assert!(cfg.contains("InstanceType=OneSix\n"), "{cfg}");
        let uuid = cfg.lines().find_map(|l| l.strip_prefix("uuid=")).expect("uuid");
        assert_eq!(uuid.len(), 32, "{cfg}");
        let pack = crate::pack::PackProfileFile::parse(&std::fs::read(path.join("mmc-pack.json")).unwrap()).unwrap();
        assert_eq!(pack.components.len(), 1);
        assert_eq!(pack.components[0].uid, "net.minecraft");
        assert_eq!(pack.components[0].version, "1.21.4");
        assert!(pack.components[0].important);
        // group recorded
        let (groups, _) = crate::groups::GroupList::load(dir.path(), &dir.path().join("instances")).unwrap();
        assert!(groups.groups["Vanilla"].instances.contains("test"));
        // visible to discovery
        let found = crate::discovery::discover(&[dir.path().join("instances")]);
        assert!(found.iter().any(|d| d.id == "test"));
    }

    #[test]
    fn creates_with_loader_and_rejects_bad_ids() {
        let dir = tempfile::tempdir().unwrap();
        let create = VanillaCreate {
            minecraft_version: "1.21.1".into(),
            loader: Some(("net.fabricmc.fabric-loader".into(), "0.20.1".into())),
            name: "Fabric".into(),
            icon_key: "default".into(),
            group: None,
            managed: None,
        };
        let path = create_vanilla(dir.path(), "fabric", &create).unwrap();
        let pack = crate::pack::PackProfileFile::parse(&std::fs::read(path.join("mmc-pack.json")).unwrap()).unwrap();
        assert_eq!(pack.components.len(), 2);
        assert_eq!(pack.components[1].uid, "net.fabricmc.fabric-loader");

        // bad ids rejected, nothing created
        for bad in ["", "..", "a/b"] {
            assert!(create_vanilla(dir.path(), bad, &create).is_err());
        }
        // existing id rejected
        assert!(create_vanilla(dir.path(), "fabric", &create).is_err());
        // staging cleaned up on failure
        assert!(std::fs::read_dir(dir.path().join(".staging")).map(|d| d.count() == 0).unwrap_or(true));
    }
}