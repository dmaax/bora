//! Mod platforms: port of Prism 12.0.0 `launcher/modplatform`, Modrinth, Technic and ATLauncher.
//!
//! * [`modrinth`] — API client (`ModrinthAPI.cpp`, `ModrinthPackIndex.cpp`).
//! * [`packwiz`] — `.index/<slug>.pw.toml`, shared with Prism (`Packwiz.cpp`).
//! * [`install`] — dependency resolution and installation
//!   (`GetModDependenciesTask.cpp`, `ResourceDownloadTask.cpp`).
//! * [`mrpack`] — modpacks (`ModrinthInstanceCreationTask.cpp`).
//! * [`packupdate`] — modpack updates.
//! * [`packexport`] — `.mrpack` export (`ModrinthPackExportTask.cpp`).
//! * [`update`] — update check (`ModrinthCheckUpdate.cpp`).
//! * [`technic`] — Technic modpacks (`modplatform/technic/*`).
//! * [`atlauncher`] — ATLauncher modpacks (`modplatform/atlauncher/*`).
//! * [`blocked`] — files to download by hand (`BlockedModsDialog.cpp`).
//! * [`ftb`] — FTB modpacks and FTB App instances (`modplatform/ftb/*`,
//!   `modplatform/import_ftb/*`, `modplatform/legacy_ftb/*`).
//! * [`flame`] — CurseForge (`modplatform/flame/*`, `modplatform/helpers/*`).

pub mod atlauncher;
pub mod blocked;
pub mod flame;
pub mod ftb;
pub mod install;
pub mod modrinth;
pub mod mrpack;
pub mod packexport;
pub mod packupdate;
pub mod packwiz;
pub mod technic;
pub mod update;

pub use install::{Installed, Item, Plan, Target};
pub use update::{Check, Update};
pub use modrinth::{Dependency, Kind, Modrinth, Project, Version};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Network(#[from] bora_net::DownloadError),
    #[error("Modrinth's response could not be understood")]
    Response,
    #[error("CurseForge's response could not be understood")]
    FlameResponse,
    /// `Application::SupportsFlame` is off: no `FlameKeyOverride` and no key
    /// built in (D-049).
    #[error("CurseForge is not available: no CurseForge API key is set (Settings → Services → CurseForge API key)")]
    NoFlameKey,
    #[error("refusing the unsafe file name {0:?}")]
    FileName(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("an update of this modpack was interrupted; the files it had replaced are in {}", .0.display())]
    Interrupted(std::path::PathBuf),
    #[error("invalid modpack: {0}")]
    Pack(String),
    #[error(transparent)]
    Create(#[from] bora_instance::create::CreateError),
}

/// `ModPlatform::ResourceProvider`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum Provider {
    #[default]
    Modrinth,
    Flame,
}

impl Provider {
    /// `ProviderCapabilities::name`: the key in packwiz `update` tables.
    pub fn name(self) -> &'static str {
        match self {
            Provider::Modrinth => "modrinth",
            Provider::Flame => "curseforge",
        }
    }

    /// `ProviderCapabilities::readableName`
    pub fn label(self) -> &'static str {
        match self {
            Provider::Modrinth => "Modrinth",
            Provider::Flame => "CurseForge",
        }
    }
}

/// `ModPlatform::loaderList` order (the ones Modrinth versions are parsed for).
const LOADERS: [&str; 6] = ["neoforge", "forge", "cauldron", "liteloader", "quilt", "fabric"];

/// `PackProfile::getSupportedModLoaders` for the enabled component uids.
pub fn supported_loaders<'a>(uids: impl IntoIterator<Item = &'a str>, minecraft: &str) -> Vec<&'static str> {
    let mut out: Vec<&str> = uids
        .into_iter()
        .filter_map(|uid| match uid {
            "net.neoforged" => Some("neoforge"),
            "net.minecraftforge" => Some("forge"),
            "net.fabricmc.fabric-loader" => Some("fabric"),
            "org.quiltmc.quilt-loader" => Some("quilt"),
            "com.mumfrey.liteloader" => Some("liteloader"),
            _ => None,
        })
        .collect();
    if out.contains(&"quilt") && !out.contains(&"fabric") {
        out.push("fabric");
    }
    if minecraft == "1.20.1" && out.contains(&"neoforge") && !out.contains(&"forge") {
        out.push("forge");
    }
    out
}

/// `RemoveInvalidPathChars`
fn clean(name: &str) -> String {
    name.chars().map(|c| if c.is_control() || "<>:\"|?*!".contains(c) { '-' } else { c }).collect()
}

/// A name from the network used as a file name. Prism's `RemoveInvalidPathChars`
/// keeps path separators, so those are refused here (D-018).
fn safe_file_name(name: &str) -> Result<String, Error> {
    let clean = clean(name);
    if clean.is_empty() || clean.starts_with('.') || clean.contains(['/', '\\']) {
        return Err(Error::FileName(name.to_owned()));
    }
    Ok(clean)
}
