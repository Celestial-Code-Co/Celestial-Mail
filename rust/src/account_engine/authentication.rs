//! Provider-independent authentication layer backed by OS secure storage
//! (`CredentialVault` / Windows Credential Manager DPAPI).
//!
//! OAuth2 is modeled strictly as an optional per-account capability — never
//! hardcoded or required globally for any provider.
//!
//! Adapted from Thunderbird `protocol_shared/src/authentication/authentication_provider.rs`
//! and `mailnews_ui_glue/src/authentication_alerts.rs` (MPL-2.0).

use crate::account_engine::account_config::AuthMethod;
use crate::authentication::credentials::CredentialVault;
use crate::authentication::oauth::OAuthTokenManager;
use serde::{Deserialize, Serialize};

pub fn outgoing_secret_vault_key(account_id: &str) -> String {
    format!("{account_id}.smtp")
}

/// Outcome suggested after handling an authentication failure
/// (mirrors Thunderbird `AuthErrorOutcome`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthErrorOutcome {
    Retry,
    Abort,
}

fn is_app_password_formatting_char(c: char) -> bool {
    // Strip ASCII spaces/tabs plus invisible Unicode spaces/joiners often copied
    // from web portals or PDFs (e.g., NBSP U+00A0, ZWSP U+200B, BOM U+FEFF).
    // Never remove any printable letter, digit, or punctuation character.
    matches!(
        c,
        ' ' | '\t' | '\u{00A0}' | '\u{2000}'
            ..='\u{200D}' | '\u{202F}' | '\u{205F}' | '\u{2060}' | '\u{3000}' | '\u{FEFF}'
    )
}

/// Normalizes a credential according to its authentication mechanism without
/// corrupting normal passphrases or removing printable characters.
/// - Rejects CR/LF control characters to prevent protocol command injection.
/// - For `AppPassword`, strips spaces, tabs, and invisible Unicode formatting
///   spaces so space-grouped provider app passwords (such as Google's
///   `xxxx xxxx xxxx xxxx`) authenticate reliably.
pub fn normalize_secret_for_auth(
    auth_method: AuthMethod,
    raw_secret: &str,
) -> Result<String, String> {
    if raw_secret.contains('\r') || raw_secret.contains('\n') {
        return Err(
            "Credential contains invalid line-break characters. Re-enter it cleanly without newlines."
                .to_string(),
        );
    }
    match auth_method {
        AuthMethod::None => Ok(String::new()),
        AuthMethod::AppPassword => {
            let compact: String = raw_secret
                .chars()
                .filter(|c| !is_app_password_formatting_char(*c))
                .collect();
            if compact.is_empty() {
                return Err("App password is empty.".to_string());
            }
            Ok(compact)
        }
        AuthMethod::PasswordCleartext => {
            if raw_secret.is_empty() {
                return Err("Password is empty.".to_string());
            }
            Ok(raw_secret.to_string())
        }
        AuthMethod::OAuth2 => {
            let trimmed = raw_secret.trim();
            if trimmed.is_empty() {
                return Err(
                    "OAuth2 token is missing. Provide a valid OAuth2 token bundle or switch to password authentication."
                        .to_string(),
                );
            }
            Ok(trimmed.to_string())
        }
    }
}

/// Returns non-secret metadata describing the credential format sent to the
/// mail server (never includes any credential characters).
pub fn describe_credential_metadata(
    auth_method: AuthMethod,
    raw_secret: &str,
    normalized_secret: &str,
    is_google_host: bool,
) -> String {
    match auth_method {
        AuthMethod::None => "No authentication credential sent".to_string(),
        AuthMethod::OAuth2 => {
            if normalized_secret.is_empty() {
                "OAuth2 token missing (0 chars)".to_string()
            } else {
                format!("OAuth2 token provided ({} chars)", normalized_secret.len())
            }
        }
        AuthMethod::PasswordCleartext => {
            format!(
                "Normal password ({} chars)",
                normalized_secret.chars().count()
            )
        }
        AuthMethod::AppPassword => {
            let raw_len = raw_secret.chars().count();
            let norm_len = normalized_secret.chars().count();
            let stripped = raw_len.saturating_sub(norm_len);
            let mut note = if stripped > 0 {
                format!(
                    "App Password ({norm_len} chars, {stripped} spacing/format char(s) removed)"
                )
            } else {
                format!("App Password ({norm_len} chars)")
            };
            if is_google_host {
                let looks_google_app_pw =
                    norm_len == 16 && normalized_secret.chars().all(|c| c.is_ascii_lowercase());
                if !looks_google_app_pw {
                    note.push_str(
                        " — note: Google App Passwords are 16 lowercase letters without symbols or digits",
                    );
                }
            }
            note
        }
    }
}

/// Resolves a stored or supplied credential for protocol login without logging secrets.
pub async fn resolve_protocol_credential(
    account_id: Option<&str>,
    auth_method: AuthMethod,
    raw_secret: &str,
) -> Result<(String, bool), String> {
    let normalized = normalize_secret_for_auth(auth_method, raw_secret)?;
    match auth_method {
        AuthMethod::None => Ok((String::new(), false)),
        AuthMethod::PasswordCleartext | AuthMethod::AppPassword => Ok((normalized, false)),
        AuthMethod::OAuth2 => {
            OAuthTokenManager::resolve_secret(account_id, "oauth2", &normalized).await
        }
    }
}

pub fn store_incoming_secret(account_id: &str, secret: &str) -> Result<(), String> {
    if account_id.trim().is_empty() {
        return Err("Account ID is required to store credentials.".to_string());
    }
    CredentialVault::store_secret(account_id, secret)
}

pub fn store_outgoing_secret(account_id: &str, secret: &str) -> Result<(), String> {
    if account_id.trim().is_empty() {
        return Err("Account ID is required to store SMTP credentials.".to_string());
    }
    CredentialVault::store_secret(&outgoing_secret_vault_key(account_id), secret)
}

pub fn load_incoming_secret(account_id: &str) -> Result<Option<String>, String> {
    if account_id.trim().is_empty() {
        return Err("Account ID is required to load credentials.".to_string());
    }
    CredentialVault::get_secret_opt(account_id)
}

/// Loads ONLY the dedicated outgoing SMTP secret for `account_id`, if stored.
pub fn load_dedicated_outgoing_secret(account_id: &str) -> Result<Option<String>, String> {
    if account_id.trim().is_empty() {
        return Err("Account ID is required to load SMTP credentials.".to_string());
    }
    Ok(
        CredentialVault::get_secret_opt(&outgoing_secret_vault_key(account_id))?
            .filter(|s| !s.is_empty()),
    )
}

/// Loads the outgoing SMTP secret for `account_id`, falling back to that SAME
/// account's incoming secret when no separate SMTP credential is stored.
/// Never reads credentials belonging to any other account.
pub fn load_outgoing_secret(account_id: &str) -> Result<Option<String>, String> {
    if let Some(smtp_secret) = load_dedicated_outgoing_secret(account_id)? {
        return Ok(Some(smtp_secret));
    }
    load_incoming_secret(account_id)
}

pub fn delete_account_secrets(account_id: &str) -> Result<(), String> {
    CredentialVault::delete_secret(account_id)?;
    let _ = CredentialVault::delete_secret(&outgoing_secret_vault_key(account_id));
    Ok(())
}

pub fn has_incoming_secret(account_id: &str) -> bool {
    CredentialVault::get_secret_opt(account_id)
        .ok()
        .flatten()
        .is_some_and(|s| !s.trim().is_empty())
}

/// Determines whether an authentication error should abort or allow user retry.
pub fn classify_auth_failure(
    auth_method: AuthMethod,
    raw_secret_present: bool,
) -> AuthErrorOutcome {
    match auth_method {
        AuthMethod::OAuth2 => AuthErrorOutcome::Abort,
        AuthMethod::None => AuthErrorOutcome::Abort,
        AuthMethod::PasswordCleartext | AuthMethod::AppPassword => {
            if raw_secret_present {
                AuthErrorOutcome::Retry
            } else {
                AuthErrorOutcome::Abort
            }
        }
    }
}
