//! Native Rust IMAP account-engine adapter wrapping `CelestialImapClient`.

use crate::account_engine::account_config::{IncomingServerConfig, SocketSecurity};
use crate::protocols::imap::{CelestialImapClient, ImapSessionConfig};

pub fn to_session_config(
    cfg: &IncomingServerConfig,
    secret: &str,
    use_oauth2: bool,
) -> ImapSessionConfig {
    ImapSessionConfig {
        host: cfg.hostname.trim().to_string(),
        port: cfg.port,
        ssl: matches!(cfg.security, SocketSecurity::SslTls),
        username: cfg.username.trim().to_string(),
        password: secret.to_string(),
        use_oauth2,
    }
}

pub async fn test_connection(
    cfg: &IncomingServerConfig,
    secret: &str,
    use_oauth2: bool,
) -> Result<(), String> {
    let session_cfg = to_session_config(cfg, secret, use_oauth2);
    CelestialImapClient::test_connection(&session_cfg).await
}
