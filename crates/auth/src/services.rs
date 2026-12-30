//! Minecraft Services calls on an account that has a fresh Minecraft token:
//! profile setup (port of `ui/dialogs/ProfileSetupDialog.cpp`) and the skin
//! and cape requests (port of `minecraft/skins/SkinRequests.cpp`).

use reqwest::{RequestBuilder, StatusCode};
use serde_json::{Value, json};

use crate::flow::{AuthError, AuthFlow, Failure};

const PROFILE: &str = "https://api.minecraftservices.com/minecraft/profile";

/// `ProfileSetupDialog::NameStatus`, with the dialog's texts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NameStatus {
    Available,
    /// Taken or not allowed.
    Exists(String),
    Error(String),
}

/// `s_permittedNames` of `ProfileSetupDialog`: `[a-zA-Z0-9_]{3,16}`.
pub fn valid_profile_name(name: &str) -> bool {
    (3..=16).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// `ProfileSetupDialog::nameEdited`'s message for a name the validator refuses.
pub const NAME_TOO_SHORT: &str = "Name is too short - must be between 3 and 16 characters long.";

/// A failed services call: the text the dialogs show.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ServiceError(pub String);

fn transport(e: AuthError) -> ServiceError {
    ServiceError(e.message)
}

/// The multipart body of `makeSkinUploadRequest`: the file part, then the variant.
pub fn skin_upload_body(boundary: &str, png: &[u8], variant: &str) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(format!("--{boundary}\r\nContent-Type: image/png\r\nContent-Disposition: form-data; name=\"file\"; filename=\"skin.png\"\r\n\r\n").as_bytes());
    body.extend_from_slice(png);
    body.extend_from_slice(format!("\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"variant\"\r\n\r\n{variant}\r\n--{boundary}--\r\n").as_bytes());
    body
}

impl AuthFlow {
    async fn call(&self, req: RequestBuilder, token: &str, what: &str) -> Result<(StatusCode, Vec<u8>), ServiceError> {
        let res = req.bearer_auth(token).header("User-Agent", &self.user_agent).timeout(self.timeout).send().await;
        let res = res.map_err(|e| transport(AuthError { failure: Failure::Offline, message: format!("{what} failed: {}", e.without_url()) }))?;
        let status = res.status();
        let body = res.bytes().await.map(|b| b.to_vec()).unwrap_or_default();
        Ok((status, body))
    }

    /// `ProfileSetupDialog::checkName` / `checkFinished`.
    pub async fn name_status(&self, token: &str, name: &str) -> NameStatus {
        let req = self.client.get(format!("{PROFILE}/name/{name}/available")).header("Content-Type", "application/json").header("Accept", "application/json");
        let reply = match self.call(req, token, "Checking the name").await {
            Ok((status, body)) if status.is_success() => body,
            _ => return NameStatus::Error("Failed to check name availability.".into()),
        };
        let Ok(root) = serde_json::from_slice::<Value>(&reply) else {
            return NameStatus::Error("Unhandled profile name status: the response is not JSON".into());
        };
        match root.get("status").and_then(Value::as_str).unwrap_or("INVALID") {
            "AVAILABLE" => NameStatus::Available,
            "DUPLICATE" => NameStatus::Exists(format!("Minecraft profile with name {name} already exists.")),
            "NOT_ALLOWED" => NameStatus::Exists(format!("The name {name} is not allowed.")),
            other => NameStatus::Error(format!("Unhandled profile name status: {other}")),
        }
    }

    /// `ProfileSetupDialog::setupProfile` / `setupProfileFinished`. The answer's
    /// profile is not read: the caller refreshes the account, as Prism's login
    /// flow does after the dialog.
    pub async fn create_profile(&self, token: &str, name: &str) -> Result<(), ServiceError> {
        let req = self.client.post(PROFILE).header("Content-Type", "application/json").header("Accept", "application/json").body(json!({ "profileName": name }).to_string());
        let (status, body) = self.call(req, token, "Creating the profile").await?;
        if status.is_success() {
            return Ok(());
        }
        // MojangError::fromJSON
        let raw = String::from_utf8_lossy(&body).into_owned();
        let mut message = format!("HTTP Status: {}\n", status.as_u16());
        let parsed: Option<Value> = serde_json::from_slice(&body).ok();
        let field = |k: &str| parsed.as_ref().and_then(|v| v.get(k)).and_then(Value::as_str).map(str::to_owned);
        match (field("path"), field("error"), field("errorMessage")) {
            (Some(path), Some(error), Some(text)) => message += &format!("Path: {path}\nError: {error}\nMessage: {text}\n"),
            _ => message += &format!("Failed to parse error from Mojang API\nLog:\n{raw}\n"),
        }
        Err(ServiceError(format!("The server responded with the following error:\n\n{message}")))
    }

    async fn texture_call(&self, req: RequestBuilder, token: &str, what: &str) -> Result<(), ServiceError> {
        match self.call(req, token, what).await? {
            (s, _) if s.is_success() => Ok(()),
            (s, _) => Err(ServiceError(format!("{what} failed: HTTP {}", s.as_u16()))),
        }
    }

    /// `makeSkinUploadRequest`; `variant` is `CLASSIC` or `SLIM` (`SkinModel::getModelString`).
    pub async fn upload_skin(&self, token: &str, png: &[u8], variant: &str) -> Result<(), ServiceError> {
        let boundary = format!("boundary_.oOo._{}", bora_config::create_instance_uuid().unwrap_or_default());
        let req = self.client.post(format!("{PROFILE}/skins")).header("Content-Type", format!("multipart/form-data; boundary={boundary}")).body(skin_upload_body(&boundary, png, variant));
        self.texture_call(req, token, "Uploading the skin").await
    }

    /// `makeSkinDeleteRequest`: back to the default skin.
    pub async fn reset_skin(&self, token: &str) -> Result<(), ServiceError> {
        self.texture_call(self.client.delete(format!("{PROFILE}/skins/active")), token, "Resetting the skin").await
    }

    /// `makeCapeChangeRequest`: an empty id hides the cape.
    pub async fn set_cape(&self, token: &str, cape_id: &str) -> Result<(), ServiceError> {
        let url = format!("{PROFILE}/capes/active");
        let req = if cape_id.is_empty() {
            self.client.delete(url)
        } else {
            self.client.put(url).header("Content-Type", "application/json").body(json!({ "capeId": cape_id }).to_string())
        };
        self.texture_call(req, token, "Changing the cape").await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_names() {
        for ok in ["abc", "Steve_2", "a234567890123456"] {
            assert!(valid_profile_name(ok), "{ok}");
        }
        for bad in ["ab", "a2345678901234567", "with space", "ünï", ""] {
            assert!(!valid_profile_name(bad), "{bad}");
        }
    }

    #[test]
    fn multipart_has_file_then_variant() {
        let body = String::from_utf8(skin_upload_body("B", b"PNG", "SLIM")).unwrap();
        assert_eq!(
            body,
            "--B\r\nContent-Type: image/png\r\nContent-Disposition: form-data; name=\"file\"; filename=\"skin.png\"\r\n\r\nPNG\r\n--B\r\nContent-Disposition: form-data; name=\"variant\"\r\n\r\nSLIM\r\n--B--\r\n"
        );
    }
}
