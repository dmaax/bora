//! The updater (UPD-01, UPD-03, UPD-04), ported from Prism Launcher 12.0.0
//! `launcher/updater/PrismExternalUpdater.*` and `launcher/updater/prismupdater/*`:
//!
//! * [`source`] — where releases come from: a GitHub repository (or any API
//!   that serves GitHub's release format), configured at build time or in
//!   `bora_update.cfg`; there is no default (D-047), Prism's repository is never used.
//! * [`release`] — the GitHub releases JSON, the latest/newer releases, version comparison.
//! * [`assets`] — which release asset fits this platform (portable, AppImage, architecture).
//! * [`fetch`] — the release list (paginated) and asset downloads through `bora-net`.
//! * [`signature`] — minisign Ed25519 signatures with a built-in public key (D-047a).
//! * [`settings`] — `bora_update.cfg`: automatic checks, interval, last check, skipped versions.
//! * [`markers`] — the update lock, success/fail markers, update log, changelog.
//! * [`install`] — backup, unpack, file swap, rollback, AppImage replacement.
//! * [`updater`] — the `bora-updater` program flow (`PrismUpdaterApp`).
//! * [`check`] — the launcher side of a check: run `bora-updater --check-only`,
//!   read its answer, and when to check next (`PrismExternalUpdater`).

pub mod assets;
pub mod check;
pub mod fetch;
pub mod install;
pub mod markers;
pub mod release;
pub mod settings;
pub mod signature;
pub mod source;
pub mod updater;

/// What can go wrong while updating.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("bad release data: {0}")]
    Format(String),
    #[error("network: {0}")]
    Network(String),
    #[error("signature check failed: {0}")]
    Signature(String),
    #[error("{0}")]
    Source(String),
    #[error("I/O: {0}")]
    Io(String),
    #[error("{0}")]
    Refused(String),
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e.to_string())
    }
}

/// The program name of the updater next to the launcher.
pub const UPDATER_BINARY: &str = if cfg!(windows) { "bora-updater.exe" } else { "bora-updater" };
/// The launcher's program name.
pub const LAUNCHER_BINARY: &str = if cfg!(windows) { "bora.exe" } else { "bora" };
