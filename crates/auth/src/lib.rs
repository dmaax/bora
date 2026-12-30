//! Microsoft accounts: port of Prism 12.0.0 `launcher/minecraft/auth`.
//!
//! * [`data`] — `AccountData` and its `accounts.json` v3 form.
//! * [`flow`] — device-code login and silent refresh (`AuthFlow`, `steps/*`).
//! * [`store`] — our own account list, secrets in the OS keychain (D-008, D-016),
//!   imported from Prism's `accounts.json` (D-050).
//! * [`services`] — profile setup, skin and cape changes.

pub mod data;
pub mod flow;
mod parsers;
pub mod services;
pub mod store;

pub use data::{Account, AccountType};
pub use flow::{AuthError, AuthFlow, DeviceCode, Failure};
pub use services::{NameStatus, ServiceError, valid_profile_name};
pub use store::{AccountStore, Keychain, SecretStore, StoreError};

/// `Application::getMSAClientID`: the user's override, else our build-time ID.
/// `None` means Microsoft login is not configured (D-007: Prism's is never used).
pub fn msa_client_id(setting_override: &str) -> Option<String> {
    [setting_override, option_env!("BORA_MSA_CLIENT_ID").unwrap_or_default()].into_iter().find(|s| !s.is_empty()).map(str::to_owned)
}
