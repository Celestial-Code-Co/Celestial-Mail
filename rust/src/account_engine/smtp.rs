//! Native Rust SMTP outgoing-server adapter wrapping `CelestialSmtpClient`.
//!
//! Adapted from Thunderbird `protocol_shared/src/outgoing.rs` (MPL-2.0).

use crate::account_engine::account_config::{AuthMethod, OutgoingServerConfig, SocketSecurity};
use crate::account_engine::tls;
use crate::protocols::smtp::{CelestialSmtpClient, SmtpSessionConfig};

pub fn to_session_config(
    cfg: &OutgoingServerConfig,
    secret: &str,
    use_oauth2: bool,
) -> SmtpSessionConfig {
    let is_no_auth = cfg.auth_method == AuthMethod::None;
    let effective_secret = if is_no_auth {
        String::new()
    } else {
        secret.to_string()
    };
    SmtpSessionConfig {
        host: cfg.hostname.trim().to_string(),
        port: cfg.port,
        ssl: matches!(cfg.security, SocketSecurity::SslTls),
        username: if is_no_auth {
            String::new()
        } else {
            cfg.username.trim().to_string()
        },
        password: effective_secret,
        use_oauth2: use_oauth2 && cfg.auth_method == AuthMethod::OAuth2,
    }
}

pub async fn test_connection(
    cfg: &OutgoingServerConfig,
    secret: &str,
    use_oauth2: bool,
) -> Result<(), String> {
    tls::validate_endpoint_security(&cfg.hostname, cfg.port, cfg.security, "SMTP")?;
    if cfg.auth_method != AuthMethod::None && cfg.username.trim().is_empty() {
        return Err("SMTP username is required.".to_string());
    }
    let session_cfg = to_session_config(cfg, secret, use_oauth2);
    CelestialSmtpClient::test_connection(&session_cfg).await
}
