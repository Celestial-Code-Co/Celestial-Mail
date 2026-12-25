//! Unified native Rust account lifecycle manager.
//!
//! Coordinates validation, duplicate protection, OS Credential Manager storage,
//! `.cst`/SQLite persistence, default folders, and default identity creation.

use crate::account_engine::account_config::{
    AccountConfig, AuthMethod, IncomingProtocol, IncomingServerConfig, OAuth2Config,
    OutgoingServerConfig, SocketSecurity,
};
use crate::account_engine::account_identity::create_default_identity;
use crate::account_engine::account_persistence;
use crate::account_engine::authentication::{
    delete_account_secrets, has_incoming_secret, normalize_secret_for_auth,
    outgoing_secret_vault_key, store_incoming_secret, store_outgoing_secret,
};
use crate::authentication::credentials::CredentialVault;
use crate::storage::db::MailDatabase;
use crate::storage::models::{AccountRecord, AccountWithStatusRecord, FolderRecord};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Deserialize)]
pub struct CreateAccountRequest {
    pub email: String,
    pub display_name: String,
    pub provider_name: Option<String>,
    pub incoming_protocol: String,
    pub incoming_host: String,
    pub incoming_port: u16,
    pub incoming_security: String,
    pub incoming_auth_method: Option<String>,
    pub incoming_username: Option<String>,
    pub incoming_password: Option<String>,
    #[serde(default = "default_true")]
    pub leave_on_server: bool,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_security: String,
    pub smtp_auth_method: Option<String>,
    pub smtp_username: Option<String>,
    pub smtp_password: Option<String>,
    pub oauth2: Option<OAuth2Config>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateAccountRequest {
    pub id: String,
    pub display_name: Option<String>,
    pub provider_name: Option<String>,
    pub incoming_protocol: Option<String>,
    pub incoming_host: Option<String>,
    pub incoming_port: Option<u16>,
    pub incoming_security: Option<String>,
    pub incoming_auth_method: Option<String>,
    pub incoming_username: Option<String>,
    pub incoming_password: Option<String>,
    pub leave_on_server: Option<bool>,
    pub smtp_host: Option<String>,
    pub smtp_port: Option<u16>,
    pub smtp_security: Option<String>,
    pub smtp_auth_method: Option<String>,
    pub smtp_username: Option<String>,
    pub smtp_password: Option<String>,
    pub oauth2: Option<Option<OAuth2Config>>,
    pub is_active: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AccountSummary {
    pub config: AccountConfig,
    pub has_credentials: bool,
}

pub struct AccountManager;

impl AccountManager {
    pub fn create_account(
        db: &MailDatabase,
        req: CreateAccountRequest,
    ) -> Result<(AccountRecord, AccountWithStatusRecord), String> {
        let email = req.email.trim().to_string();
        let existing = db.get_accounts().map_err(|e| e.to_string())?;
        if existing
            .iter()
            .any(|a| a.email.eq_ignore_ascii_case(&email))
        {
            return Err(format!(
                "An account for {email} is already configured. Edit the existing account instead."
            ));
        }

        let incoming_protocol = IncomingProtocol::from_lossy(&req.incoming_protocol)?;
        let incoming_security =
            SocketSecurity::from_lossy(&req.incoming_security, true, req.incoming_port, false);
        let smtp_security = SocketSecurity::from_lossy(
            &req.smtp_security,
            req.smtp_port == 465,
            req.smtp_port,
            true,
        );
        let incoming_auth = req
            .incoming_auth_method
            .as_deref()
            .map(AuthMethod::from_lossy)
            .unwrap_or(AuthMethod::PasswordCleartext);
        let smtp_auth = req
            .smtp_auth_method
            .as_deref()
            .map(AuthMethod::from_lossy)
            .unwrap_or(incoming_auth);
        let incoming_username = req
            .incoming_username
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&email)
            .to_string();
        let smtp_username = req
            .smtp_username
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&incoming_username)
            .to_string();

        let id = format!("acc_{}", Uuid::new_v4().simple());
        let display_name = if req.display_name.trim().is_empty() {
            email.split('@').next().unwrap_or("Account").to_string()
        } else {
            req.display_name.trim().to_string()
        };
        let provider_name = req
            .provider_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(if incoming_protocol == IncomingProtocol::Pop3 {
                "POP3"
            } else {
                "IMAP"
            })
            .to_string();

        let cfg = AccountConfig {
            id: id.clone(),
            email: email.clone(),
            display_name: display_name.clone(),
            provider_name,
            incoming: IncomingServerConfig {
                protocol: incoming_protocol,
                hostname: req.incoming_host.trim().to_string(),
                port: req.incoming_port,
                security: incoming_security,
                auth_method: incoming_auth,
                username: incoming_username,
                leave_on_server: req.leave_on_server,
            },
            outgoing: OutgoingServerConfig {
                hostname: req.smtp_host.trim().to_string(),
                port: req.smtp_port,
                security: smtp_security,
                auth_method: smtp_auth,
                username: smtp_username,
            },
            oauth2: req.oauth2,
            is_active: true,
            created_at: chrono::Utc::now().timestamp_millis(),
        };
        cfg.validate()?;

        let mut has_credentials = false;
        if let Some(ref pwd) = req.incoming_password {
            if !pwd.is_empty() && cfg.incoming.auth_method != AuthMethod::None {
                let normalized = normalize_secret_for_auth(cfg.incoming.auth_method, pwd)?;
                store_incoming_secret(&id, &normalized)?;
                has_credentials = true;
            }
        }
        if let Some(ref smtp_pwd) = req.smtp_password {
            if !smtp_pwd.is_empty() && cfg.outgoing.auth_method != AuthMethod::None {
                let normalized_smtp =
                    normalize_secret_for_auth(cfg.outgoing.auth_method, smtp_pwd)?;
                if let Err(e) = store_outgoing_secret(&id, &normalized_smtp) {
                    let _ = delete_account_secrets(&id);
                    return Err(e);
                }
            }
        }

        let _batch = db.begin_cst_batch();
        if let Err(e) = account_persistence::save_account(db, &cfg) {
            let _ = delete_account_secrets(&id);
            return Err(e);
        }

        let default_folders = [
            ("Inbox", "INBOX", "inbox"),
            ("Sent", "Sent", "sent"),
            ("Drafts", "Drafts", "drafts"),
            ("Archive", "Archive", "archive"),
            ("Trash", "Trash", "trash"),
            ("Spam", "Spam", "spam"),
        ];
        for (name, server_path, ftype) in default_folders {
            let fld = FolderRecord {
                id: format!("fld_{id}_{ftype}"),
                account_id: id.clone(),
                name: name.to_string(),
                server_path: server_path.to_string(),
                folder_type: ftype.to_string(),
                total_count: 0,
                unread_count: 0,
                parent_id: None,
                is_favorite: false,
                is_local_only: cfg.incoming.protocol == IncomingProtocol::Pop3,
                sort_order: 0,
            };
            let _ = db.insert_folder(&fld);
        }
        let _ = create_default_identity(db, &id, &display_name, &email);

        let record = account_persistence::to_record(&cfg);
        let status = AccountWithStatusRecord {
            account: record.clone(),
            auto_sync_enabled: true,
            has_credentials,
            last_sync_time: 0,
            sync_status: if has_credentials {
                "not_connected".to_string()
            } else {
                "auth_required".to_string()
            },
            last_error: if has_credentials {
                None
            } else {
                Some("Credentials required".to_string())
            },
            messages_retrieved: 0,
            messages_updated: 0,
            unread_count: 0,
            total_count: 0,
        };
        Ok((record, status))
    }

    pub fn update_account(
        db: &MailDatabase,
        req: UpdateAccountRequest,
    ) -> Result<AccountRecord, String> {
        let mut cfg = account_persistence::load_account(db, &req.id)?
            .ok_or_else(|| format!("Account '{}' not found.", req.id))?;

        if let Some(dn) = req.display_name {
            cfg.display_name = dn.trim().to_string();
        }
        if let Some(pn) = req.provider_name {
            cfg.provider_name = pn.trim().to_string();
        }
        if let Some(p) = req.incoming_protocol {
            cfg.incoming.protocol = IncomingProtocol::from_lossy(&p)?;
        }
        if let Some(h) = req.incoming_host {
            cfg.incoming.hostname = h.trim().to_string();
        }
        if let Some(port) = req.incoming_port {
            cfg.incoming.port = port;
        }
        if let Some(sec) = req.incoming_security {
            cfg.incoming.security = SocketSecurity::from_lossy(
                &sec,
                cfg.incoming.security.is_implicit_ssl(),
                cfg.incoming.port,
                false,
            );
        }
        if let Some(am) = req.incoming_auth_method {
            cfg.incoming.auth_method = AuthMethod::from_lossy(&am);
        }
        if let Some(u) = req.incoming_username {
            if !u.trim().is_empty() {
                cfg.incoming.username = u.trim().to_string();
            }
        }
        if let Some(los) = req.leave_on_server {
            cfg.incoming.leave_on_server = los;
        }
        if let Some(h) = req.smtp_host {
            cfg.outgoing.hostname = h.trim().to_string();
        }
        if let Some(port) = req.smtp_port {
            cfg.outgoing.port = port;
        }
        if let Some(sec) = req.smtp_security {
            cfg.outgoing.security = SocketSecurity::from_lossy(
                &sec,
                cfg.outgoing.security.is_implicit_ssl(),
                cfg.outgoing.port,
                true,
            );
        }
        if let Some(am) = req.smtp_auth_method {
            cfg.outgoing.auth_method = AuthMethod::from_lossy(&am);
        }
        if let Some(u) = req.smtp_username {
            if !u.trim().is_empty() {
                cfg.outgoing.username = u.trim().to_string();
            }
        }
        if let Some(oauth_opt) = req.oauth2 {
            cfg.oauth2 = oauth_opt;
        }
        if let Some(active) = req.is_active {
            cfg.is_active = active;
        }
        cfg.validate_account_association(&req.id, &cfg.email)?;

        let mut updated_incoming_secret = false;
        if let Some(ref pwd) = req.incoming_password {
            if !pwd.is_empty() && cfg.incoming.auth_method != AuthMethod::None {
                let normalized = normalize_secret_for_auth(cfg.incoming.auth_method, pwd)?;
                store_incoming_secret(&cfg.id, &normalized)?;
                updated_incoming_secret = true;
            }
        }
        if let Some(ref smtp_pwd) = req.smtp_password {
            if !smtp_pwd.is_empty() && cfg.outgoing.auth_method != AuthMethod::None {
                let normalized_smtp =
                    normalize_secret_for_auth(cfg.outgoing.auth_method, smtp_pwd)?;
                store_outgoing_secret(&cfg.id, &normalized_smtp)?;
            }
        } else if updated_incoming_secret
            && cfg.outgoing.auth_method == cfg.incoming.auth_method
            && cfg
                .outgoing
                .username
                .eq_ignore_ascii_case(&cfg.incoming.username)
        {
            // Clear any stale dedicated `<id>.smtp` entry when the account shares
            // incoming/outgoing credentials and the user updated the main password.
            let _ = CredentialVault::delete_secret(&outgoing_secret_vault_key(&cfg.id));
        }

        account_persistence::update_account(db, &cfg)?;
        Ok(account_persistence::to_record(&cfg))
    }

    pub fn remove_account(db: &MailDatabase, account_id: &str) -> Result<(), String> {
        account_persistence::delete_account(db, account_id)?;
        let _ = delete_account_secrets(account_id);
        Ok(())
    }

    pub fn list_summaries(db: &MailDatabase) -> Result<Vec<AccountSummary>, String> {
        let configs = account_persistence::list_accounts(db)?;
        Ok(configs
            .into_iter()
            .map(|config| {
                let has_credentials = has_incoming_secret(&config.id);
                AccountSummary {
                    config,
                    has_credentials,
                }
            })
            .collect())
    }
}
