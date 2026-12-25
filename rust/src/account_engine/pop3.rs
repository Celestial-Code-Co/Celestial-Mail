//! Native Rust POP3 account-engine adapter wrapping `CelestialPop3Client`.

use crate::account_engine::account_config::{IncomingServerConfig, SocketSecurity};
use crate::protocols::pop3::{CelestialPop3Client, Pop3SessionConfig};

pub fn to_session_config(
    cfg: &IncomingServerConfig,
    secret: &str,
    use_oauth2: bool,
) -> Pop3SessionConfig {
    Pop3SessionConfig {
        host: cfg.hostname.trim().to_string(),
        port: cfg.port,
        ssl: matches!(cfg.security, SocketSecurity::SslTls),
        starttls: matches!(cfg.security, SocketSecurity::StartTls),
        username: cfg.username.trim().to_string(),
        password: secret.to_string(),
        use_oauth2,
        leave_on_server: cfg.leave_on_server,
    }
}

pub async fn test_connection(
    cfg: &IncomingServerConfig,
    secret: &str,
    use_oauth2: bool,
) -> Result<(), String> {
    let session_cfg = to_session_config(cfg, secret, use_oauth2);
    CelestialPop3Client::test_connection(&session_cfg).await
}
