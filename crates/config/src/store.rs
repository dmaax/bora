//! Port of Prism's `SettingsObject`/`INISettingsObject`/`Setting`/`OverrideSetting`/
//! `PassthroughSetting` semantics.

use std::path::{Path, PathBuf};

use bora_qsettings::{qstring_to_bool, qstring_to_int, Flavor, Value};

use crate::catalog::{self, DefaultValue, DynamicDefault, InstanceSettingKind};
use crate::inifile::{IniError, IniFile};

/// A setting value as Prism's `QVariant` would hold it.
#[derive(Debug, Clone, PartialEq)]
pub enum Var {
    Invalid,
    Str(String),
    Int(i64),
    Bool(bool),
    /// Value read from an INI file.
    Ini(Value),
}

impl Var {
    pub fn is_valid(&self) -> bool {
        !matches!(self, Var::Invalid | Var::Ini(Value::Invalid))
    }

    /// `QVariant::toString()`
    pub fn to_qstring(&self) -> String {
        match self {
            Var::Invalid => String::new(),
            Var::Str(s) => s.clone(),
            Var::Int(i) => i.to_string(),
            Var::Bool(b) => if *b { "true" } else { "false" }.to_owned(),
            Var::Ini(Value::List(items)) if items.len() == 1 => items[0].to_qstring(),
            Var::Ini(v) => v.to_qstring(),
        }
    }

    /// `QVariant::toBool()`
    pub fn to_bool(&self) -> bool {
        match self {
            Var::Invalid => false,
            Var::Bool(b) => *b,
            Var::Int(i) => *i != 0,
            Var::Str(s) => qstring_to_bool(s),
            Var::Ini(Value::String(s)) => qstring_to_bool(s),
            Var::Ini(Value::ByteArray(b)) => qstring_to_bool(&String::from_utf8_lossy(b)),
            Var::Ini(_) => false,
        }
    }

    /// `QVariant::toInt()`
    pub fn to_int(&self) -> i64 {
        match self {
            Var::Invalid => 0,
            Var::Bool(b) => *b as i64,
            Var::Int(i) => *i,
            Var::Str(s) => qstring_to_int(s) as i64,
            Var::Ini(Value::String(s)) => qstring_to_int(s) as i64,
            Var::Ini(_) => 0,
        }
    }

    fn into_ini(self) -> Value {
        match self {
            Var::Invalid => Value::Invalid,
            Var::Str(s) => Value::String(s),
            Var::Int(i) => Value::String(i.to_string()),
            Var::Bool(b) => Value::String(if b { "true" } else { "false" }.into()),
            Var::Ini(v) => v,
        }
    }
}

impl From<&str> for Var {
    fn from(s: &str) -> Self {
        Var::Str(s.to_owned())
    }
}
impl From<String> for Var {
    fn from(s: String) -> Self {
        Var::Str(s)
    }
}
impl From<bool> for Var {
    fn from(b: bool) -> Self {
        Var::Bool(b)
    }
}
impl From<i64> for Var {
    fn from(i: i64) -> Self {
        Var::Int(i)
    }
}

/// Values for defaults that Prism computes at startup.
#[derive(Debug, Clone)]
pub struct DynamicDefaults {
    pub console_font: String,
    pub console_font_size: i64,
    pub max_mem_alloc: i64,
    pub downloads_dir: String,
    pub auto_java: bool,
    pub jvisualvm_path: String,
}

impl DynamicDefaults {
    /// `SysInfo::defaultMaxJvmMem`
    pub fn max_jvm_mem_for(total_ram_mib: u64) -> i64 {
        if (total_ram_mib as f64) < 4096.0 * 1.5 { (total_ram_mib as f64 / 1.5) as i64 } else { 4096 }
    }

    fn resolve(&self, d: DynamicDefault) -> Var {
        match d {
            DynamicDefault::ConsoleFont => Var::Str(self.console_font.clone()),
            DynamicDefault::ConsoleFontSize => Var::Int(self.console_font_size),
            DynamicDefault::MaxMemAlloc => Var::Int(self.max_mem_alloc),
            DynamicDefault::DownloadsDir => Var::Str(self.downloads_dir.clone()),
            DynamicDefault::AutoJava => Var::Bool(self.auto_java),
            DynamicDefault::JVisualVMPath => Var::Str(self.jvisualvm_path.clone()),
        }
    }
}

fn default_var(d: &DefaultValue, dynamic: &DynamicDefaults) -> Var {
    match d {
        DefaultValue::Str(s) => Var::Str((*s).to_owned()),
        DefaultValue::Int(i) => Var::Int(*i),
        DefaultValue::Bool(b) => Var::Bool(*b),
        DefaultValue::Dynamic(x) => dynamic.resolve(*x),
        DefaultValue::None => Var::Invalid,
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error(transparent)]
    Ini(#[from] IniError),
    #[error("unknown setting {0}")]
    Unknown(String),
}

/// `Setting::set`'s change check: the value only reaches the file when it
/// differs from what is stored (`if (value != currentValue) emit …`).
///
/// The stored side is the raw INI value of the first present synonym
/// (`retrieve()`); an `@Invalid()` stored value acts like a missing one
/// because `Setting::get` falls back to the default. We compare the values
/// in the form QSettings would write them, which is exact for every type
/// Prism stores in these files (string/bool/int round-trip identically) and
/// decides only *whether* the key is written, never the bytes (a save always
/// rewrites the whole file). A missing/invalid stored value with an invalid
/// new value fires no change, matching `QVariant(invalid) == QVariant(invalid)`.
fn setting_changed(new: &Var, stored: Option<&Value>) -> bool {
    match stored {
        None => new.is_valid(),
        Some(v) if !v.is_valid() => new.is_valid(),
        // `changeSetting`'s invalid path removes all synonyms.
        Some(_) if !new.is_valid() => true,
        Some(v) => *v != new.clone().into_ini(),
    }
}

/// `BaseInstance::regenerateUuid` — `QUuid::createUuid().toString(QUuid::Id128)`:
/// 32 lowercase hex characters, with the RFC 4122 v4 version/variant bits set
/// (visible in the oracle fixtures, e.g. `…4b47b6…`).
pub fn create_instance_uuid() -> Result<String, getrandom::Error> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes)?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40; // version 4
    bytes[8] = (bytes[8] & 0x3f) | 0x80; // variant DCE
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// `INISettingsObject`: an INI file plus save-on-change.
#[derive(Debug)]
pub struct SettingsFile {
    path: PathBuf,
    ini: IniFile,
    suspend_save: bool,
    dirty: bool,
}

impl SettingsFile {
    pub fn load(path: &Path, flavor: Flavor) -> Result<Self, IniError> {
        Ok(SettingsFile { path: path.to_owned(), ini: IniFile::load_file(path, flavor)?, suspend_save: false, dirty: false })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn ini(&self) -> &IniFile {
        &self.ini
    }

    /// `retrieveValue`: first synonym present.
    fn retrieve(&self, keys: &[&str]) -> Option<Value> {
        keys.iter().find_map(|k| self.ini.get(k).cloned())
    }

    /// `changeSetting`
    fn change(&mut self, keys: &[&str], value: Value) -> Result<(), IniError> {
        if value.is_valid() {
            self.ini.set(keys[0], value);
            for k in &keys[1..] {
                self.ini.remove(k);
            }
        } else {
            for k in keys {
                self.ini.remove(k);
            }
        }
        self.do_save()
    }

    /// `resetSetting`
    fn reset(&mut self, keys: &[&str]) -> Result<(), IniError> {
        for k in keys {
            self.ini.remove(k);
        }
        self.do_save()
    }

    fn do_save(&mut self) -> Result<(), IniError> {
        if self.suspend_save {
            self.dirty = true;
            Ok(())
        } else {
            self.ini.save_file(&self.path)
        }
    }

    /// `suspendSave`/`resumeSave` batching.
    pub fn batch<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> Result<R, IniError> {
        let prev = self.suspend_save;
        self.suspend_save = true;
        let r = f(self);
        self.suspend_save = prev;
        if !prev && std::mem::take(&mut self.dirty) {
            self.ini.save_file(&self.path)?;
        }
        Ok(r)
    }
}

/// Global settings (`prismlauncher.cfg`).
#[derive(Debug)]
pub struct GlobalSettings {
    pub file: SettingsFile,
    pub dynamic: DynamicDefaults,
}

impl GlobalSettings {
    pub fn new(file: SettingsFile, dynamic: DynamicDefaults) -> Self {
        GlobalSettings { file, dynamic }
    }

    fn def(id: &str) -> Result<&'static catalog::GlobalSetting, SettingsError> {
        catalog::global(id).ok_or_else(|| SettingsError::Unknown(id.to_owned()))
    }

    pub fn default_of(&self, id: &str) -> Result<Var, SettingsError> {
        Ok(default_var(&Self::def(id)?.default, &self.dynamic))
    }

    /// `Setting::get`
    pub fn get(&self, id: &str) -> Result<Var, SettingsError> {
        let def = Self::def(id)?;
        Ok(match self.file.retrieve(def.keys) {
            Some(v) if v.is_valid() => Var::Ini(v),
            _ => default_var(&def.default, &self.dynamic),
        })
    }

    /// `Setting::set` — only writes when the stored value differs.
    pub fn set(&mut self, id: &str, value: impl Into<Var>) -> Result<(), SettingsError> {
        let def = Self::def(id)?;
        let value = value.into();
        if setting_changed(&value, self.file.retrieve(def.keys).as_ref()) {
            self.file.change(def.keys, value.into_ini())?;
        }
        Ok(())
    }

    pub fn reset(&mut self, id: &str) -> Result<(), SettingsError> {
        let def = Self::def(id)?;
        self.file.reset(def.keys)?;
        Ok(())
    }
}

/// Settings of one instance (`instance.cfg`), layered over the global settings.
#[derive(Debug)]
pub struct InstanceSettings {
    pub file: SettingsFile,
}

impl InstanceSettings {
    pub fn new(file: SettingsFile) -> Self {
        InstanceSettings { file }
    }

    fn def(id: &str) -> Result<&'static catalog::InstanceSetting, SettingsError> {
        catalog::instance(id).ok_or_else(|| SettingsError::Unknown(id.to_owned()))
    }

    fn keys_of(kind: &InstanceSettingKind) -> &'static [&'static str] {
        match kind {
            InstanceSettingKind::Local { keys, .. } => keys,
            InstanceSettingKind::Override { global, .. } | InstanceSettingKind::Passthrough { global, .. } => {
                catalog::global(global).map(|g| g.keys).unwrap_or(&[])
            }
        }
    }

    fn local_raw(&self, kind: &InstanceSettingKind) -> Option<Value> {
        self.file.retrieve(Self::keys_of(kind)).filter(Value::is_valid)
    }

    fn gate_on(&self, gate: &str, global: &GlobalSettings) -> bool {
        self.get(gate, global).map(|v| v.to_bool()).unwrap_or(false)
    }

    /// `Setting::defValue` of the instance setting.
    pub fn default_of(&self, id: &str, global: &GlobalSettings) -> Result<Var, SettingsError> {
        let def = Self::def(id)?;
        Ok(match &def.kind {
            InstanceSettingKind::Local { default, .. } => default_var(default, &global.dynamic),
            InstanceSettingKind::Override { global: g, .. } => global.get(g)?,
            InstanceSettingKind::Passthrough { global: g, gate } => {
                if gate.is_some_and(|gate| self.gate_on(gate, global)) {
                    global.get(g)?
                } else {
                    global.default_of(g)?
                }
            }
        })
    }

    /// Effective value (`Setting::get` / `OverrideSetting::get` / `PassthroughSetting::get`).
    pub fn get(&self, id: &str, global: &GlobalSettings) -> Result<Var, SettingsError> {
        let def = Self::def(id)?;
        match &def.kind {
            InstanceSettingKind::Local { default, .. } => Ok(match self.local_raw(&def.kind) {
                Some(v) => Var::Ini(v),
                None => default_var(default, &global.dynamic),
            }),
            InstanceSettingKind::Override { global: g, gate } => {
                if self.gate_on(gate, global) {
                    Ok(match self.local_raw(&def.kind) {
                        Some(v) => Var::Ini(v),
                        None => global.get(g)?,
                    })
                } else {
                    global.get(g)
                }
            }
            InstanceSettingKind::Passthrough { global: g, gate } => {
                let overriding = gate.is_some_and(|gate| self.gate_on(gate, global));
                if overriding {
                    Ok(match self.local_raw(&def.kind) {
                        Some(v) => Var::Ini(v),
                        None => global.get(g)?,
                    })
                } else {
                    global.get(g)
                }
            }
        }
    }

    /// `Setting::set`. Passthrough settings also write the global value, like Prism.
    pub fn set(&mut self, id: &str, value: impl Into<Var>, global: &mut GlobalSettings) -> Result<(), SettingsError> {
        let def = Self::def(id)?;
        let value = value.into();
        match &def.kind {
            InstanceSettingKind::Local { keys, .. } => {
                if setting_changed(&value, self.file.retrieve(keys).as_ref()) {
                    self.file.change(keys, value.into_ini())?;
                }
            }
            InstanceSettingKind::Override { .. } => {
                let keys = Self::keys_of(&def.kind);
                if setting_changed(&value, self.file.retrieve(keys).as_ref()) {
                    self.file.change(keys, value.into_ini())?;
                }
            }
            InstanceSettingKind::Passthrough { global: g, gate } => {
                // `PassthroughSetting::set`: own value while overriding (checked
                // against the instance file), then `m_other->set` (checked
                // against the global file inside `GlobalSettings::set`).
                if gate.is_some_and(|gate| self.gate_on(gate, global)) {
                    let keys = Self::keys_of(&def.kind);
                    if setting_changed(&value, self.file.retrieve(keys).as_ref()) {
                        self.file.change(keys, value.clone().into_ini())?;
                    }
                }
                global.set(g, value)?;
            }
        }
        Ok(())
    }

    /// `BaseInstance::reloadSettings` — `SettingsObject::reload()` re-`set()`s
    /// every registered setting to its resolved value. This materialises
    /// inherited global values and defaults into `instance.cfg` (and, for
    /// passthrough settings, into `prismlauncher.cfg`): what Prism does through
    /// `LaunchController::launchInstance` before creating the launch task, and
    /// the reason a freshly launched instance gains ~80 keys.
    ///
    /// Prism iterates its settings `QMap` (id order) while we use registration
    /// order; the resulting files are identical because every save rewrites the
    /// whole file and no materialised value feeds back into another setting's
    /// resolution (gates keep their stored or default value either way).
    pub fn reload(&mut self, global: &mut GlobalSettings) -> Result<(), SettingsError> {
        for setting in catalog::INSTANCE {
            let value = self.get(setting.id, global)?;
            self.set(setting.id, value, global)?;
        }
        Ok(())
    }

    /// `Setting::reset`. Passthrough resets also reset the global value, like Prism.
    pub fn reset(&mut self, id: &str, global: &mut GlobalSettings) -> Result<(), SettingsError> {
        let def = Self::def(id)?;
        match &def.kind {
            InstanceSettingKind::Passthrough { global: g, gate } => {
                if gate.is_some_and(|gate| self.gate_on(gate, global)) {
                    self.file.reset(Self::keys_of(&def.kind))?;
                }
                global.reset(g)?;
            }
            kind => self.file.reset(Self::keys_of(kind))?,
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dyn_defaults() -> DynamicDefaults {
        DynamicDefaults {
            console_font: "Monospace".into(),
            console_font_size: 11,
            max_mem_alloc: 4096,
            downloads_dir: "/home/u/Downloads".into(),
            auto_java: true,
            jvisualvm_path: String::new(),
        }
    }

    fn setup(global_cfg: &str, inst_cfg: &str) -> (tempfile::TempDir, GlobalSettings, InstanceSettings) {
        let dir = tempfile::tempdir().unwrap();
        let g = dir.path().join("prismlauncher.cfg");
        let i = dir.path().join("instance.cfg");
        std::fs::write(&g, global_cfg).unwrap();
        std::fs::write(&i, inst_cfg).unwrap();
        let global = GlobalSettings::new(SettingsFile::load(&g, Flavor::Unix).unwrap(), dyn_defaults());
        let inst = InstanceSettings::new(SettingsFile::load(&i, Flavor::Unix).unwrap());
        (dir, global, inst)
    }

    #[test]
    fn synonyms_read_and_cleanup() {
        let (_d, mut g, _i) = setup("[General]\nConfigVersion=1.3\nMCWindowWidth=1000\n", "");
        assert_eq!(g.get("MinecraftWinWidth").unwrap().to_int(), 1000);
        g.set("MinecraftWinWidth", 1280i64).unwrap();
        let text = std::fs::read_to_string(g.file.path()).unwrap();
        assert!(text.contains("MinecraftWinWidth=1280"));
        assert!(!text.contains("MCWindowWidth"));
    }

    #[test]
    fn override_gate() {
        let (_d, g, i) = setup(
            "[General]\nConfigVersion=1.3\nMaxMemAlloc=2048\n",
            "[General]\nConfigVersion=1.3\nMaxMemAlloc=8192\nOverrideMemory=false\n",
        );
        assert_eq!(i.get("MaxMemAlloc", &g).unwrap().to_int(), 2048);
        let (_d, g, i) = setup(
            "[General]\nConfigVersion=1.3\nMaxMemAlloc=2048\n",
            "[General]\nConfigVersion=1.3\nMaxMemAlloc=8192\nOverrideMemory=true\n",
        );
        assert_eq!(i.get("MaxMemAlloc", &g).unwrap().to_int(), 8192);
        // Gate on but no local value -> global value (OverrideSetting::defValue).
        let (_d, g, i) = setup("[General]\nConfigVersion=1.3\nMinMemAlloc=1024\n", "[General]\nConfigVersion=1.3\nOverrideMemory=true\n");
        assert_eq!(i.get("MinMemAlloc", &g).unwrap().to_int(), 1024);
    }

    #[test]
    fn override_gate_accepts_legacy_synonym() {
        let (_d, g, i) = setup(
            "[General]\nConfigVersion=1.3\nPreLaunchCommand=global\n",
            "[General]\nConfigVersion=1.3\nOverrideLaunchCmd=true\nPreLaunchCmd=local\n",
        );
        assert_eq!(i.get("PreLaunchCommand", &g).unwrap().to_qstring(), "local");
    }

    #[test]
    fn passthrough_writes_global_too() {
        let (_d, mut g, mut i) = setup("[General]\nConfigVersion=1.3\n", "[General]\nConfigVersion=1.3\nOverrideJavaLocation=false\n");
        i.set("JavaVersion", "17.0.2", &mut g).unwrap();
        assert_eq!(g.get("JavaVersion").unwrap().to_qstring(), "17.0.2");
        assert!(!i.file.ini().contains("JavaVersion"));
        assert_eq!(i.get("JavaVersion", &g).unwrap().to_qstring(), "17.0.2");
    }

    #[test]
    fn dynamic_defaults_and_conversions() {
        let (_d, g, i) = setup("", "");
        assert_eq!(g.get("MaxMemAlloc").unwrap().to_int(), 4096);
        assert!(g.get("AutomaticJavaSwitch").unwrap().to_bool());
        assert_eq!(i.get("name", &g).unwrap().to_qstring(), "Unnamed Instance");
        assert_eq!(DynamicDefaults::max_jvm_mem_for(4000), 2666);
        assert_eq!(DynamicDefaults::max_jvm_mem_for(16000), 4096);
    }

    #[test]
    fn unknown_keys_survive_saves() {
        let (_d, mut g, _i) = setup("[General]\nConfigVersion=1.3\nSomeFutureKey=keep me\n\n[UI]\nx=1\n", "");
        g.set("Language", "pt_BR").unwrap();
        let text = std::fs::read_to_string(g.file.path()).unwrap();
        assert!(text.contains("SomeFutureKey=keep me"));
        assert!(text.contains("[UI]\nx=1"));
    }

    #[test]
    fn set_with_unchanged_value_does_not_write() {
        let (_d, mut g, _i) = setup("[General]\nConfigVersion=1.3\nLanguage=en_US\n", "");
        let before = std::fs::read_to_string(g.file.path()).unwrap();
        g.set("Language", "en_US").unwrap();
        let after = std::fs::read_to_string(g.file.path()).unwrap();
        assert_eq!(before, after);
        // Same semantic value in a different representation is also unchanged
        // (QSettings stores everything as strings).
        let (_d, mut g, _i) = setup("[General]\nConfigVersion=1.3\nShowGameTime=true\n", "");
        let before = std::fs::read_to_string(g.file.path()).unwrap();
        g.set("ShowGameTime", true).unwrap();
        assert_eq!(before, std::fs::read_to_string(g.file.path()).unwrap());
    }

    #[test]
    fn reload_materialises_every_registered_setting() {
        // A fresh instance (4 keys) over default globals, like the oracle
        // `vanilla-1.21.4` scenario before launch.
        let (_d, mut g, mut i) = setup("[General]\nJavaPath=/opt/bora/fakejava\n", "[General]\nname=Vanilla\n");
        i.reload(&mut g).unwrap();
        let text = std::fs::read_to_string(i.file.path()).unwrap();
        // Inherited global override value materialised:
        assert!(text.contains("JavaPath=/opt/bora/fakejava\n"));
        // Override defaults materialised:
        assert!(text.contains("OverrideJavaLocation=false\n"));
        assert!(text.contains("PermGen=128\n"));
        assert!(text.contains("Env={}\n"));
        // Passthrough settings stay in the global file only, and their global
        // defaults get materialised there:
        assert!(!text.contains("JavaVersion"));
        assert!(!text.contains("ConsoleMaxLines"));
        assert!(!text.contains("ExportRecommendedRAM"));
        let global_text = std::fs::read_to_string(g.file.path()).unwrap();
        assert!(global_text.contains("ConsoleMaxLines=100000\n"));
        assert!(global_text.contains("ConsoleOverflowStop=true\n"));
    }

    #[test]
    fn reload_keeps_equal_synonym_and_local_values() {
        // Stored value equal to the resolved one must not be rewritten, so a
        // legacy synonym survives materialisation; a different local value
        // under an enabled gate survives untouched.
        let (_d, mut g, mut i) = setup(
            "[General]\nConfigVersion=1.3\nMinecraftWinWidth=1280\n",
            "[General]\nConfigVersion=1.3\nOverrideMemory=true\nMinMemAlloc=3072\nMaxMemAlloc=1024\nMCWindowWidth=1280\n",
        );
        i.reload(&mut g).unwrap();
        let text = std::fs::read_to_string(i.file.path()).unwrap();
        assert!(text.contains("MinMemAlloc=3072\n"));
        assert!(text.contains("MaxMemAlloc=1024\n"));
        assert!(text.contains("MCWindowWidth=1280\n"));
        assert!(!text.contains("MinecraftWinWidth"));
        // A synonym that differs from the resolved value is replaced by the
        // primary key (changeSetting writes the primary and removes synonyms).
        let (_d, mut g, mut i) = setup(
            "[General]\nConfigVersion=1.3\nMinecraftWinWidth=854\n",
            "[General]\nConfigVersion=1.3\nMCWindowWidth=1280\n",
        );
        i.reload(&mut g).unwrap();
        let text = std::fs::read_to_string(i.file.path()).unwrap();
        assert!(text.contains("MinecraftWinWidth=854\n"));
        assert!(!text.contains("MCWindowWidth"));
    }

    #[test]
    fn reload_passthrough_gate_on_propagates_local_to_global() {
        let (_d, mut g, mut i) = setup(
            "[General]\nConfigVersion=1.3\n",
            "[General]\nConfigVersion=1.3\nOverrideJavaLocation=true\nJavaVersion=21.0.5\n",
        );
        i.reload(&mut g).unwrap();
        let global_text = std::fs::read_to_string(g.file.path()).unwrap();
        assert!(global_text.contains("JavaVersion=21.0.5\n"));
        let inst_text = std::fs::read_to_string(i.file.path()).unwrap();
        assert!(inst_text.contains("JavaVersion=21.0.5\n"));
    }

    #[test]
    fn create_instance_uuid_matches_quuid_id128_shape() {
        for _ in 0..16 {
            let u = create_instance_uuid().unwrap();
            assert_eq!(u.len(), 32);
            assert!(u.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
            assert_eq!(&u[12..13], "4"); // version 4 nibble
            let variant = u.as_bytes()[16];
            assert!(variant == b'8' || variant == b'9' || variant == b'a' || variant == b'b');
        }
    }
}
