//! Technic modpacks: port of Prism 12.0.0's `modplatform/technic/*`
//! ([`processor`] = `TechnicPackProcessor.cpp`) and of the Technic route of
//! `InstanceImportTask.cpp` (`processTechnic`).

pub mod processor;

use std::path::Path;

use rl_instance::create::Staging;

use crate::Error;
use crate::mrpack::Created;

fn bad(what: impl std::fmt::Display) -> Error {
    Error::Pack(what.to_string())
}

/// What a new instance gets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Request {
    pub name: String,
    /// `default`, or the key of the pack's installed logo.
    pub icon: String,
    pub group: Option<String>,
}

fn finish(staging: Staging, request: &Request, minecraft: &str) -> Result<Created, Error> {
    let icon = if request.icon.is_empty() { "default" } else { request.icon.as_str() };
    processor::process(staging.path(), &request.name, icon, minecraft)?;
    let id = staging.free_id(&request.name);
    staging.place(&id, request.group.as_deref())?;
    Ok(Created { id, name: request.name.clone(), optional: 0 })
}

/// `InstanceImportTask::processTechnic`: a Technic pack from a file or a
/// folder goes into the game folder; its Minecraft version is not known.
pub fn import(data: &Path, source: &rl_instance::import::Source, request: &Request, progress: &mut dyn FnMut(usize, usize)) -> Result<Created, Error> {
    use rl_instance::import::{Source, copy_folder, extract};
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
