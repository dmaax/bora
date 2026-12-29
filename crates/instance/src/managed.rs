//! The `ManagedPack*` settings of an instance created from a modpack.

use std::path::Path;

use bora_config::{Flavor, GlobalSettings, InstanceSettings, SettingsFile};

use crate::create::{CreateError, default_global};

/// `BaseInstance::setManagedPack`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedPack {
    /// `modrinth`
    pub kind: String,
    pub id: String,
    pub name: String,
    pub version_id: String,
    pub version_name: String,
}

fn load(instance: &Path) -> Result<InstanceSettings, CreateError> {
    Ok(InstanceSettings::new(SettingsFile::load(&instance.join("instance.cfg"), Flavor::native())?))
}

/// `BaseInstance::setManagedPack` on settings being written.
pub fn set(inst: &mut InstanceSettings, pack: &ManagedPack, global: &mut GlobalSettings) -> Result<(), CreateError> {
    inst.set("ManagedPack", true, global)?;
    let values = [("Type", &pack.kind), ("ID", &pack.id), ("Name", &pack.name), ("VersionID", &pack.version_id), ("VersionName", &pack.version_name)];
    for (key, value) in values {
        inst.set(&format!("ManagedPack{key}"), value.as_str(), global)?;
    }
    Ok(())
}

/// `None` = not from a modpack, or from one without an id (an imported file).
pub fn read(instance: &Path) -> Result<Option<ManagedPack>, CreateError> {
    let (inst, global) = (load(instance)?, default_global(instance)?);
    let get = |key: &str| inst.get(&format!("ManagedPack{key}"), &global).map(|v| v.to_qstring());
    let pack = ManagedPack { kind: get("Type")?, id: get("ID")?, name: get("Name")?, version_id: get("VersionID")?, version_name: get("VersionName")? };
    Ok(Some(pack).filter(|p| !p.id.is_empty()))
}

/// Records a new version of the pack in `instance.cfg`. The instance is renamed
/// if its name ends with the old version.
pub fn update(instance: &Path, pack: &ManagedPack) -> Result<(), CreateError> {
    let old = read(instance)?.map(|p| p.version_name).unwrap_or_default();
    let (mut inst, mut global) = (load(instance)?, default_global(instance)?);
    let name = inst.get("name", &global)?.to_qstring();
    if let Some(base) = name.strip_suffix(old.as_str()).filter(|_| !old.is_empty()) {
        inst.set("name", format!("{base}{}", pack.version_name), &mut global)?;
    }
    set(&mut inst, pack, &mut global)
}
