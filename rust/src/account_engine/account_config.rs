//! Core account configuration types with redacted `Debug` formatting so secrets
//! never leak into logs or diagnostics.
//!
//! Adapted from Thunderbird `protocol_shared/src/authentication/auth_cache_manager.rs`
//! and `protocol_shared/src/outgoing.rs` (MPL-2.0).

use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IncomingProtocol {
    Imap,
    Pop3,
}

impl IncomingProtocol {
    pub fn as_str(&self) -> &'static str {
        match self {
            IncomingProtocol::Imap => "imap",
            IncomingProtocol::Pop3 => "pop3",
        }
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            IncomingProtocol::Imap => "IMAP",
            IncomingProtocol::Pop3 => "POP3",
        }
    }

    pub fn from_lossy(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "imap" | "imaps" => Ok(IncomingProtocol::Imap),
            "pop3" | "pop" | "pop3s" => Ok(IncomingProtocol::Pop3),
            other => Err(format!("Unsupported incoming mail protocol: '{other}'")),
        }
    }

    pub fn default_port(&self, security: SocketSecurity) -> u16 {
        match (self, security) {
            (IncomingProtocol::Imap, SocketSecurity::SslTls) => 993,
            (IncomingProtocol::Imap, SocketSecurity::StartTls) => 143,
            (IncomingProtocol::Imap, SocketSecurity::NoneLocalOnly) => 143,
            (IncomingProtocol::Pop3, SocketSecurity::SslTls) => 995,
            (IncomingProtocol::Pop3, SocketSecurity::StartTls) => 110,
            (IncomingProtocol::Pop3, SocketSecurity::NoneLocalOnly) => 110,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SocketSecurity {
    SslTls,
    #[serde(alias = "starttls")]
    StartTls,
    #[serde(alias = "none", alias = "plain")]
    NoneLocalOnly,
}

impl SocketSecurity {
    pub fn as_str(&self) -> &'static str {
        match self {
            SocketSecurity::SslTls => "ssl_tls",
            SocketSecurity::StartTls => "starttls",
            SocketSecurity::NoneLocalOnly => "none",
        }
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            SocketSecurity::SslTls => "SSL/TLS",
            SocketSecurity::StartTls => "STARTTLS",
            SocketSecurity::NoneLocalOnly => "None (local only)",
        }
    }

    pub fn from_lossy(raw: &str, legacy_ssl_flag: bool, port: u16, is_smtp: bool) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ssl_tls" | "ssl" | "tls" | "implicit_tls" | "ssltls" => SocketSecurity::SslTls,
            "starttls" | "start_tls" => SocketSecurity::StartTls,
            "none" | "plain" | "plaintext" | "none_local_only" => SocketSecurity::NoneLocalOnly,
            _ => {
                if is_smtp {
                    if port == 465 || (legacy_ssl_flag && port != 587 && port != 2525 && port != 25)
                    {
                        SocketSecurity::SslTls
                    } else if matches!(port, 25 | 587 | 2525) || !legacy_ssl_flag {
                        SocketSecurity::StartTls
                    } else {
                        SocketSecurity::SslTls
                    }
                } else if legacy_ssl_flag {
                    SocketSecurity::SslTls
                } else {
                    SocketSecurity::StartTls
                }
            }
        }
    }

    pub fn is_implicit_ssl(&self) -> bool {
        matches!(self, SocketSecurity::SslTls)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthMethod {
    PasswordCleartext,
    AppPassword,
    OAuth2,
    None,
}

impl AuthMethod {
    pub fn as_str(&self) -> &'static str {
        match self {
            AuthMethod::PasswordCleartext => "password",
            AuthMethod::AppPassword => "app_password",
            AuthMethod::OAuth2 => "oauth2",
            AuthMethod::None => "none",
        }
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            AuthMethod::PasswordCleartext => "Normal Password",
            AuthMethod::AppPassword => "App Password",
            AuthMethod::OAuth2 => "OAuth2 (Optional)",
            AuthMethod::None => "No Authentication",
        }
    }

    pub fn from_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "app_password" | "apppassword" | "app-password" => AuthMethod::AppPassword,
            "oauth2" | "xoauth2" | "oauth" => AuthMethod::OAuth2,
            "none" | "no_auth" => AuthMethod::None,
            _ => AuthMethod::PasswordCleartext,
        }
    }

    pub fn uses_oauth2(&self) -> bool {
        matches!(self, AuthMethod::OAuth2)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigSource {
    Preset,
    Ispdb,
    DomainAutoconfig,
    DnsMxHint,
    DnsSrv,
    Probed,
    Manual,
    Verified,
}

impl ConfigSource {
    pub fn display_name(&self) -> &'static str {
        match self {
            ConfigSource::Preset => "Known Provider",
            ConfigSource::Ispdb => "Mozilla ISPDB",
            ConfigSource::DomainAutoconfig => "Domain Autoconfig",
            ConfigSource::DnsMxHint => "DNS MX Detection",
            ConfigSource::DnsSrv => "DNS SRV (RFC 6186)",
            ConfigSource::Probed => "Server Probe",
            ConfigSource::Manual => "Manual Configuration",
            ConfigSource::Verified => "Verified Connection",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigConfidence {
    High,
    Medium,
    Low,
}

/// Optional, provider-independent OAuth2 capability metadata (contains NO client secrets).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OAuth2Config {
    pub issuer: Option<String>,
    pub authorize_endpoint: Option<String>,
    pub token_endpoint: String,
    pub client_id: String,
    #[serde(default)]
    pub scopes: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IncomingServerConfig {
    pub protocol: IncomingProtocol,
    pub hostname: String,
    pub port: u16,
    pub security: SocketSecurity,
    pub auth_method: AuthMethod,
    pub username: String,
    #[serde(default = "default_true")]
    pub leave_on_server: bool,
}

fn default_true() -> bool {
    true
}

impl fmt::Debug for IncomingServerConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IncomingServerConfig")
            .field("protocol", &self.protocol)
            .field("hostname", &self.hostname)
            .field("port", &self.port)
            .field("security", &self.security)
            .field("auth_method", &self.auth_method)
            .field("username", &self.username)
            .field("leave_on_server", &self.leave_on_server)
            .finish()
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OutgoingServerConfig {
    pub hostname: String,
    pub port: u16,
    pub security: SocketSecurity,
    pub auth_method: AuthMethod,
    pub username: String,
}

impl fmt::Debug for OutgoingServerConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OutgoingServerConfig")
            .field("hostname", &self.hostname)
            .field("port", &self.port)
            .field("security", &self.security)
            .field("auth_method", &self.auth_method)
            .field("username", &self.username)
            .finish()
    }
}

/// Complete, non-secret configuration for a Celestial Mail account.
/// Passwords and OAuth tokens are never embedded here; they live exclusively
/// in OS-backed secure storage (`CredentialVault`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountConfig {
    pub id: String,
    pub email: String,
    pub display_name: String,
    pub provider_name: String,
    pub incoming: IncomingServerConfig,
    pub outgoing: OutgoingServerConfig,
    #[serde(default)]
    pub oauth2: Option<OAuth2Config>,
    pub is_active: bool,
    pub created_at: i64,
}

impl AccountConfig {
    pub fn validate(&self) -> Result<(), String> {
        let email = self.email.trim();
        if !is_valid_email(email) {
            return Err("Enter a valid email address (for example, name@example.com).".to_string());
        }
        validate_hostname(
            &self.incoming.hostname,
            self.incoming.protocol.display_name(),
        )?;
        validate_hostname(&self.outgoing.hostname, "SMTP")?;
        crate::account_engine::tls::validate_endpoint_security(
            self.incoming.hostname.trim(),
            self.incoming.port,
            self.incoming.security,
            self.incoming.protocol.display_name(),
        )?;
        crate::account_engine::tls::validate_endpoint_security(
            self.outgoing.hostname.trim(),
            self.outgoing.port,
            self.outgoing.security,
            "SMTP",
        )?;
        validate_username(
            &self.incoming.username,
            self.incoming.auth_method,
            self.incoming.protocol.display_name(),
        )?;
        validate_username(&self.outgoing.username, self.outgoing.auth_method, "SMTP")?;
        if let Some(ref oauth) = self.oauth2 {
            if oauth.token_endpoint.trim().is_empty() || oauth.client_id.trim().is_empty() {
                return Err(
                    "OAuth2 configuration requires a token endpoint and client ID.".to_string(),
                );
            }
            if !oauth.token_endpoint.trim().starts_with("https://")
                && !oauth.token_endpoint.trim().starts_with("http://127.0.0.1")
                && !oauth.token_endpoint.trim().starts_with("http://localhost")
            {
                return Err("OAuth2 token endpoint must use HTTPS.".to_string());
            }
        }
        Ok(())
    }

    /// Validates that a configuration is bound to the exact expected account ID
    /// and email, preventing accidental cross-account credential reuse.
    pub fn validate_account_association(
        &self,
        expected_account_id: &str,
        expected_email: &str,
    ) -> Result<(), String> {
        if expected_account_id.trim().is_empty() || self.id.trim() != expected_account_id.trim() {
            return Err(
                "Account configuration does not match the requested account ID.".to_string(),
            );
        }
        if !expected_email.trim().is_empty()
            && !self
                .email
                .trim()
                .eq_ignore_ascii_case(expected_email.trim())
        {
            return Err(
                "Account configuration email does not match the saved account record.".to_string(),
            );
        }
        self.validate()
    }
}

pub fn validate_hostname(raw: &str, label: &str) -> Result<(), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("{label} server hostname is required."));
    }
    if trimmed.contains("://") {
        return Err(format!(
            "{label} server hostname must not include a URL scheme (for example, use mail.example.com)."
        ));
    }
    if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!(
            "{label} server hostname must not contain spaces or control characters."
        ));
    }
    if trimmed.contains('/') {
        return Err(format!(
            "{label} server hostname must not contain path characters."
        ));
    }
    Ok(())
}

pub fn validate_username(raw: &str, auth_method: AuthMethod, label: &str) -> Result<(), String> {
    if raw.contains('\r') || raw.contains('\n') {
        return Err(format!(
            "{label} username contains invalid line-break characters."
        ));
    }
    if auth_method != AuthMethod::None && raw.trim().is_empty() {
        return Err(format!("{label} username is required."));
    }
    Ok(())
}

pub fn is_valid_email(raw: &str) -> bool {
    let trimmed = raw.trim();
    let Some((local, domain)) = trimmed.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.is_empty()
        && !domain.contains('@')
        && !trimmed.chars().any(char::is_whitespace)
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
}

pub fn extract_domain(email: &str) -> Option<String> {
    let (_, domain) = email.trim().rsplit_once('@')?;
    let clean = domain.trim().trim_end_matches('.').to_ascii_lowercase();
    if clean.is_empty() || !clean.contains('.') {
        return None;
    }
    Some(clean)
}

pub fn expand_username_template(template: &str, email: &str) -> String {
    let trimmed_email = email.trim();
    let (local, domain) = trimmed_email.split_once('@').unwrap_or((trimmed_email, ""));
    let raw = template.trim();
    if raw.is_empty() {
        return trimmed_email.to_string();
    }
    raw.replace("%EMAILADDRESS%", trimmed_email)
        .replace("%EMAILLOCALPART%", local)
        .replace("%EMAILDOMAIN%", domain)
        .replace("%REALNAME%", local)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_thunderbird_username_placeholders() {
        assert_eq!(
            expand_username_template("%EMAILADDRESS%", "alice@example.org"),
            "alice@example.org"
        );
        assert_eq!(
            expand_username_template("%EMAILLOCALPART%", "alice@example.org"),
            "alice"
        );
        assert_eq!(
            expand_username_template("%EMAILDOMAIN%\\user", "alice@example.org"),
            "example.org\\user"
        );
    }

    #[test]
    fn validates_email_and_domain() {
        assert!(is_valid_email("alice@example.org"));
        assert!(!is_valid_email("not-an-email"));
        assert!(!is_valid_email("a@b@c.com"));
        assert!(!is_valid_email("alice@localhost"));
        assert_eq!(
            extract_domain("Alice@Example.ORG."),
            Some("example.org".to_string())
        );
    }
}
