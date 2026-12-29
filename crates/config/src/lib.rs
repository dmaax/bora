//! Prism Launcher compatible configuration layer.
//!
//! * [`inifile`] — Prism's `INIFile` (QSettings INI + MultiMC legacy format,
//!   ConfigVersion migrations).
//! * [`catalog`] — every global and instance setting Prism 12.0.0 registers.
//! * [`store`] — `SettingsObject` semantics: synonyms, defaults, override and
//!   passthrough settings, save-on-change.

pub mod catalog;
pub mod fsx;
pub mod inifile;
mod qjson;
pub mod store;

pub use inifile::{IniError, IniFile, LoadedFormat};
pub use bora_qsettings::{Flavor, Value};
pub use store::{create_instance_uuid, DynamicDefaults, GlobalSettings, InstanceSettings, SettingsError, SettingsFile, Var};
