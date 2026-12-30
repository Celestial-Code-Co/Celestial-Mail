use serde::{Deserialize, Serialize};

fn default_incoming_protocol() -> String {
    "imap".to_string()
}

fn default_auth_mode() -> String {
    "password".to_string()
}

fn default_socket_security_tls() -> String {
    "ssl_tls".to_string()
}

fn default_leave_on_server() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountRecord {
    pub id: String,
    pub email: String,
    pub display_name: String,
    pub provider_type: String,
    #[serde(default = "default_incoming_protocol")]
    pub incoming_protocol: String,
    #[serde(default = "default_auth_mode")]
    pub auth_mode: String,
    pub imap_host: String,
    pub imap_port: u16,
    pub imap_ssl: bool,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_ssl: bool,
    pub is_active: bool,
    pub created_at: i64,
    #[serde(default)]
    pub incoming_username: Option<String>,
    #[serde(default = "default_socket_security_tls")]
    pub incoming_security: String,
    #[serde(default)]
    pub smtp_username: Option<String>,
    #[serde(default = "default_socket_security_tls")]
    pub smtp_security: String,
    #[serde(default = "default_auth_mode")]
    pub smtp_auth_mode: String,
    #[serde(default = "default_leave_on_server")]
    pub leave_on_server: bool,
    #[serde(default)]
    pub oauth_config_json: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountSyncStatusRecord {
    pub account_id: String,
    pub last_sync_time: i64,
    pub sync_status: String, // "not_connected", "up_to_date", "auth_required", "failed", "partial"
    pub last_error: Option<String>,
    pub messages_retrieved: u32,
    pub messages_updated: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncDiagnosticRecord {
    pub id: i64,
    pub account_id: String,
    pub account_name: String,
    pub account_email: String,
    pub started_at_ms: i64,
    pub completed_at_ms: i64,
    pub status: String,
    pub messages_discovered: u32,
    pub messages_downloaded: u32,
    pub messages_skipped: u32,
    pub messages_failed: u32,
    pub failed_operation: Option<String>,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountWithStatusRecord {
    #[serde(flatten)]
    pub account: AccountRecord,
    pub auto_sync_enabled: bool,
    pub has_credentials: bool,
    pub last_sync_time: i64,
    pub sync_status: String,
    pub last_error: Option<String>,
    pub messages_retrieved: u32,
    pub messages_updated: u32,
    pub unread_count: u32,
    pub total_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FolderRecord {
    pub id: String,
    pub account_id: String,
    pub name: String,
    pub server_path: String,
    pub folder_type: String, // "inbox", "sent", "drafts", "trash", "spam", "archive", "custom"
    pub total_count: u32,
    pub unread_count: u32,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub is_favorite: bool,
    #[serde(default)]
    pub is_local_only: bool,
    #[serde(default)]
    pub sort_order: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageRecord {
    pub id: String,
    pub account_id: String,
    pub folder_id: String,
    pub server_uid: u32,
    #[serde(default)]
    pub server_uidl: Option<String>,
    pub sender_name: String,
    pub sender_address: String,
    pub to_recipients: Vec<String>,
    pub cc_recipients: Vec<String>,
    pub bcc_recipients: Vec<String>,
    pub subject: String,
    pub snippet: String,
    pub body_text: String,
    pub body_html: Option<String>,
    pub timestamp: i64,
    pub is_read: bool,
    pub is_starred: bool,
    pub is_important: bool,
    pub is_draft: bool,
    pub has_attachments: bool,
    pub size_bytes: u64,
    #[serde(default)]
    pub attachments: Vec<AttachmentRecord>,
    #[serde(default)]
    pub tag_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttachmentRecord {
    pub id: String,
    pub message_id: String,
    pub filename: String,
    pub content_type: String,
    pub size_bytes: u64,
    pub local_path: Option<String>,
    pub is_downloaded: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutboxMessageRecord {
    pub id: String,
    pub account_id: String,
    pub to_recipients: Vec<String>,
    pub cc_recipients: Vec<String>,
    pub bcc_recipients: Vec<String>,
    pub subject: String,
    pub body_text: String,
    pub body_html: Option<String>,
    pub attachments_json: String,
    pub status: String, // "pending", "sending", "sent", "failed"
    pub error_message: Option<String>,
    pub created_at: i64,
    pub scheduled_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncStateRecord {
    pub account_id: String,
    pub folder_id: String,
    pub highest_uid: u32,
    pub uid_validity: u32,
    pub last_sync_time: i64,
    #[serde(default)]
    pub backfill_cursor_uid: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncResultRecord {
    pub account_id: String,
    pub status: String, // "up_to_date", "partial", "failed", "auth_required", "sync_paused", "offline", "cancelled"
    pub message: String,
    pub messages_retrieved: u32,
    pub messages_updated: u32,
    pub errors: Vec<String>,
    pub timestamp_ms: i64,
    #[serde(default)]
    pub total_bytes_downloaded: u64,
    #[serde(default)]
    pub elapsed_ms: u64,
    #[serde(default)]
    pub average_bytes_per_sec: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct InternetSpeedProbeResult {
    pub enabled: bool,
    pub is_running: bool,
    pub endpoint: Option<String>,
    pub download_mbps: Option<f64>,
    pub upload_mbps: Option<f64>,
    pub latency_ms: Option<u64>,
    pub bytes_downloaded: u64,
    pub bytes_uploaded: u64,
    pub measured_at_ms: i64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncProgressSnapshot {
    pub is_syncing: bool,
    pub account_id: Option<String>,
    pub account_name: Option<String>,
    pub protocol: Option<String>,
    pub phase: String,
    pub connection_status: String,
    pub current_folder: Option<String>,
    pub messages_discovered: u32,
    pub messages_downloaded: u32,
    pub messages_remaining: u32,
    pub failed_messages: u32,
    pub retried_messages: u32,
    pub total_bytes_downloaded: u64,
    pub remaining_bytes: Option<u64>,
    pub current_bytes_per_sec: f64,
    pub average_bytes_per_sec: f64,
    pub mail_download_mbps: f64,
    pub messages_per_second: f64,
    pub network_request_duration_ms: u64,
    pub elapsed_ms: u64,
    pub estimated_remaining_ms: Option<u64>,
    pub mail_latency_ms: Option<u64>,
    pub internet_speed_test: Option<InternetSpeedProbeResult>,
    pub cancellation_requested: bool,
    pub error_message: Option<String>,
    pub updated_at_ms: i64,
    pub download_speed_limit_bytes_per_sec: u64,
    pub latest_message_timestamp_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountCountRecord {
    pub account_id: String,
    pub total_count: u32,
    pub unread_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MailboxCountsRecord {
    pub unified_inbox_total: u32,
    pub unified_inbox_unread: u32,
    pub all_mail_total: u32,
    pub all_mail_unread: u32,
    pub unread_total: u32,
    pub starred_total: u32,
    pub starred_unread: u32,
    pub important_total: u32,
    pub important_unread: u32,
    pub sent_total: u32,
    pub drafts_total: u32,
    pub archive_total: u32,
    pub archive_unread: u32,
    pub scheduled_total: u32,
    pub trash_total: u32,
    pub spam_total: u32,
    pub spam_unread: u32,
    pub account_counts: Vec<AccountCountRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchQuery {
    pub sender: Option<String>,
    pub recipient: Option<String>,
    pub subject: Option<String>,
    pub body: Option<String>,
    pub account_id: Option<String>,
    pub tag_id: Option<String>,
    pub has_attachments: Option<bool>,
    pub is_read: Option<bool>,
    pub date_from_ms: Option<i64>,
    pub date_to_ms: Option<i64>,
    pub quick_query: Option<String>,
    pub use_index: Option<bool>,
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TagRecord {
    pub id: String,
    pub name: String,
    pub color: String,
    pub is_system: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskRecord {
    pub id: String,
    pub list_name: String,
    pub title: String,
    pub notes: String,
    pub due_date: Option<i64>,
    pub priority: String,
    pub reminder: String,
    pub is_completed: bool,
    pub subtasks_json: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalendarRecord {
    pub id: String,
    pub account_id: Option<String>,
    pub name: String,
    pub color: String,
    pub is_visible: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalendarEventRecord {
    pub id: String,
    pub calendar_id: String,
    pub title: String,
    pub description: String,
    pub location: String,
    pub start_time: i64,
    pub end_time: i64,
    pub is_all_day: bool,
    pub color: String,
    pub recurrence_rule: Option<String>,
    pub reminders: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountIdentityRecord {
    pub id: String,
    pub account_id: String,
    pub display_name: String,
    pub email: String,
    #[serde(default)]
    pub reply_to: Option<String>,
    #[serde(default)]
    pub signature: Option<String>,
    #[serde(default)]
    pub is_default: bool,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedSearchRecord {
    pub id: String,
    pub name: String,
    pub query_json: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmailTemplateRecord {
    pub id: String,
    pub name: String,
    pub subject: String,
    pub body_text: String,
    #[serde(default)]
    pub body_html: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmailSignatureRecord {
    pub id: String,
    pub account_id: Option<String>,
    pub name: String,
    pub content_text: String,
    #[serde(default)]
    pub content_html: Option<String>,
    #[serde(default)]
    pub is_default: bool,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContactGroupRecord {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub member_ids: Vec<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InlineCidRef {
    pub content_id: String,
    pub attachment_id: String,
    pub filename: String,
    pub content_type: String,
    pub local_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageExtendedMeta {
    pub message_id: String,
    pub category: String,
    #[serde(default)]
    pub category_overridden: bool,
    pub is_pinned: bool,
    pub snoozed_until: Option<i64>,
    pub thread_id: Option<String>,
    pub list_id: Option<String>,
    pub spam_status: String,
    pub raw_headers: Option<String>,
    pub inline_cids: Vec<InlineCidRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnrichedMessageRecord {
    #[serde(flatten)]
    pub message: MessageRecord,
    pub category: String,
    #[serde(default)]
    pub category_overridden: bool,
    pub is_pinned: bool,
    pub snoozed_until: Option<i64>,
    pub thread_id: Option<String>,
    pub list_id: Option<String>,
    pub spam_status: String,
    pub inline_cids: Vec<InlineCidRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchDiagnosticsReport {
    pub total_messages: u64,
    pub fts_indexed_messages: u64,
    pub last_query_ms: u64,
    pub index_in_sync: bool,
}
