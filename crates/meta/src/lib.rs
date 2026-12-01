//! Prism Launcher 12.0.0 meta formats and launch-profile assembly.
//!
//! | Module | Prism source |
//! |---|---|
//! | [`version`] | `Version.cpp` (FlexVer-like comparison) |
//! | [`gradle`] | `minecraft/GradleSpecifier.h` |
//! | [`runtime`] | `RuntimeContext.h`, `minecraft/Rule.cpp` |
//! | [`library`] | `minecraft/Library.cpp`, `MojangVersionFormat.cpp`, `OneSixVersionFormat.cpp` (libraries) |
//! | [`version_file`] | `minecraft/VersionFile.cpp`, `OneSixVersionFormat.cpp`, `MojangVersionFormat.cpp` |
//! | [`profile`] | `minecraft/LaunchProfile.cpp`, `MinecraftInstance::getClassPath/getNativeJars` |
//! | [`instance_profile`] | `PackProfile`/`Component`: component order, patches vs meta files |

pub mod gradle;
pub mod index;
pub mod instance_profile;
pub mod json;
pub mod library;
pub mod profile;
pub mod resolve;
pub mod runtime;
pub mod version;
pub mod version_file;

pub use profile::LaunchProfile;
pub use runtime::RuntimeContext;
pub use version_file::VersionFile;

/// `ProblemSeverity`
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum ProblemSeverity {
    #[default]
    None,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub severity: ProblemSeverity,
    pub message: String,
}
