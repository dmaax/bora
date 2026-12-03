//! Port of `minecraft/auth/AccountData.cpp` (accounts.json formatVersion 3).

use std::collections::BTreeMap;

use base64::prelude::{BASE64_STANDARD, Engine as _};
use serde_json::{Map, Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AccountType {
    #[default]
    Msa,
    Offline,
}

/// Timestamps are Unix seconds.
#[derive(Clone, PartialEq, Default)]
pub struct Token {
    pub issued: Option<i64>,
    pub expires: Option<i64>,
    pub token: String,
    pub refresh_token: String,
    pub extra: Map<String, Value>,
}

/// Never prints the secrets.
impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Token").field("issued", &self.issued).field("expires", &self.expires).finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Skin {
    pub id: String,
    pub url: String,
    pub variant: String,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Cape {
    pub id: String,
    pub url: String,
    pub alias: String,
    pub data: Vec<u8>,
}

/// An empty `id` means the account has no Minecraft profile.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub skin: Skin,
    pub current_cape: String,
    pub capes: BTreeMap<String, Cape>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Entitlement {
    pub owns_minecraft: bool,
    pub can_play_minecraft: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Account {
    pub kind: AccountType,
    pub msa_client_id: String,
    pub msa: Token,
    pub user: Token,
    pub xsts: Token,
    pub minecraft: Token,
    pub profile: Profile,
    pub entitlement: Option<Entitlement>,
}

pub(crate) fn https_texture(url: &str) -> String {
    url.replace("http://textures.minecraft.net", "https://textures.minecraft.net")
}

fn string(v: &Value, key: &str) -> Option<String> {
    v.get(key)?.as_str().map(str::to_owned)
}

/// Optional base64 `data`; `None` when present with an unexpected type.
fn image_data(v: &Value) -> Option<Vec<u8>> {
    match v.get("data") {
        None => Some(Vec::new()),
        Some(d) => Some(BASE64_STANDARD.decode(d.as_str()?).unwrap_or_default()),
    }
}

fn token_from(v: &Value, key: &str) -> Token {
    let Some(t) = v.get(key) else { return Token::default() };
    let time = |k: &str| t.get(k).and_then(Value::as_f64).map(|n| n as i64);
    Token {
        issued: time("iat"),
        expires: time("exp"),
        token: string(t, "token").unwrap_or_default(),
        refresh_token: string(t, "refresh_token").unwrap_or_default(),
        extra: t.get("extra").and_then(Value::as_object).cloned().unwrap_or_default(),
    }
}

fn token_to(out: &mut Map<String, Value>, key: &str, t: &Token) {
    if t.token.is_empty() && t.refresh_token.is_empty() && t.extra.is_empty() {
        return;
    }
    let mut o = Map::new();
    for (k, v) in [("iat", t.issued), ("exp", t.expires)] {
        if let Some(v) = v {
            o.insert(k.into(), v.into());
        }
    }
    for (k, v) in [("token", &t.token), ("refresh_token", &t.refresh_token)] {
        if !v.is_empty() {
            o.insert(k.into(), v.as_str().into());
        }
    }
    if !t.extra.is_empty() {
        o.insert("extra".into(), t.extra.clone().into());
    }
    out.insert(key.into(), o.into());
}

/// `profileFromJSONV3`: any malformed mandatory part drops the whole profile.
fn profile_from(v: &Value) -> Option<Profile> {
    let p = v.get("profile")?;
    let s = p.get("skin")?;
    let mut out = Profile {
        id: string(p, "id")?,
        name: string(p, "name")?,
        skin: Skin { id: string(s, "id")?, url: https_texture(&string(s, "url")?), variant: string(s, "variant")?, data: image_data(s)? },
        ..Profile::default()
    };
    for c in p.get("capes")?.as_array()? {
        let cape = Cape { id: string(c, "id")?, url: https_texture(&string(c, "url")?), alias: string(c, "alias")?, data: image_data(c)? };
        out.capes.insert(cape.id.clone(), cape);
    }
    out.current_cape = string(p, "cape").filter(|c| out.capes.contains_key(c)).unwrap_or_default();
    Some(out)
}

fn profile_to(p: &Profile) -> Value {
    let with_data = |mut v: Value, data: &[u8]| {
        if !data.is_empty() {
            v["data"] = BASE64_STANDARD.encode(data).into();
        }
        v
    };
    let capes: Vec<Value> = p.capes.values().map(|c| with_data(json!({"id": c.id, "url": c.url, "alias": c.alias}), &c.data)).collect();
    let skin = with_data(json!({"id": p.skin.id, "url": p.skin.url, "variant": p.skin.variant}), &p.skin.data);
    let mut out = json!({"id": p.id, "name": p.name, "skin": skin, "capes": capes});
    if !p.current_cape.is_empty() {
        out["cape"] = p.current_cape.as_str().into();
    }
    out
}

impl Account {
    /// `AccountData::resumeStateFromV3`
    pub fn from_v3(v: &Value) -> Option<Account> {
        let kind = match v.get("type")?.as_str()? {
            "MSA" => AccountType::Msa,
            "Offline" => AccountType::Offline,
            _ => return None,
        };
        let mut a = Account { kind, ..Account::default() };
        if kind == AccountType::Msa {
            a.msa_client_id = string(v, "msa-client-id").unwrap_or_default();
            a.msa = token_from(v, "msa");
            a.user = token_from(v, "utoken");
            a.xsts = token_from(v, "xrp-mc");
        }
        a.minecraft = token_from(v, "ygg");
        // versions before 7.2 used "offline" as the offline token
        if a.minecraft.token == "offline" {
            a.minecraft.token = "0".into();
        }
        let profile = profile_from(v);
        let flag = |k: &str| v.get("entitlement")?.get(k)?.as_bool();
        a.entitlement = match (flag("ownsMinecraft"), flag("canPlayMinecraft")) {
            (Some(owns_minecraft), Some(can_play_minecraft)) => Some(Entitlement { owns_minecraft, can_play_minecraft }),
            _ => profile.is_some().then_some(Entitlement { owns_minecraft: true, can_play_minecraft: true }),
        };
        a.profile = profile.unwrap_or_default();
        Some(a)
    }

    /// `AccountData::saveState`
    pub fn to_v3(&self) -> Value {
        let mut out = Map::new();
        if self.kind == AccountType::Msa {
            out.insert("type".into(), "MSA".into());
            out.insert("msa-client-id".into(), self.msa_client_id.as_str().into());
            token_to(&mut out, "msa", &self.msa);
            token_to(&mut out, "utoken", &self.user);
            token_to(&mut out, "xrp-mc", &self.xsts);
        } else {
            out.insert("type".into(), "Offline".into());
        }
        token_to(&mut out, "ygg", &self.minecraft);
        if !self.profile.id.is_empty() {
            out.insert("profile".into(), profile_to(&self.profile));
        }
        if let Some(e) = self.entitlement {
            out.insert("entitlement".into(), json!({"ownsMinecraft": e.owns_minecraft, "canPlayMinecraft": e.can_play_minecraft}));
        }
        out.into()
    }

    pub fn owns_minecraft(&self) -> bool {
        self.kind != AccountType::Offline && self.entitlement.is_some_and(|e| e.owns_minecraft)
    }

    pub fn has_profile(&self) -> bool {
        !self.profile.id.is_empty()
    }

    /// `MinecraftAccount::typeString`
    pub fn type_string(&self) -> &'static str {
        match self.kind {
            AccountType::Msa => "msa",
            AccountType::Offline => "offline",
        }
    }
}
