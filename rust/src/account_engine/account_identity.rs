//! Account identity management (display name, email, reply-to, signature).

use crate::storage::db::MailDatabase;
use crate::storage::models::AccountIdentityRecord;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountIdentity {
    pub id: String,
    pub account_id: String,
    pub display_name: String,
    pub email: String,
    pub reply_to: Option<String>,
    pub signature: Option<String>,
    pub is_default: bool,
    pub created_at: i64,
}

impl From<AccountIdentityRecord> for AccountIdentity {
    fn from(r: AccountIdentityRecord) -> Self {
        Self {
            id: r.id,
            account_id: r.account_id,
            display_name: r.display_name,
            email: r.email,
            reply_to: r.reply_to,
            signature: r.signature,
            is_default: r.is_default,
            created_at: r.created_at,
        }
    }
}

impl From<AccountIdentity> for AccountIdentityRecord {
    fn from(i: AccountIdentity) -> Self {
        Self {
            id: i.id,
            account_id: i.account_id,
            display_name: i.display_name,
            email: i.email,
            reply_to: i.reply_to,
            signature: i.signature,
            is_default: i.is_default,
            created_at: i.created_at,
        }
    }
}

pub fn create_default_identity(
    db: &MailDatabase,
    account_id: &str,
    display_name: &str,
    email: &str,
) -> Result<AccountIdentity, String> {
    let resolved_name = if display_name.trim().is_empty() {
        email.split('@').next().unwrap_or("Account").to_string()
    } else {
        display_name.trim().to_string()
    };
    let identity = AccountIdentity {
        id: format!("id_{}", Uuid::new_v4().simple()),
        account_id: account_id.to_string(),
        display_name: resolved_name,
        email: email.trim().to_string(),
        reply_to: None,
        signature: None,
        is_default: true,
        created_at: chrono::Utc::now().timestamp_millis(),
    };
    db.save_account_identity(&identity.clone().into())
        .map_err(|e| format!("Failed to save default account identity: {e}"))?;
    Ok(identity)
}

pub fn list_identities(
    db: &MailDatabase,
    account_id: &str,
) -> Result<Vec<AccountIdentity>, String> {
    db.get_account_identities(account_id)
        .map(|rows| rows.into_iter().map(AccountIdentity::from).collect())
        .map_err(|e| format!("Failed to load account identities: {e}"))
}
