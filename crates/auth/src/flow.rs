//! Port of `AuthFlow.cpp` and `steps/*`: Microsoft → Xbox Live → XSTS →
//! Minecraft Services → entitlements → profile → skin.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use reqwest::{Client, RequestBuilder, StatusCode};
use serde_json::{Map, Value, json};

use crate::data::{Account, AccountType, Profile, Token};
use crate::parsers;

const AUTHORITY: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0";
const SERVICES: &str = "https://api.minecraftservices.com";
const SCOPE: &str = "XboxLive.SignIn XboxLive.offline_access";

/// The failing `AccountTaskState`s.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// Servers unreachable or down: playing offline is still possible.
    Offline,
    /// The client ID changed or there is no refresh token: log in again.
    Disabled,
    /// Something went wrong; the account itself stays as it is.
    Soft,
    /// The session expired: log in again.
    Hard,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct AuthError {
    pub failure: Failure,
    pub message: String,
}

fn fail<T>(failure: Failure, message: impl Into<String>) -> Result<T, AuthError> {
    Err(AuthError { failure, message: message.into() })
}

/// What the user has to do to authorize a device-code login.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceCode {
    pub url: String,
    pub code: String,
    pub expires_in: Duration,
}

#[derive(Clone)]
pub struct AuthFlow {
    pub client: Client,
    pub client_id: String,
    pub user_agent: String,
    pub timeout: Duration,
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// `error_description`, else `error`; `None` when the response is no OAuth error.
fn oauth_error(v: &Value) -> Option<&str> {
    [text(v, "error_description"), text(v, "error")].into_iter().find(|s| !s.is_empty())
}

/// `Net::isApplicationError && !Net::isServerError`: 403 counts as a server error
/// because Xbox answers it when it blocks the client's IP.
fn status_failure(status: StatusCode) -> Failure {
    if status.is_server_error() || status == StatusCode::FORBIDDEN { Failure::Offline } else { Failure::Soft }
}

struct Reply {
    status: StatusCode,
    body: Vec<u8>,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_default()
    }
}

impl AuthFlow {
    async fn send(&self, req: RequestBuilder) -> Result<Reply, reqwest::Error> {
        let res = req.header("User-Agent", &self.user_agent).timeout(self.timeout).send().await.map_err(reqwest::Error::without_url)?;
        Ok(Reply { status: res.status(), body: res.bytes().await.map_err(reqwest::Error::without_url)?.to_vec() })
    }

    async fn form(&self, endpoint: &str, body: String) -> Result<Reply, reqwest::Error> {
        let req = self.client.post(format!("{AUTHORITY}/{endpoint}")).header("Content-Type", "application/x-www-form-urlencoded");
        self.send(req.body(body)).await
    }

    /// A JSON API call; non-2xx replies are returned for the caller to judge.
    async fn api(&self, req: RequestBuilder, what: &str) -> Result<Reply, AuthError> {
        let req = req.header("Content-Type", "application/json").header("Accept", "application/json");
        self.send(req).await.or_else(|e| fail(Failure::Offline, format!("{what} failed: {e}")))
    }

    fn set_msa_token(&self, account: &mut Account, v: &Value) {
        let issued = now();
        // Qt keeps unknown response fields as "extra tokens". The device-code step
        // keeps the whole response there, secrets included: we never do (D-008).
        let known = ["access_token", "refresh_token", "id_token", "expires_in", "scope", "token_type"];
        let extra: Map<String, Value> = v.as_object().into_iter().flatten().filter(|(k, _)| !known.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
        let refresh = text(v, "refresh_token");
        account.msa_client_id = self.client_id.clone();
        account.msa = Token {
            issued: Some(issued),
            expires: Some(issued + v.get("expires_in").and_then(Value::as_i64).unwrap_or(0)),
            token: text(v, "access_token").to_owned(),
            // RFC 6749 §6: without a new refresh token, the old one stays valid.
            refresh_token: if refresh.is_empty() { std::mem::take(&mut account.msa.refresh_token) } else { refresh.to_owned() },
            extra,
        };
    }

    /// `MSADeviceCodeStep` + the remaining steps. `show` is called with every code
    /// the user has to enter (a new one is requested when the previous expires).
    /// Dropping the future cancels the login.
    pub async fn login(&self, mut show: impl FnMut(DeviceCode)) -> Result<Account, AuthError> {
        let mut account = Account::default();
        'code: loop {
            let mut interval = Duration::from_secs(5);
            let body = format!("client_id={}&scope={}", encode(&self.client_id), encode(SCOPE));
            let reply = self.form("devicecode", body).await.or_else(|e| fail(Failure::Hard, format!("Device authorization failed: {e}")))?;
            let v = reply.json();
            if let Some(e) = oauth_error(&v) {
                return fail(Failure::Hard, format!("Device authorization failed: {e}"));
            }
            let expires_in = Duration::from_secs(v.get("expires_in").and_then(Value::as_u64).unwrap_or(0));
            let (device_code, code, url) = (text(&v, "device_code"), text(&v, "user_code"), text(&v, "verification_uri"));
            if device_code.is_empty() || code.is_empty() || !url.starts_with("https://") || expires_in.is_zero() {
                return fail(Failure::Hard, "Device authorization failed: required fields missing");
            }
            if let Some(s) = v.get("interval").and_then(Value::as_u64).filter(|s| *s != 0) {
                interval = Duration::from_secs(s);
            }
            if expires_in <= interval {
                return fail(Failure::Hard, "Device authorization failed: the code expires too soon");
            }
            let deadline = Instant::now() + expires_in;
            show(DeviceCode { url: url.to_owned(), code: code.to_owned(), expires_in });

            let body = format!("client_id={}&grant_type={}&device_code={}", encode(&self.client_id), encode("urn:ietf:params:oauth:grant-type:device_code"), encode(device_code));
            loop {
                if deadline.saturating_duration_since(Instant::now()) < interval {
                    continue 'code;
                }
                tokio::time::sleep(interval).await;
                let reply = match self.form("token", body.clone()).await {
                    Ok(r) => r,
                    // RFC 8628 §3.5: back off on connection timeouts.
                    Err(e) if e.is_timeout() => {
                        interval *= 2;
                        continue;
                    }
                    Err(_) => continue,
                };
                let v = reply.json();
                match text(&v, "error") {
                    "authorization_pending" => continue,
                    "slow_down" => {
                        interval += Duration::from_secs(5);
                        continue;
                    }
                    _ => {}
                }
                if let Some(e) = oauth_error(&v) {
                    return fail(Failure::Hard, format!("Device Access failed: {e}"));
                }
                if !reply.status.is_success() {
                    continue;
                }
                self.set_msa_token(&mut account, &v);
                break 'code;
            }
        }
        self.minecraft_steps(&mut account).await?;
        Ok(account)
    }

    /// `MSAStep` (silent) + the remaining steps. `save` runs as soon as Microsoft
    /// has issued a new refresh token, so a later failing step cannot lose it.
    pub async fn refresh(&self, account: &mut Account, save: impl FnOnce(&Account)) -> Result<(), AuthError> {
        if account.kind == AccountType::Offline {
            return Ok(());
        }
        if account.msa_client_id != self.client_id {
            return fail(Failure::Disabled, "Microsoft user authentication failed - client identification has changed.");
        }
        if account.msa.refresh_token.is_empty() {
            return fail(Failure::Disabled, "Microsoft user authentication failed - refresh token is empty.");
        }
        // Same body as Qt's QOAuth2AuthorizationCodeFlow, valueless client_secret included.
        let body = format!("client_id={}&client_secret&grant_type=refresh_token&refresh_token={}", encode(&self.client_id), encode(&account.msa.refresh_token));
        let reply = self.form("token", body).await.or_else(|e| fail(Failure::Offline, format!("Failed to refresh token: {e}")))?;
        let v = reply.json();
        if text(&v, "error") == "invalid_grant" {
            account.msa = Token::default();
            save(account);
            return fail(Failure::Hard, format!("The session has expired: {}", oauth_error(&v).unwrap_or_default()));
        }
        if !reply.status.is_success() || text(&v, "access_token").is_empty() {
            let failure = status_failure(reply.status);
            return fail(failure, format!("Failed to refresh token: {}", oauth_error(&v).unwrap_or(reply.status.as_str())));
        }
        self.set_msa_token(account, &v);
        save(account);
        self.minecraft_steps(account).await
    }

    async fn minecraft_steps(&self, a: &mut Account) -> Result<(), AuthError> {
        // XboxUserStep
        let what = "Xbox user authentication";
        let body = json!({
            "Properties": { "AuthMethod": "RPS", "SiteName": "user.auth.xboxlive.com", "RpsTicket": format!("d={}", a.msa.token) },
            "RelyingParty": "http://auth.xboxlive.com",
            "TokenType": "JWT"
        });
        let req = self.client.post("https://user.auth.xboxlive.com/user/authenticate").header("x-xbl-contract-version", "1");
        let reply = check(self.api(req.body(body.to_string()), what).await?, what)?;
        a.user = understood(parsers::xtoken(&reply.json()), what)?;

        // XboxAuthorizationStep
        let what = "Authorization for Mojang services";
        let body = json!({
            "Properties": { "SandboxId": "RETAIL", "UserTokens": [a.user.token] },
            "RelyingParty": "rp://api.minecraftservices.com/",
            "TokenType": "JWT"
        });
        let req = self.client.post("https://xsts.auth.xboxlive.com/xsts/authorize").header("x-xbl-contract-version", "1");
        let reply = self.api(req.body(body.to_string()), what).await?;
        if reply.status == StatusCode::UNAUTHORIZED {
            return fail(Failure::Soft, sts_error(reply.json().get("XErr").and_then(Value::as_i64)));
        }
        let xsts = understood(parsers::xtoken(&check(reply, what)?.json()), what)?;
        if xsts.extra.get("uhs") != a.user.extra.get("uhs") {
            return fail(Failure::Soft, "Server has changed Mojang authorization user hash in the reply. Something is wrong.");
        }
        a.xsts = xsts;

        // LauncherLoginStep
        let what = "Getting the Minecraft access token";
        let uhs = a.xsts.extra.get("uhs").and_then(Value::as_str).unwrap_or_default();
        let body = json!({ "xtoken": format!("XBL3.0 x={uhs};{}", a.xsts.token), "platform": "PC_LAUNCHER" });
        let reply = check(self.api(self.client.post(format!("{SERVICES}/launcher/login")).body(body.to_string()), what).await?, what)?;
        a.minecraft = understood(parsers::minecraft_token(&reply.json(), now()), what)?;

        // EntitlementsStep: failures leave the previous entitlement untouched.
        let request_id = bora_config::create_instance_uuid().unwrap_or_default();
        let req = self.client.get(format!("{SERVICES}/entitlements/license?requestId={request_id}")).bearer_auth(&a.minecraft.token);
        if let Ok(reply) = self.api(req, "Getting entitlements").await
            && reply.status.is_success()
            && let Some(e) = parsers::entitlements(&reply.json())
        {
            a.entitlement = Some(e);
        }

        // MinecraftProfileStep: having no profile is a valid account state.
        let what = "Minecraft Java profile acquisition";
        let reply = self.api(self.client.get(format!("{SERVICES}/minecraft/profile")).bearer_auth(&a.minecraft.token), what).await?;
        if reply.status == StatusCode::NOT_FOUND {
            a.profile = Profile::default();
            return Ok(());
        }
        a.profile = understood(parsers::profile(&check(reply, what)?.json()), what)?;

        // GetSkinStep: best effort.
        if !a.profile.skin.url.is_empty()
            && let Ok(r) = self.send(self.client.get(&a.profile.skin.url)).await
            && r.status.is_success()
        {
            a.profile.skin.data = r.body;
        }
        Ok(())
    }
}

fn check(reply: Reply, what: &str) -> Result<Reply, AuthError> {
    if reply.status.is_success() { Ok(reply) } else { fail(status_failure(reply.status), format!("{what} failed: HTTP {}", reply.status)) }
}

fn understood<T>(parsed: Option<T>, what: &str) -> Result<T, AuthError> {
    parsed.map_or_else(|| fail(Failure::Soft, format!("{what}: the response could not be understood.")), Ok)
}

/// `XboxAuthorizationStep::processSTSError`
fn sts_error(code: Option<i64>) -> String {
    match code {
        None => "XErr element is missing from Mojang authorization error response.".into(),
        Some(2148916233) => "This Microsoft account does not have an Xbox Live profile. Buy the game on https://www.minecraft.net/en-us/store/minecraft-java-edition first.".into(),
        Some(2148916235) => "Xbox Live is not available in your country. You've been blocked.".into(),
        Some(2148916238) => "This Microsoft account is underaged and is not linked to a family.\n\nPlease set up your account according to https://help.minecraft.net/hc/en-us/articles/4408968616077".into(),
        Some(2148916236) => "This Microsoft account requires proof of age to play. Please login to https://login.live.com/login.srf to provide proof of age.".into(),
        Some(2148916237) => "This Microsoft account has reached its limit for playtime. This Microsoft account has been blocked from logging in.".into(),
        Some(2148916227) => "This Microsoft account was banned by Xbox for violating one or more Community Standards for Xbox and is unable to be used.".into(),
        Some(2148916229) => "This Microsoft account is currently restricted and your guardian has not given you permission to play online. Login to https://account.microsoft.com/family/ and have your guardian change your permissions.".into(),
        Some(2148916234) => "This Microsoft account has not accepted Xbox's Terms of Service. Please login and accept them.".into(),
        Some(c) => format!("XSTS authentication ended with unrecognized error(s):\n\n{c}"),
    }
}
