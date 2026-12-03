//! Port of `minecraft/auth/Parsers.cpp`. `None` = response not understood.

use serde_json::Value;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::data::{Cape, Entitlement, Profile, Skin, Token, https_texture};

fn string(v: &Value, key: &str) -> Option<String> {
    v.get(key)?.as_str().map(str::to_owned)
}

fn items<'a>(v: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    v.get(key).and_then(Value::as_array).into_iter().flatten()
}

pub fn xtoken(v: &Value) -> Option<Token> {
    let date = |k: &str| OffsetDateTime::parse(v.get(k)?.as_str()?, &Rfc3339).ok().map(|t| t.unix_timestamp());
    let claims = v.get("DisplayClaims")?.get("xui")?.as_array()?.iter().find_map(|c| c.as_object().filter(|c| c.contains_key("uhs")))?;
    if !claims.values().all(Value::is_string) {
        return None;
    }
    Some(Token { issued: Some(date("IssueInstant")?), expires: Some(date("NotAfter")?), token: string(v, "Token")?, extra: claims.clone(), ..Token::default() })
}

/// `parseMojangResponse`
pub fn minecraft_token(v: &Value, now: i64) -> Option<Token> {
    let expires_in = v.get("expires_in")?.as_f64()? as i64;
    string(v, "username")?;
    Some(Token { issued: Some(now), expires: Some(now + expires_in), token: string(v, "access_token")?, ..Token::default() })
}

pub fn entitlements(v: &Value) -> Option<Entitlement> {
    v.as_object()?;
    let has = |name: &str| items(v, "items").any(|i| i.get("name").and_then(Value::as_str) == Some(name));
    Some(Entitlement { owns_minecraft: has("product_minecraft"), can_play_minecraft: has("game_minecraft") })
}

pub fn profile(v: &Value) -> Option<Profile> {
    let mut out = Profile { id: string(v, "id")?, name: string(v, "name")?, ..Profile::default() };
    let skin = |s: &Value| {
        (string(s, "state")? == "ACTIVE").then_some(())?;
        Some(Skin { id: string(s, "id")?, url: https_texture(&string(s, "url")?), variant: string(s, "variant")?, data: Vec::new() })
    };
    out.skin = items(v, "skins").find_map(skin).unwrap_or_default();
    for c in items(v, "capes") {
        let (Some(id), Some(state)) = (string(c, "id"), string(c, "state")) else { continue };
        if state == "ACTIVE" {
            out.current_cape = id.clone();
        }
        let (Some(url), Some(alias)) = (string(c, "url"), string(c, "alias")) else { continue };
        out.capes.insert(id.clone(), Cape { id, url: https_texture(&url), alias, data: Vec::new() });
    }
    Some(out)
}
