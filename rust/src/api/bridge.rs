use crate::authentication::credentials::CredentialVault;
use crate::providers::provider_config::ProviderRegistry;
use crate::storage::db::MailDatabase;
use crate::storage::models::*;
use crate::synchronization::engine::SyncEngine;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use uuid::Uuid;

static ENGINE: OnceLock<EngineContext> = OnceLock::new();

struct EngineContext {
    db: Arc<MailDatabase>,
    sync_engine: Arc<SyncEngine>,
}

pub fn init_mail_engine(storage_dir: String) -> Result<(), String> {
    let mut db_path = PathBuf::from(storage_dir);
    db_path.push("celestial_mail.db");

    let db = Arc::new(MailDatabase::new(db_path).map_err(|e| format!("DB init error: {}", e))?);
    let sync_engine = Arc::new(SyncEngine::new(db.clone()));

    // Start background sync every 5 minutes
    SyncEngine::start_background_sync(sync_engine.clone(), 300, None);

    let ctx = EngineContext { db, sync_engine };
    let _ = ENGINE.set(ctx);
    Ok(())
}

fn get_engine() -> Result<&'static EngineContext, String> {
    ENGINE
        .get()
        .ok_or_else(|| "Mail engine is not initialized. Call init_mail_engine first.".to_string())
}

pub fn add_account(
    email: String,
    display_name: String,
    password: Option<String>,
    provider_type: Option<String>,
    imap_host: Option<String>,
    imap_port: Option<u16>,
    smtp_host: Option<String>,
    smtp_port: Option<u16>,
) -> Result<AccountRecord, String> {
    let provider_type = provider_type.unwrap_or_default();

    let ctx = get_engine()?;
    let id = format!("acc_{}", Uuid::new_v4().simple());

    let preset = ProviderRegistry::get_preset_for_email(&email);
    let prov_type = if provider_type.is_empty() {
        preset
            .as_ref()
            .map(|p| p.name.to_string())
            .unwrap_or_else(|| "custom".to_string())
    } else {
        provider_type
    };

    let i_host = imap_host
        .or_else(|| preset.as_ref().map(|p| p.imap_host.to_string()))
        .unwrap_or_default();
    let i_port = imap_port
        .or_else(|| preset.as_ref().map(|p| p.imap_port))
        .unwrap_or(993);
    let i_ssl = preset.as_ref().map(|p| p.imap_ssl).unwrap_or(true);

    let s_host = smtp_host
        .or_else(|| preset.as_ref().map(|p| p.smtp_host.to_string()))
        .unwrap_or_default();
    let s_port = smtp_port
        .or_else(|| preset.as_ref().map(|p| p.smtp_port))
        .unwrap_or(465);
    let s_ssl = preset.as_ref().map(|p| p.smtp_ssl).unwrap_or(true);

    let record = AccountRecord {
        id: id.clone(),
        email: email.clone(),
        display_name,
        provider_type: prov_type,
        incoming_protocol: "imap".to_string(),
        auth_mode: "password".to_string(),
        imap_host: i_host,
        imap_port: i_port,
        imap_ssl: i_ssl,
        smtp_host: s_host,
        smtp_port: s_port,
        smtp_ssl: s_ssl,
        is_active: true,
        created_at: chrono::Utc::now().timestamp_millis(),
        incoming_username: Some(email.clone()),
        incoming_security: if i_ssl { "ssl_tls" } else { "starttls" }.to_string(),
        smtp_username: Some(email.clone()),
        smtp_security: if s_ssl { "ssl_tls" } else { "starttls" }.to_string(),
        smtp_auth_mode: "password".to_string(),
        leave_on_server: true,
        oauth_config_json: None,
    };

    ctx.db.insert_account(&record).map_err(|e| e.to_string())?;

    // Securely persist password in Windows DPAPI
    if let Some(pwd) = password {
        CredentialVault::store_secret(&id, &pwd)?;
    }

    Ok(record)
}

pub fn get_accounts() -> Result<Vec<AccountRecord>, String> {
    let ctx = get_engine()?;
    ctx.db.get_accounts().map_err(|e| e.to_string())
}

pub fn get_folders(account_id: String) -> Result<Vec<FolderRecord>, String> {
    let ctx = get_engine()?;
    ctx.db.get_folders(&account_id).map_err(|e| e.to_string())
}

pub fn get_messages(
    folder_id: String,
    limit: u32,
    offset: u32,
) -> Result<Vec<MessageRecord>, String> {
    let ctx = get_engine()?;
    ctx.db
        .get_messages(&folder_id, limit, offset)
        .map_err(|e| e.to_string())
}

pub async fn sync_account(account_id: String) -> Result<SyncResultRecord, String> {
    let ctx = get_engine()?;
    ctx.sync_engine.sync_account(&account_id).await
}

pub fn queue_email(
    account_id: String,
    to: Vec<String>,
    cc: Vec<String>,
    bcc: Vec<String>,
    subject: String,
    body_text: String,
    body_html: Option<String>,
) -> Result<String, String> {
    let ctx = get_engine()?;
    let id = format!("out_{}", Uuid::new_v4().simple());

    let record = OutboxMessageRecord {
        id: id.clone(),
        account_id,
        to_recipients: to,
        cc_recipients: cc,
        bcc_recipients: bcc,
        subject,
        body_text,
        body_html,
        attachments_json: "[]".to_string(),
        status: "pending".to_string(),
        error_message: None,
        created_at: chrono::Utc::now().timestamp_millis(),
        scheduled_at: None,
    };

    ctx.db.enqueue_outbox(&record).map_err(|e| e.to_string())?;
    Ok(id)
}

pub fn mark_read(message_id: String, is_read: bool) -> Result<(), String> {
    let ctx = get_engine()?;
    ctx.db
        .set_read(&message_id, is_read)
        .map_err(|e| e.to_string())
}

pub fn set_starred(message_id: String, is_starred: bool) -> Result<(), String> {
    let ctx = get_engine()?;
    ctx.db
        .set_starred(&message_id, is_starred)
        .map_err(|e| e.to_string())
}

pub fn move_message(message_id: String, target_folder_id: String) -> Result<(), String> {
    let ctx = get_engine()?;
    ctx.db
        .move_message(&message_id, &target_folder_id)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

pub fn delete_message(message_id: String) -> Result<(), String> {
    let ctx = get_engine()?;
    ctx.db
        .delete_message(&message_id)
        .map_err(|e| e.to_string())
}
