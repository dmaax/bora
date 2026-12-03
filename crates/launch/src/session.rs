//! `AuthSession` and `MinecraftAccount::fillSession` / `uuidFromUsername`.

use std::collections::BTreeMap;

use md5::{Digest, Md5};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LaunchMode {
    #[default]
    Normal,
    Offline,
    Demo,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AuthSession {
    pub access_token: String,
    pub player_name: String,
    pub uuid: String,
    /// "msa" / "offline"
    pub user_type: String,
    pub session: String,
    pub launch_mode: LaunchMode,
}

/// Java's `UUID.nameUUIDFromBytes("OfflinePlayer:" + name)`, as 32 hex chars
/// (`QUuid::Id128`).
pub fn offline_uuid(name: &str) -> String {
    let mut d = Md5::digest(format!("OfflinePlayer:{name}").as_bytes());
    d[6] = (d[6] & 0x0f) | 0x30;
    d[8] = (d[8] & 0x3f) | 0x80;
    d.iter().map(|b| format!("{b:02x}")).collect()
}

impl AuthSession {
    /// `fillSession` for an account with the given data.
    pub fn for_account(user_type: &str, access_token: &str, profile_id: &str, profile_name: &str, mode: LaunchMode) -> Self {
        let uuid = if profile_id.is_empty() { offline_uuid(profile_name) } else { profile_id.to_owned() };
        let session = if access_token.is_empty() { "-".to_owned() } else { format!("token:{access_token}:{profile_id}") };
        AuthSession {
            access_token: access_token.to_owned(),
            player_name: profile_name.to_owned(),
            uuid,
            user_type: user_type.to_owned(),
            session,
            launch_mode: mode,
        }
    }

    /// `MakeOffline`
    pub fn make_offline(&mut self, name: &str) {
        self.session = "-".into();
        self.access_token = "0".into();
        self.player_name = name.to_owned();
    }

    /// `MakeDemo`
    pub fn make_demo(&mut self, name: &str, uuid: &str) {
        self.uuid = uuid.to_owned();
        self.session = "-".into();
        self.access_token = "0".into();
        self.player_name = name.to_owned();
        self.launch_mode = LaunchMode::Demo;
    }

    /// `MinecraftInstance::createCensorFilterFromSession`
    pub fn censor_filter(&self) -> BTreeMap<String, &'static str> {
        let mut filter = BTreeMap::new();
        if self.session != "-" {
            filter.insert(self.session.clone(), "<SESSION ID>");
        }
        if self.access_token != "0" {
            filter.insert(self.access_token.clone(), "<ACCESS TOKEN>");
        }
        filter.insert(self.uuid.clone(), "<PROFILE ID>");
        filter.retain(|k, _| !k.trim().is_empty());
        filter
    }

    /// Always an empty JSON object in Prism 12.0.0.
    pub fn serialize_user_properties(&self) -> String {
        "{}".into()
    }
}

/// `LaunchTask::censorPrivateInfo`: replacements run in key order.
pub fn censor(filter: &BTreeMap<String, &'static str>, text: String) -> String {
    filter.iter().fold(text, |t, (k, v)| if t.contains(k.as_str()) { t.replace(k.as_str(), v) } else { t })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_censored() {
        let s = AuthSession::for_account("msa", "eyJ0", "c0ffee", "Mock", LaunchMode::Normal);
        let out = censor(&s.censor_filter(), "Session ID is token:eyJ0:c0ffee, --accessToken eyJ0 Mock".into());
        assert!(!out.contains("eyJ0") && !out.contains("c0ffee"), "{out}");
        // The offline token "0" must not be replaced inside ordinary text.
        let s = AuthSession::for_account("offline", "0", "c0ffee", "Mock", LaunchMode::Normal);
        assert_eq!(censor(&s.censor_filter(), "100% token:0:c0ffee c0ffee".into()), "100% token:0:<PROFILE ID> <PROFILE ID>");
    }

    #[test]
    fn offline_uuid_matches_java() {
        // UUID.nameUUIDFromBytes("OfflinePlayer:Notch") = b50ad385-829d-3141-a216-7e7d7539ba7f
        // Values computed with java.util.UUID.nameUUIDFromBytes on a real JVM.
        assert_eq!(super::offline_uuid("Notch"), "b50ad385829d3141a2167e7d7539ba7f");
        assert_eq!(super::offline_uuid("MockPlayer"), "0f4f8fd640eb345f801fd67a55d9778b");
    }
}
