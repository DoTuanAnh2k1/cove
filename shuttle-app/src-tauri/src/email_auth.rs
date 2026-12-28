use crate::calendar::oauth;
use serde_json::{json, Value};

/// Shared mailbox permissions are only asked of an account that names one.
fn microsoft_scope(input: &Value) -> &'static str {
    if input["shared_mailbox"].as_str().is_some_and(|m| !m.trim().is_empty()) {
        "offline_access User.Read Mail.ReadWrite Mail.Send Mail.ReadWrite.Shared Mail.Send.Shared"
    } else {
        "offline_access User.Read Mail.ReadWrite Mail.Send"
    }
}

pub async fn authorize(app: tauri::AppHandle, input: &mut Value) -> Result<(), String> {
    let google = input["provider"] == "gmail";
    let (authorize, token, scope) = if google {
        (
            "https://accounts.google.com/o/oauth2/v2/auth",
            "https://oauth2.googleapis.com/token",
            "openid email profile https://www.googleapis.com/auth/gmail.modify",
        )
    } else {
        (
            "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
            "https://login.microsoftonline.com/common/oauth2/v2.0/token",
            microsoft_scope(input),
        )
    };
    if input["client_id"].as_str().unwrap_or("").is_empty() {
        if google {
            let (id, secret) = crate::env::google_oauth_client()
                .ok_or("Enter a Google desktop OAuth client ID and secret.")?;
            input["client_id"] = json!(id);
            input["client_secret"] = json!(secret);
        } else {
            input["client_id"] = json!(crate::env::microsoft_mail_client()
                .ok_or("Enter a Microsoft application (client) ID.")?);
        }
    }
    let id = input["client_id"].as_str().ok_or("Missing client ID")?;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let host = if google { "127.0.0.1" } else { "localhost" };
    let redirect = format!("http://{host}:{port}/");
    let pkce = oauth::Pkce::new();
    let state = oauth::random_token();
    let mut url = reqwest::Url::parse(authorize).map_err(|e| e.to_string())?;
    url.query_pairs_mut().extend_pairs([
        ("client_id", id),
        ("response_type", "code"),
        ("redirect_uri", &redirect),
        ("scope", scope),
        ("state", &state),
        ("code_challenge", &pkce.challenge),
        ("code_challenge_method", "S256"),
    ]);
    if google {
        url.query_pairs_mut()
            .extend_pairs([("access_type", "offline"), ("prompt", "consent")]);
    }
    crate::commands::open_external(app, url.to_string())?;
    let code = oauth::wait_for_code(listener, &state).await?;
    let mut form = vec![
        ("client_id", id),
        ("grant_type", "authorization_code"),
        ("code", &code),
        ("redirect_uri", &redirect),
        ("code_verifier", &pkce.verifier),
    ];
    if let Some(secret) = input["client_secret"].as_str().filter(|_| google) {
        form.push(("client_secret", secret));
    }
    let result: Value = reqwest::Client::new()
        .post(token)
        .form(&form)
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    input["refresh_token"] = json!(result["refresh_token"]
        .as_str()
        .ok_or("No offline access granted. Check the OAuth registration and consent settings.")?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_mailbox_permissions_are_asked_only_when_one_is_named() {
        let plain = microsoft_scope(&json!({ "shared_mailbox": " " }));
        assert!(!plain.contains(".Shared"));
        let shared = microsoft_scope(&json!({ "shared_mailbox": "team@example.org" }));
        assert!(shared.contains("Mail.ReadWrite.Shared") && shared.contains("Mail.Send.Shared"));
    }
}
