//! Maps `AccountConfig` to/from persistent `AccountRecord` storage in `MailDatabase`
//! (backed by encrypted `.cst` container storage) without storing any plaintext secrets.

use crate::account_engine::account_config::{
    AccountConfig, AuthMethod, IncomingProtocol, IncomingServerConfig, OAuth2Config,
    OutgoingServerConfig, SocketSecurity,
};
use crate::storage::db::MailDatabase;
use crate::storage::models::AccountRecord;

pub fn to_record(cfg: &AccountConfig) -> AccountRecord {
    let oauth_config_json = cfg
        .oauth2
        .as_ref()
        .and_then(|o| serde_json::to_string(o).ok());
    AccountRecord {
        id: cfg.id.clone(),
        email: cfg.email.trim().to_string(),
        display_name: cfg.display_name.trim().to_string(),
        provider_type: cfg.provider_name.trim().to_string(),
        incoming_protocol: cfg.incoming.protocol.as_str().to_string(),
        auth_mode: cfg.incoming.auth_method.as_str().to_string(),
        imap_host: cfg.incoming.hostname.trim().to_string(),
        imap_port: cfg.incoming.port,
        imap_ssl: cfg.incoming.security.is_implicit_ssl(),
        smtp_host: cfg.outgoing.hostname.trim().to_string(),
        smtp_port: cfg.outgoing.port,
        smtp_ssl: cfg.outgoing.security.is_implicit_ssl(),
        is_active: cfg.is_active,
        created_at: cfg.created_at,
        incoming_username: Some(cfg.incoming.username.trim().to_string()).filter(|s| !s.is_empty()),
        incoming_security: cfg.incoming.security.as_str().to_string(),
        smtp_username: Some(cfg.outgoing.username.trim().to_string()).filter(|s| !s.is_empty()),
        smtp_security: cfg.outgoing.security.as_str().to_string(),
        smtp_auth_mode: cfg.outgoing.auth_method.as_str().to_string(),
        leave_on_server: cfg.incoming.leave_on_server,
        oauth_config_json,
    }
}

pub fn from_record(rec: &AccountRecord) -> AccountConfig {
    let incoming_protocol =
        IncomingProtocol::from_lossy(&rec.incoming_protocol).unwrap_or(IncomingProtocol::Imap);
    let incoming_security =
        SocketSecurity::from_lossy(&rec.incoming_security, rec.imap_ssl, rec.imap_port, false);
    let smtp_security =
        SocketSecurity::from_lossy(&rec.smtp_security, rec.smtp_ssl, rec.smtp_port, true);
    let incoming_username = rec
        .incoming_username
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&rec.email)
        .to_string();
    let smtp_username = rec
        .smtp_username
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&incoming_username)
        .to_string();
    let oauth2 = rec
        .oauth_config_json
        .as_deref()
        .and_then(|raw| serde_json::from_str::<OAuth2Config>(raw).ok());
    AccountConfig {
        id: rec.id.clone(),
        email: rec.email.clone(),
        display_name: rec.display_name.clone(),
        provider_name: rec.provider_type.clone(),
        incoming: IncomingServerConfig {
            protocol: incoming_protocol,
            hostname: rec.imap_host.clone(),
            port: rec.imap_port,
            security: incoming_security,
            auth_method: AuthMethod::from_lossy(&rec.auth_mode),
            username: incoming_username,
            leave_on_server: rec.leave_on_server,
        },
        outgoing: OutgoingServerConfig {
            hostname: rec.smtp_host.clone(),
            port: rec.smtp_port,
            security: smtp_security,
            auth_method: AuthMethod::from_lossy(&rec.smtp_auth_mode),
            username: smtp_username,
        },
        oauth2,
        is_active: rec.is_active,
        created_at: rec.created_at,
    }
}

pub fn save_account(db: &MailDatabase, cfg: &AccountConfig) -> Result<(), String> {
    db.insert_account(&to_record(cfg))
        .map_err(|e| format!("Failed to persist account '{}': {e}", cfg.email))
}

pub fn update_account(db: &MailDatabase, cfg: &AccountConfig) -> Result<(), String> {
    db.update_account(&to_record(cfg))
        .map_err(|e| format!("Failed to update account '{}': {e}", cfg.email))
}

pub fn load_account(db: &MailDatabase, account_id: &str) -> Result<Option<AccountConfig>, String> {
    db.get_account(account_id)
        .map(|opt| opt.map(|r| from_record(&r)))
        .map_err(|e| format!("Failed to load account '{account_id}': {e}"))
}

pub fn list_accounts(db: &MailDatabase) -> Result<Vec<AccountConfig>, String> {
    db.get_accounts()
        .map(|rows| rows.into_iter().map(|r| from_record(&r)).collect())
        .map_err(|e| format!("Failed to list accounts: {e}"))
}

pub fn delete_account(db: &MailDatabase, account_id: &str) -> Result<(), String> {
    db.delete_account(account_id)
        .map_err(|e| format!("Failed to remove account '{account_id}': {e}"))
}
