use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use tokio::time::{sleep, Duration};

use crate::authentication::credentials::CredentialVault;
use crate::authentication::oauth::OAuthTokenManager;
use crate::protocols::imap::{CelestialImapClient, ImapSessionConfig, ImapSyncOptions};
use crate::protocols::pop3::{CelestialPop3Client, Pop3SessionConfig, Pop3SyncOptions};
use crate::protocols::smtp::{
    CelestialSmtpClient, OutboxAttachment, SendEmailRequest, SmtpSessionConfig,
};
use crate::providers::provider_config::{ProviderRegistry, GOOGLE_INTEGRATION_DISABLED_ERROR};
use crate::storage::db::MailDatabase;
use crate::storage::models::*;
use crate::synchronization::telemetry::{
    measure_controlled_speed, SyncPhase, SyncTelemetryTracker,
};

pub struct SyncEngine {
    db: Arc<MailDatabase>,
    active_syncs: Arc<Mutex<HashSet<String>>>,
    telemetry: SyncTelemetryTracker,
    idle_pending_accounts: Arc<Mutex<Vec<String>>>,
    idle_active_accounts: Arc<Mutex<HashSet<String>>>,
}

struct SyncActiveGuard {
    account_id: String,
    active_syncs: Arc<Mutex<HashSet<String>>>,
    telemetry: SyncTelemetryTracker,
    finished: bool,
}

impl Drop for SyncActiveGuard {
    fn drop(&mut self) {
        if let Ok(mut set) = self.active_syncs.lock() {
            set.remove(&self.account_id);
        }
        if !self.finished {
            self.telemetry.finish_sync(
                SyncPhase::Failed,
                "Synchronization interrupted",
                Some("Synchronization ended unexpectedly".to_string()),
            );
        }
    }
}

impl SyncEngine {
    pub fn new(db: Arc<MailDatabase>) -> Self {
        Self {
            db,
            active_syncs: Arc::new(Mutex::new(HashSet::new())),
            telemetry: SyncTelemetryTracker::new(),
            idle_pending_accounts: Arc::new(Mutex::new(Vec::new())),
            idle_active_accounts: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    pub fn is_syncing(&self, account_id: &str) -> bool {
        self.active_syncs
            .lock()
            .map(|s| s.contains(account_id))
            .unwrap_or(false)
    }

    pub fn progress_snapshot(&self) -> SyncProgressSnapshot {
        self.telemetry.snapshot()
    }

    pub fn set_download_speed_limit(&self, bytes_per_sec: u64) {
        self.telemetry.set_download_speed_limit(bytes_per_sec);
    }

    pub fn get_download_speed_limit(&self) -> u64 {
        self.telemetry.get_download_speed_limit()
    }

    pub fn cancel_sync(&self, account_id: Option<&str>) {
        if let Some(target) = account_id.filter(|s| !s.trim().is_empty()) {
            let snap = self.telemetry.snapshot();
            if snap.account_id.as_deref() == Some(target) || snap.is_syncing {
                self.telemetry.request_cancel();
            }
        } else {
            self.telemetry.request_cancel();
        }
    }

    pub async fn run_controlled_speed_test(
        &self,
        download_url: &str,
        upload_url: Option<&str>,
        upload_payload_bytes: usize,
    ) -> InternetSpeedProbeResult {
        let result = measure_controlled_speed(download_url, upload_url, upload_payload_bytes).await;
        self.telemetry.set_internet_speed_probe(result.clone());
        result
    }

    fn classify_error(
        err: &str,
        email: &str,
        host: &str,
        port: u16,
        auth_mode: &str,
    ) -> (&'static str, String) {
        let lower = err.to_lowercase();
        if lower.contains("empty username or password")
            || lower.contains("authenticationfailed")
            || lower.contains("invalid credentials")
            || lower.contains("login failed")
            || lower.contains("xoauth2")
            || lower.contains("oauth access token expired")
            || lower.contains("oauth refresh failed")
            || lower.contains("password rejected")
            || lower.contains("username rejected")
            || lower.contains("credentials missing")
        {
            let email_lower = email.to_lowercase();
            let host_lower = host.to_lowercase();
            let is_microsoft = host_lower.contains("office365.com")
                || host_lower.contains("outlook.com")
                || email_lower.ends_with("@outlook.com")
                || email_lower.ends_with("@hotmail.com")
                || email_lower.ends_with("@live.com")
                || email_lower.ends_with("@msn.com");
            let hint = if auth_mode.eq_ignore_ascii_case("oauth2") {
                if is_microsoft {
                    " Re-authorize your account with OAuth in Settings > Accounts. For Outlook.com / Microsoft 365, also verify that IMAP is enabled in Outlook web settings (Mail > Sync email > Let devices and apps use IMAP) and that your Azure app has the IMAP.AccessAsUser.All permission."
                } else {
                    " Re-authorize your account with OAuth in Settings > Accounts."
                }
            } else {
                " Check your username and password in Account Settings."
            };
            (
                "auth_required",
                format!("Authentication failed for {}.{}", email, hint),
            )
        } else if lower.contains("timed out")
            || lower.contains("refused")
            || lower.contains("unreachable")
            || lower.contains("failed to lookup address")
            || lower.contains("no such host")
            || lower.contains("os error 11001")
            || lower.contains("os error 10060")
            || lower.contains("os error 10061")
            || lower.contains("os error 10051")
        {
            (
                "offline",
                format!(
                    "Offline or unreachable: could not connect to {}:{}.",
                    host, port
                ),
            )
        } else {
            ("failed", err.to_string())
        }
    }

    /// Synchronizes all folders and eligible messages for a given account, returning structured sync metrics.
    pub async fn sync_account(&self, account_id: &str) -> Result<SyncResultRecord, String> {
        let result = self.sync_account_with_secret(account_id, None).await?;
        if result.status == "offline" {
            sleep(Duration::from_secs(1)).await;
            return self.sync_account_with_secret(account_id, None).await;
        }
        Ok(result)
    }

    /// Synchronizes an account using either the OS Credential Vault or an explicit secret override (for isolated tests).
    pub async fn sync_account_with_secret(
        &self,
        account_id: &str,
        override_secret: Option<String>,
    ) -> Result<SyncResultRecord, String> {
        let started_at_ms = chrono::Utc::now().timestamp_millis();
        let account = self.db.get_account(account_id).map_err(|e| e.to_string())?;
        let result = self
            .run_sync_account_with_secret(account_id, override_secret)
            .await;
        let completed_at_ms = chrono::Utc::now().timestamp_millis();
        let Some(account) = account else {
            return result;
        };

        let snapshot = self.telemetry.snapshot();
        let has_current_snapshot = snapshot.account_id.as_deref() == Some(account_id)
            && snapshot.updated_at_ms >= started_at_ms;
        let (status, downloaded, errors) = match &result {
            Ok(sync_result) => (
                sync_result.status.clone(),
                sync_result.messages_retrieved,
                sync_result.errors.clone(),
            ),
            Err(error) => ("failed".to_string(), 0, vec![error.clone()]),
        };
        let discovered = if has_current_snapshot {
            snapshot.messages_discovered
        } else {
            0
        };
        let failed = if has_current_snapshot {
            snapshot.failed_messages
        } else {
            0
        };
        let failed_operation = if errors.is_empty() {
            None
        } else {
            let error_text = errors.join(" ").to_lowercase();
            Some(
                if status == "auth_required"
                    || error_text.contains("auth")
                    || error_text.contains("credential")
                {
                    "authentication".to_string()
                } else if error_text.contains("sqlite")
                    || error_text.contains("database")
                    || error_text.contains("save")
                    || error_text.contains("persist")
                {
                    "database_persistence".to_string()
                } else if status == "offline"
                    || error_text.contains("connect")
                    || error_text.contains("timeout")
                    || error_text.contains("unreachable")
                {
                    "connection".to_string()
                } else {
                    "message_download".to_string()
                },
            )
        };
        let diagnostic = SyncDiagnosticRecord {
            id: 0,
            account_id: account.id,
            account_name: account.display_name,
            account_email: account.email,
            started_at_ms,
            completed_at_ms,
            status,
            messages_discovered: discovered,
            messages_downloaded: downloaded,
            messages_skipped: discovered.saturating_sub(downloaded.saturating_add(failed)),
            messages_failed: failed,
            failed_operation,
            errors,
        };
        if let Err(error) = self.db.insert_sync_diagnostic(&diagnostic) {
            return Err(match result {
                Ok(_) => format!(
                    "Synchronization completed, but diagnostics could not be saved: {}",
                    error
                ),
                Err(sync_error) => {
                    format!("{}; diagnostics could not be saved: {}", sync_error, error)
                }
            });
        }
        result
    }

    async fn run_sync_account_with_secret(
        &self,
        account_id: &str,
        override_secret: Option<String>,
    ) -> Result<SyncResultRecord, String> {
        {
            let mut active = self.active_syncs.lock().unwrap();
            if active.contains(account_id) {
                return Err("Synchronization already in progress for this account".to_string());
            }
            active.insert(account_id.to_string());
        }
        let mut guard = SyncActiveGuard {
            account_id: account_id.to_string(),
            active_syncs: self.active_syncs.clone(),
            telemetry: self.telemetry.clone(),
            finished: true,
        };

        let acc = self
            .db
            .get_account(account_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("Account {} not found", account_id))?;

        let now_ms = chrono::Utc::now().timestamp_millis();

        if ProviderRegistry::is_google_mail_auth_disabled(
            &acc.email,
            &acc.provider_type,
            &acc.auth_mode,
        ) {
            let message = GOOGLE_INTEGRATION_DISABLED_ERROR.to_string();
            let _ = self
                .db
                .update_account_sync_status(&AccountSyncStatusRecord {
                    account_id: acc.id.clone(),
                    last_sync_time: 0,
                    sync_status: "sync_paused".to_string(),
                    last_error: None,
                    messages_retrieved: 0,
                    messages_updated: 0,
                });
            return Ok(SyncResultRecord {
                account_id: acc.id,
                status: "sync_paused".to_string(),
                message,
                messages_retrieved: 0,
                messages_updated: 0,
                errors: Vec::new(),
                timestamp_ms: now_ms,
                total_bytes_downloaded: 0,
                elapsed_ms: 0,
                average_bytes_per_sec: 0.0,
            });
        }

        if !acc.is_active {
            let res = SyncResultRecord {
                account_id: acc.id.clone(),
                status: "sync_paused".to_string(),
                message: format!("Sync paused for {}", acc.display_name),
                messages_retrieved: 0,
                messages_updated: 0,
                errors: Vec::new(),
                timestamp_ms: now_ms,
                total_bytes_downloaded: 0,
                elapsed_ms: 0,
                average_bytes_per_sec: 0.0,
            };
            let _ = self
                .db
                .update_account_sync_status(&AccountSyncStatusRecord {
                    account_id: acc.id,
                    last_sync_time: 0,
                    sync_status: "sync_paused".to_string(),
                    last_error: None,
                    messages_retrieved: 0,
                    messages_updated: 0,
                });
            return Ok(res);
        }

        let stored_secret = match override_secret {
            Some(s) if !s.trim().is_empty() => s,
            _ => match CredentialVault::get_secret(account_id) {
                Ok(p) if !p.trim().is_empty() => p,
                _ => {
                    let hint = if acc.auth_mode.eq_ignore_ascii_case("oauth2") {
                        " Please sign in with OAuth in Account Settings."
                    } else {
                        " Please enter your password in Account Settings."
                    };
                    let msg = format!("Authentication required for {}.{}", acc.email, hint);
                    let _ = self
                        .db
                        .update_account_sync_status(&AccountSyncStatusRecord {
                            account_id: acc.id.clone(),
                            last_sync_time: 0,
                            sync_status: "auth_required".to_string(),
                            last_error: Some(msg.clone()),
                            messages_retrieved: 0,
                            messages_updated: 0,
                        });
                    return Ok(SyncResultRecord {
                        account_id: acc.id,
                        status: "auth_required".to_string(),
                        message: msg.clone(),
                        messages_retrieved: 0,
                        messages_updated: 0,
                        errors: vec![msg],
                        timestamp_ms: now_ms,
                        total_bytes_downloaded: 0,
                        elapsed_ms: 0,
                        average_bytes_per_sec: 0.0,
                    });
                }
            },
        };

        let (password, use_oauth2) = match OAuthTokenManager::resolve_secret(
            Some(account_id),
            &acc.auth_mode,
            &stored_secret,
        )
        .await
        {
            Ok(pair) => pair,
            Err(err) => {
                let _ = self
                    .db
                    .update_account_sync_status(&AccountSyncStatusRecord {
                        account_id: acc.id.clone(),
                        last_sync_time: 0,
                        sync_status: "auth_required".to_string(),
                        last_error: Some(err.clone()),
                        messages_retrieved: 0,
                        messages_updated: 0,
                    });
                return Ok(SyncResultRecord {
                    account_id: acc.id,
                    status: "auth_required".to_string(),
                    message: err.clone(),
                    messages_retrieved: 0,
                    messages_updated: 0,
                    errors: vec![err],
                    timestamp_ms: now_ms,
                    total_bytes_downloaded: 0,
                    elapsed_ms: 0,
                    average_bytes_per_sec: 0.0,
                });
            }
        };

        let is_pop3 = acc.incoming_protocol.eq_ignore_ascii_case("pop3")
            || acc.provider_type.to_lowercase().contains("pop");

        let settings = self.db.get_all_settings().unwrap_or_default();
        let max_messages_per_sync: u32 = settings
            .get("max_messages_per_sync")
            .and_then(|s| s.trim().parse::<u32>().ok())
            .unwrap_or(0);
        let pop3_leave_on_server = settings
            .get("pop3_leave_on_server")
            .map(|s| s != "false")
            .unwrap_or(true);
        let pop3_delete_after_download = settings
            .get("pop3_delete_after_download")
            .map(|s| s == "true")
            .unwrap_or(false);
        let retry_failed_downloads = settings
            .get("retry_failed_downloads")
            .map(|s| s != "false")
            .unwrap_or(true);
        let download_attachments_auto = settings
            .get("download_attachments_auto")
            .map(|s| s != "false")
            .unwrap_or(true);
        let headers_only = settings
            .get("headers_only")
            .map(|s| s == "true")
            .unwrap_or(false);
        let download_mode = settings
            .get("download_mode")
            .map(|s| s.as_str())
            .unwrap_or("all");
        let since_date_imap = if download_mode == "from_date" {
            settings
                .get("download_from_date")
                .and_then(|raw| chrono::NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d").ok())
                .map(|d| d.format("%d-%b-%Y").to_string())
        } else {
            None
        };
        let effective_attachments_dir = if download_attachments_auto {
            Some(self.db.storage_dir().to_path_buf())
        } else {
            None
        };

        self.telemetry.begin_sync(
            &acc.id,
            &acc.display_name,
            if is_pop3 { "pop3" } else { "imap" },
        );
        guard.finished = false;

        // 1. POP3 Protocol Sync (streams ALL eligible messages in bounded batches, or up to max_messages_per_sync)
        if is_pop3 {
            let pop_config = Pop3SessionConfig {
                host: acc.imap_host.clone(),
                port: acc.imap_port,
                ssl: acc.imap_ssl,
                username: acc.email.clone(),
                password: password.clone(),
                leave_on_server: pop3_leave_on_server && !pop3_delete_after_download,
            };

            let inbox_folder_id = self
                .db
                .ensure_account_folder(account_id, "inbox", "Inbox", "INBOX")
                .map_err(|e| e.to_string())?;

            let known_uidls = self.db.get_pop3_known_uidls(account_id).unwrap_or_default();
            let pop_options = Pop3SyncOptions {
                max_messages: max_messages_per_sync,
                delete_after_download: pop3_delete_after_download,
                retry_failed: retry_failed_downloads,
            };

            match CelestialPop3Client::sync_messages_streaming_with_options(
                account_id,
                &inbox_folder_id,
                &known_uidls,
                &pop_config,
                effective_attachments_dir.clone(),
                self.db.clone(),
                Some(self.telemetry.clone()),
                pop_options,
            )
            .await
            {
                Ok(summary) => {
                    if !summary.cancelled {
                        let _ = self.flush_outbox(account_id, &acc, &password).await;
                    }

                    let done_ms = chrono::Utc::now().timestamp_millis();
                    let _ = self.db.update_sync_state(&SyncStateRecord {
                        account_id: account_id.to_string(),
                        folder_id: inbox_folder_id,
                        highest_uid: 0,
                        uid_validity: 0,
                        last_sync_time: done_ms,
                        backfill_cursor_uid: 0,
                    });

                    if summary.cancelled {
                        self.telemetry.finish_sync(
                            SyncPhase::Cancelled,
                            format!(
                                "Cancelled ({} of {} message(s) saved)",
                                summary.messages_downloaded, summary.messages_discovered
                            ),
                            None,
                        );
                        guard.finished = true;
                        let snap = self.telemetry.snapshot();
                        let msg = format!(
                            "Synchronization cancelled · {} saved ({} new)",
                            summary.messages_downloaded, summary.messages_downloaded
                        );
                        let _ = self
                            .db
                            .update_account_sync_status(&AccountSyncStatusRecord {
                                account_id: acc.id.clone(),
                                last_sync_time: done_ms,
                                sync_status: "partial".to_string(),
                                last_error: Some("Synchronization cancelled by user".to_string()),
                                messages_retrieved: summary.messages_downloaded,
                                messages_updated: summary.messages_updated,
                            });
                        return Ok(SyncResultRecord {
                            account_id: acc.id,
                            status: "cancelled".to_string(),
                            message: msg,
                            messages_retrieved: summary.messages_downloaded,
                            messages_updated: summary.messages_updated,
                            errors: Vec::new(),
                            timestamp_ms: done_ms,
                            total_bytes_downloaded: snap.total_bytes_downloaded,
                            elapsed_ms: snap.elapsed_ms,
                            average_bytes_per_sec: snap.average_bytes_per_sec,
                        });
                    }

                    if summary.hit_limit || summary.failed_messages > 0 {
                        let remaining = summary
                            .messages_discovered
                            .saturating_sub(summary.messages_downloaded);
                        let msg = if summary.hit_limit {
                            format!(
                                "Partially synchronized · {} downloaded ({} more messages remain on server)",
                                summary.messages_downloaded, remaining
                            )
                        } else {
                            format!(
                                "Partially synchronized · {} downloaded ({} failed)",
                                summary.messages_downloaded, summary.failed_messages
                            )
                        };
                        self.telemetry.finish_sync(
                            SyncPhase::Completed,
                            msg.clone(),
                            if !summary.errors.is_empty() {
                                Some(summary.errors.join("; "))
                            } else if summary.failed_messages > 0 {
                                Some(format!(
                                    "{} message(s) failed to download",
                                    summary.failed_messages
                                ))
                            } else {
                                None
                            },
                        );
                        guard.finished = true;
                        let snap = self.telemetry.snapshot();
                        let _ = self
                            .db
                            .update_account_sync_status(&AccountSyncStatusRecord {
                                account_id: acc.id.clone(),
                                last_sync_time: done_ms,
                                sync_status: "partial".to_string(),
                                last_error: if summary.errors.is_empty() {
                                    None
                                } else {
                                    Some(summary.errors.join("; "))
                                },
                                messages_retrieved: summary.messages_downloaded,
                                messages_updated: summary.messages_updated,
                            });
                        return Ok(SyncResultRecord {
                            account_id: acc.id,
                            status: "partial".to_string(),
                            message: msg,
                            messages_retrieved: summary.messages_downloaded,
                            messages_updated: summary.messages_updated,
                            errors: summary.errors,
                            timestamp_ms: done_ms,
                            total_bytes_downloaded: snap.total_bytes_downloaded,
                            elapsed_ms: snap.elapsed_ms,
                            average_bytes_per_sec: snap.average_bytes_per_sec,
                        });
                    }

                    self.telemetry.finish_sync(
                        SyncPhase::Completed,
                        format!("Synchronization completed · {}", acc.display_name),
                        None,
                    );
                    guard.finished = true;
                    let snap = self.telemetry.snapshot();

                    let msg = if summary.messages_downloaded == 0 && summary.messages_updated == 0 {
                        format!("Up to date · {} (0 new messages)", acc.display_name)
                    } else {
                        format!(
                            "Synchronized {} new message(s) for {}",
                            summary.messages_downloaded, acc.display_name
                        )
                    };

                    let _ = self
                        .db
                        .update_account_sync_status(&AccountSyncStatusRecord {
                            account_id: acc.id.clone(),
                            last_sync_time: done_ms,
                            sync_status: "up_to_date".to_string(),
                            last_error: None,
                            messages_retrieved: summary.messages_downloaded,
                            messages_updated: summary.messages_updated,
                        });

                    return Ok(SyncResultRecord {
                        account_id: acc.id,
                        status: "up_to_date".to_string(),
                        message: msg,
                        messages_retrieved: summary.messages_downloaded,
                        messages_updated: summary.messages_updated,
                        errors: Vec::new(),
                        timestamp_ms: done_ms,
                        total_bytes_downloaded: snap.total_bytes_downloaded,
                        elapsed_ms: snap.elapsed_ms,
                        average_bytes_per_sec: snap.average_bytes_per_sec,
                    });
                }
                Err(err) => {
                    let (status, friendly) = Self::classify_error(
                        &err,
                        &acc.email,
                        &acc.imap_host,
                        acc.imap_port,
                        &acc.auth_mode,
                    );
                    self.telemetry.finish_sync(
                        SyncPhase::Failed,
                        friendly.clone(),
                        Some(friendly.clone()),
                    );
                    guard.finished = true;
                    let snap = self.telemetry.snapshot();
                    let _ = self
                        .db
                        .update_account_sync_status(&AccountSyncStatusRecord {
                            account_id: acc.id.clone(),
                            last_sync_time: 0,
                            sync_status: status.to_string(),
                            last_error: Some(friendly.clone()),
                            messages_retrieved: snap.messages_downloaded,
                            messages_updated: 0,
                        });
                    return Ok(SyncResultRecord {
                        account_id: acc.id,
                        status: status.to_string(),
                        message: friendly.clone(),
                        messages_retrieved: snap.messages_downloaded,
                        messages_updated: 0,
                        errors: vec![friendly],
                        timestamp_ms: now_ms,
                        total_bytes_downloaded: snap.total_bytes_downloaded,
                        elapsed_ms: snap.elapsed_ms,
                        average_bytes_per_sec: snap.average_bytes_per_sec,
                    });
                }
            }
        }

        // 2. IMAP Protocol Sync (single reused session across folder discovery + all folders)
        let imap_config = ImapSessionConfig {
            host: acc.imap_host.clone(),
            port: acc.imap_port,
            ssl: acc.imap_ssl,
            username: acc.email.clone(),
            password: password.clone(),
            use_oauth2,
        };

        let mut session =
            match CelestialImapClient::connect_with_telemetry(&imap_config, Some(&self.telemetry))
                .await
            {
                Ok(s) => s,
                Err(err) => {
                    let (status, friendly) = Self::classify_error(
                        &err,
                        &acc.email,
                        &acc.imap_host,
                        acc.imap_port,
                        &acc.auth_mode,
                    );
                    self.telemetry.finish_sync(
                        SyncPhase::Failed,
                        friendly.clone(),
                        Some(friendly.clone()),
                    );
                    guard.finished = true;
                    let snap = self.telemetry.snapshot();
                    let _ = self
                        .db
                        .update_account_sync_status(&AccountSyncStatusRecord {
                            account_id: acc.id.clone(),
                            last_sync_time: 0,
                            sync_status: status.to_string(),
                            last_error: Some(friendly.clone()),
                            messages_retrieved: 0,
                            messages_updated: 0,
                        });
                    return Ok(SyncResultRecord {
                        account_id: acc.id,
                        status: status.to_string(),
                        message: friendly.clone(),
                        messages_retrieved: 0,
                        messages_updated: 0,
                        errors: vec![friendly],
                        timestamp_ms: now_ms,
                        total_bytes_downloaded: snap.total_bytes_downloaded,
                        elapsed_ms: snap.elapsed_ms,
                        average_bytes_per_sec: snap.average_bytes_per_sec,
                    });
                }
            };

        self.telemetry.set_phase(
            SyncPhase::DiscoveringMessages,
            format!("Listing folders on {}...", acc.imap_host),
        );

        let discovered_folders =
            match CelestialImapClient::list_folders_on_session(account_id, &mut session).await {
                Ok(server_folders) => {
                    for folder in &server_folders {
                        let _ = self.db.insert_folder(folder);
                    }
                    server_folders
                }
                Err(err) => {
                    let _ = session.logout().await;
                    let (status, friendly) = Self::classify_error(
                        &err,
                        &acc.email,
                        &acc.imap_host,
                        acc.imap_port,
                        &acc.auth_mode,
                    );
                    self.telemetry.finish_sync(
                        SyncPhase::Failed,
                        friendly.clone(),
                        Some(friendly.clone()),
                    );
                    guard.finished = true;
                    let snap = self.telemetry.snapshot();
                    let _ = self
                        .db
                        .update_account_sync_status(&AccountSyncStatusRecord {
                            account_id: acc.id.clone(),
                            last_sync_time: 0,
                            sync_status: status.to_string(),
                            last_error: Some(friendly.clone()),
                            messages_retrieved: 0,
                            messages_updated: 0,
                        });
                    return Ok(SyncResultRecord {
                        account_id: acc.id,
                        status: status.to_string(),
                        message: friendly.clone(),
                        messages_retrieved: 0,
                        messages_updated: 0,
                        errors: vec![friendly],
                        timestamp_ms: now_ms,
                        total_bytes_downloaded: snap.total_bytes_downloaded,
                        elapsed_ms: snap.elapsed_ms,
                        average_bytes_per_sec: snap.average_bytes_per_sec,
                    });
                }
            };

        let mut total_retrieved: u32 = 0;
        let mut total_updated: u32 = 0;
        let folders: Vec<FolderRecord> = if discovered_folders.is_empty() {
            self.db.get_folders(account_id).map_err(|e| e.to_string())?
        } else {
            discovered_folders
        }
        .into_iter()
        .filter(|f| f.folder_type != "all_mail")
        .collect();
        let folders_count = folders.len();
        let mut folder_errors = Vec::new();
        let mut was_cancelled = false;
        let mut hit_limit = false;

        for folder in folders {
            if self.telemetry.is_cancelled() {
                was_cancelled = true;
                break;
            }
            let remaining_limit = if max_messages_per_sync > 0 {
                let used = total_retrieved;
                if used >= max_messages_per_sync {
                    hit_limit = true;
                    break;
                }
                max_messages_per_sync - used
            } else {
                0
            };
            let sync_state = self
                .db
                .get_sync_state(account_id, &folder.id)
                .unwrap_or(None);
            let imap_options = ImapSyncOptions {
                max_messages: remaining_limit,
                headers_only,
                since_date_imap: since_date_imap.clone(),
                retry_failed: retry_failed_downloads,
            };

            match CelestialImapClient::sync_folder_streaming_on_session_with_options(
                &mut session,
                account_id,
                &folder,
                sync_state.as_ref(),
                effective_attachments_dir.as_deref(),
                &self.db,
                Some(&self.telemetry),
                imap_options,
            )
            .await
            {
                Ok(summary) => {
                    total_retrieved += summary.messages_downloaded;
                    total_updated += summary.messages_updated;
                    if summary.hit_limit {
                        hit_limit = true;
                    }
                    if summary.cancelled {
                        was_cancelled = true;
                        break;
                    }
                    if hit_limit {
                        break;
                    }
                }
                Err(err) => {
                    folder_errors.push(format!("{}: {}", folder.name, err));
                }
            }
        }

        let _ = session.logout().await;

        if !was_cancelled {
            let _ = self.flush_outbox(account_id, &acc, &password).await;
        }
        let done_ms = chrono::Utc::now().timestamp_millis();

        if was_cancelled {
            self.telemetry.finish_sync(
                SyncPhase::Cancelled,
                format!("Cancelled ({} message(s) saved)", total_retrieved),
                None,
            );
            guard.finished = true;
            let snap = self.telemetry.snapshot();
            let _ = self
                .db
                .update_account_sync_status(&AccountSyncStatusRecord {
                    account_id: acc.id.clone(),
                    last_sync_time: done_ms,
                    sync_status: "partial".to_string(),
                    last_error: Some("Synchronization cancelled by user".to_string()),
                    messages_retrieved: total_retrieved,
                    messages_updated: total_updated,
                });
            return Ok(SyncResultRecord {
                account_id: acc.id,
                status: "cancelled".to_string(),
                message: format!("Synchronization cancelled ({} saved)", total_retrieved),
                messages_retrieved: total_retrieved,
                messages_updated: total_updated,
                errors: folder_errors,
                timestamp_ms: done_ms,
                total_bytes_downloaded: snap.total_bytes_downloaded,
                elapsed_ms: snap.elapsed_ms,
                average_bytes_per_sec: snap.average_bytes_per_sec,
            });
        }

        if folders_count > 0 && folder_errors.len() == folders_count {
            let (status, friendly) = Self::classify_error(
                &folder_errors[0],
                &acc.email,
                &acc.imap_host,
                acc.imap_port,
                &acc.auth_mode,
            );
            self.telemetry
                .finish_sync(SyncPhase::Failed, friendly.clone(), Some(friendly.clone()));
            guard.finished = true;
            let snap = self.telemetry.snapshot();
            let _ = self
                .db
                .update_account_sync_status(&AccountSyncStatusRecord {
                    account_id: acc.id.clone(),
                    last_sync_time: 0,
                    sync_status: status.to_string(),
                    last_error: Some(friendly.clone()),
                    messages_retrieved: total_retrieved,
                    messages_updated: total_updated,
                });
            return Ok(SyncResultRecord {
                account_id: acc.id,
                status: status.to_string(),
                message: friendly,
                messages_retrieved: total_retrieved,
                messages_updated: total_updated,
                errors: folder_errors,
                timestamp_ms: done_ms,
                total_bytes_downloaded: snap.total_bytes_downloaded,
                elapsed_ms: snap.elapsed_ms,
                average_bytes_per_sec: snap.average_bytes_per_sec,
            });
        }

        let failure_snapshot = self.telemetry.snapshot();
        let is_current_account = failure_snapshot.account_id.as_deref() == Some(account_id);
        let failed_message_count = if is_current_account {
            failure_snapshot.failed_messages
        } else {
            0
        };
        let failure_detail = if is_current_account {
            failure_snapshot.error_message
        } else {
            None
        };
        if !folder_errors.is_empty() || failed_message_count > 0 {
            let mut sync_errors = folder_errors.clone();
            if let Some(error_detail) = failure_detail.filter(|message| !message.trim().is_empty())
            {
                sync_errors.push(error_detail);
            } else if failed_message_count > 0 {
                sync_errors.push(format!(
                    "{} message(s) could not be downloaded",
                    failed_message_count
                ));
            }
            let msg = format!(
                "Partially synchronized ({} retrieved, {} updated; {} error(s))",
                total_retrieved,
                total_updated,
                sync_errors.len()
            );
            self.telemetry.finish_sync(
                SyncPhase::Failed,
                msg.clone(),
                Some(sync_errors.join("; ")),
            );
            guard.finished = true;
            let snap = self.telemetry.snapshot();
            let _ = self
                .db
                .update_account_sync_status(&AccountSyncStatusRecord {
                    account_id: acc.id.clone(),
                    last_sync_time: done_ms,
                    sync_status: "partial".to_string(),
                    last_error: Some(sync_errors.join("; ")),
                    messages_retrieved: total_retrieved,
                    messages_updated: total_updated,
                });
            return Ok(SyncResultRecord {
                account_id: acc.id,
                status: "partial".to_string(),
                message: msg,
                messages_retrieved: total_retrieved,
                messages_updated: total_updated,
                errors: sync_errors,
                timestamp_ms: done_ms,
                total_bytes_downloaded: snap.total_bytes_downloaded,
                elapsed_ms: snap.elapsed_ms,
                average_bytes_per_sec: snap.average_bytes_per_sec,
            });
        }

        if hit_limit {
            let msg = format!(
                "Partially synchronized · {} downloaded (more messages remain on server)",
                total_retrieved
            );
            self.telemetry
                .finish_sync(SyncPhase::Completed, msg.clone(), None);
            guard.finished = true;
            let snap = self.telemetry.snapshot();
            let _ = self
                .db
                .update_account_sync_status(&AccountSyncStatusRecord {
                    account_id: acc.id.clone(),
                    last_sync_time: done_ms,
                    sync_status: "partial".to_string(),
                    last_error: None,
                    messages_retrieved: total_retrieved,
                    messages_updated: total_updated,
                });
            return Ok(SyncResultRecord {
                account_id: acc.id,
                status: "partial".to_string(),
                message: msg,
                messages_retrieved: total_retrieved,
                messages_updated: total_updated,
                errors: Vec::new(),
                timestamp_ms: done_ms,
                total_bytes_downloaded: snap.total_bytes_downloaded,
                elapsed_ms: snap.elapsed_ms,
                average_bytes_per_sec: snap.average_bytes_per_sec,
            });
        }

        let msg = if total_retrieved == 0 && total_updated == 0 {
            format!("Up to date · {} (0 new messages)", acc.display_name)
        } else {
            format!(
                "Up to date · {} ({} new, {} updated)",
                acc.display_name, total_retrieved, total_updated
            )
        };

        self.telemetry.finish_sync(
            SyncPhase::Completed,
            format!("Synchronization completed · {}", acc.display_name),
            None,
        );
        guard.finished = true;
        let snap = self.telemetry.snapshot();

        let _ = self
            .db
            .update_account_sync_status(&AccountSyncStatusRecord {
                account_id: acc.id.clone(),
                last_sync_time: done_ms,
                sync_status: "up_to_date".to_string(),
                last_error: None,
                messages_retrieved: total_retrieved,
                messages_updated: total_updated,
            });

        Ok(SyncResultRecord {
            account_id: acc.id,
            status: "up_to_date".to_string(),
            message: msg,
            messages_retrieved: total_retrieved,
            messages_updated: total_updated,
            errors: Vec::new(),
            timestamp_ms: done_ms,
            total_bytes_downloaded: snap.total_bytes_downloaded,
            elapsed_ms: snap.elapsed_ms,
            average_bytes_per_sec: snap.average_bytes_per_sec,
        })
    }

    /// Dispatches all pending emails in the outbox queue
    pub async fn flush_outbox(
        &self,
        account_id: &str,
        acc: &AccountRecord,
        password: &str,
    ) -> Result<u32, String> {
        if ProviderRegistry::is_google_mail_auth_disabled(
            &acc.email,
            &acc.provider_type,
            &acc.auth_mode,
        ) {
            return Err(GOOGLE_INTEGRATION_DISABLED_ERROR.to_string());
        }

        let pending = self.db.get_pending_outbox().map_err(|e| e.to_string())?;
        let now_ms = chrono::Utc::now().timestamp_millis();
        let account_pending: Vec<_> = pending
            .into_iter()
            .filter(|m| {
                m.account_id == account_id && m.scheduled_at.map(|s| s <= now_ms).unwrap_or(true)
            })
            .collect();

        let (resolved_secret, use_oauth2) =
            OAuthTokenManager::resolve_secret(Some(account_id), &acc.auth_mode, password).await?;

        let smtp_config = SmtpSessionConfig {
            host: acc.smtp_host.clone(),
            port: acc.smtp_port,
            ssl: acc.smtp_ssl,
            username: acc.email.clone(),
            password: resolved_secret,
            use_oauth2,
        };

        let mut sent_count = 0;
        let sent_folder_id = self
            .db
            .ensure_account_folder(account_id, "sent", "Sent", "Sent")
            .unwrap_or_else(|_| format!("fld_{}_sent", account_id));

        for msg in account_pending {
            let _ = self.db.set_outbox_status(&msg.id, "sending", None);

            #[derive(serde::Deserialize)]
            struct QueuedAtt {
                filename: String,
                content_type: String,
                local_path: String,
            }

            let mut attachments = Vec::new();
            let mut att_records = Vec::new();
            let sent_msg_id = format!("msg_sent_{}", uuid::Uuid::new_v4().simple());

            if let Ok(parsed_atts) = serde_json::from_str::<Vec<QueuedAtt>>(&msg.attachments_json) {
                for a in parsed_atts {
                    if let Ok(bytes) = std::fs::read(&a.local_path) {
                        let size = bytes.len() as u64;
                        attachments.push(OutboxAttachment {
                            filename: a.filename.clone(),
                            content_type: a.content_type.clone(),
                            data: bytes,
                        });
                        att_records.push(AttachmentRecord {
                            id: format!("att_{}", uuid::Uuid::new_v4().simple()),
                            message_id: sent_msg_id.clone(),
                            filename: a.filename,
                            content_type: a.content_type,
                            size_bytes: size,
                            local_path: Some(a.local_path),
                            is_downloaded: true,
                        });
                    }
                }
            }

            let req = SendEmailRequest {
                from_name: acc.display_name.clone(),
                from_address: acc.email.clone(),
                to: msg.to_recipients.clone(),
                cc: msg.cc_recipients.clone(),
                bcc: msg.bcc_recipients.clone(),
                subject: msg.subject.clone(),
                body_text: msg.body_text.clone(),
                body_html: msg.body_html.clone(),
                attachments,
            };

            match CelestialSmtpClient::send_email(&smtp_config, &req).await {
                Ok(_) => {
                    sent_count += 1;
                    let _ = self.db.set_outbox_status(&msg.id, "sent", None);
                    let single_line: String = msg
                        .body_text
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ");
                    let snippet = if single_line.chars().count() > 100 {
                        format!("{}…", single_line.chars().take(100).collect::<String>())
                    } else {
                        single_line
                    };
                    let sent_record = MessageRecord {
                        id: sent_msg_id,
                        account_id: account_id.to_string(),
                        folder_id: sent_folder_id.clone(),
                        server_uid: 0,
                        server_uidl: None,
                        sender_name: acc.display_name.clone(),
                        sender_address: acc.email.clone(),
                        to_recipients: msg.to_recipients,
                        cc_recipients: msg.cc_recipients,
                        bcc_recipients: msg.bcc_recipients,
                        subject: msg.subject,
                        snippet,
                        body_text: msg.body_text,
                        body_html: msg.body_html,
                        timestamp: chrono::Utc::now().timestamp_millis(),
                        is_read: true,
                        is_starred: false,
                        is_important: false,
                        is_draft: false,
                        has_attachments: !att_records.is_empty(),
                        size_bytes: 0,
                        attachments: att_records,
                        tag_ids: Vec::new(),
                    };
                    let _ = self.db.save_messages_batch(&[sent_record]);
                }
                Err(err) => {
                    let _ = self.db.set_outbox_status(&msg.id, "failed", Some(&err));
                }
            }
        }

        Ok(sent_count)
    }

    /// Spawns a background periodic sync worker respecting the persisted sync_interval setting
    pub fn start_background_sync(
        engine: Arc<Self>,
        default_interval_secs: u64,
        handle: Option<&tokio::runtime::Handle>,
    ) {
        let task = async move {
            let mut elapsed_secs: u64 = 0;
            loop {
                sleep(Duration::from_secs(60)).await;
                elapsed_secs += 60;

                let sync_paused = engine
                    .db
                    .get_setting("sync_paused")
                    .ok()
                    .flatten()
                    .map(|s| s == "true")
                    .unwrap_or(false);
                if sync_paused {
                    continue;
                }

                let auto_enabled = engine
                    .db
                    .get_setting("auto_sync_enabled")
                    .ok()
                    .flatten()
                    .map(|s| s != "false")
                    .unwrap_or(true);
                if !auto_enabled {
                    continue;
                }

                let setting = engine
                    .db
                    .get_setting("sync_interval")
                    .ok()
                    .flatten()
                    .unwrap_or_default();

                let interval_secs = match setting.as_str() {
                    "Manual only" => continue,
                    "Every 1 minute" => 60,
                    "Every 5 minutes" => 300,
                    "Every 10 minutes" => 600,
                    "Every 15 minutes" => 900,
                    "Every 30 minutes" => 1800,
                    "Every 60 minutes" => 3600,
                    _ => default_interval_secs,
                };

                if elapsed_secs < interval_secs {
                    continue;
                }
                elapsed_secs = 0;

                if let Ok(accounts) = engine.db.get_accounts() {
                    for acc in accounts {
                        let account_auto_sync = engine
                            .db
                            .get_setting(&format!("account_auto_sync.{}", acc.id))
                            .ok()
                            .flatten()
                            .map(|value| value != "false")
                            .unwrap_or(true);
                        if acc.is_active && account_auto_sync && !engine.is_syncing(&acc.id) {
                            let _ = engine.sync_account(&acc.id).await;
                        }
                    }
                }
            }
        };

        if let Some(h) = handle {
            h.spawn(task);
        } else if let Ok(h) = tokio::runtime::Handle::try_current() {
            h.spawn(task);
        }
    }

    /// Fetches and persists the full body & attachments for a single message on demand.
    pub async fn fetch_message_body(&self, message_id: &str) -> Result<MessageRecord, String> {
        let (account_id, folder_id, server_uid, server_path, _) = self
            .db
            .get_message_sync_meta(message_id)
            .map_err(|e| format!("Failed to load message metadata: {}", e))?
            .ok_or_else(|| format!("Message {} not found", message_id))?;

        if server_uid == 0 || server_path.trim().is_empty() {
            return Err(
                "Message has no server UID or folder path for on-demand body fetch.".to_string(),
            );
        }

        let acc = self
            .db
            .get_account(&account_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("Account {} not found", account_id))?;
        if ProviderRegistry::is_google_mail_auth_disabled(
            &acc.email,
            &acc.provider_type,
            &acc.auth_mode,
        ) {
            return Err(GOOGLE_INTEGRATION_DISABLED_ERROR.to_string());
        }

        let stored_secret = CredentialVault::get_secret(&account_id)
            .map_err(|_| format!("Missing credentials for {}", acc.email))?;
        let (password, use_oauth2) =
            OAuthTokenManager::resolve_secret(Some(&account_id), &acc.auth_mode, &stored_secret)
                .await?;

        let imap_config = ImapSessionConfig {
            host: acc.imap_host.clone(),
            port: acc.imap_port,
            ssl: acc.imap_ssl,
            username: acc.email.clone(),
            password,
            use_oauth2,
        };

        let attachments_dir = self
            .db
            .get_setting("storage_dir")
            .ok()
            .flatten()
            .filter(|s| !s.trim().is_empty())
            .map(|s| std::path::PathBuf::from(s).join("attachments"));

        CelestialImapClient::fetch_single_message_body(
            &account_id,
            &folder_id,
            &server_path,
            server_uid,
            attachments_dir.as_deref(),
            &self.db,
            &imap_config,
        )
        .await
    }

    /// Starts background IMAP IDLE watchers for active IMAP accounts (one task per account).
    pub fn start_idle_watchers(engine: Arc<Self>, handle: &tokio::runtime::Handle) {
        let accounts = match engine.db.get_accounts() {
            Ok(a) => a,
            Err(_) => return,
        };

        for acc in accounts {
            let is_pop3 = acc.incoming_protocol.eq_ignore_ascii_case("pop3")
                || acc.provider_type.to_lowercase().contains("pop");
            if !acc.is_active
                || is_pop3
                || ProviderRegistry::is_google_mail_auth_disabled(
                    &acc.email,
                    &acc.provider_type,
                    &acc.auth_mode,
                )
            {
                continue;
            }

            {
                let mut active = match engine.idle_active_accounts.lock() {
                    Ok(g) => g,
                    Err(_) => continue,
                };
                if active.contains(&acc.id) {
                    continue;
                }
                active.insert(acc.id.clone());
            }

            let engine_clone = engine.clone();
            let account_id = acc.id.clone();
            handle.spawn(async move {
                loop {
                    let paused = engine_clone
                        .db
                        .get_setting("sync_paused")
                        .ok()
                        .flatten()
                        .map(|s| s == "true")
                        .unwrap_or(false);
                    if paused {
                        sleep(Duration::from_secs(10)).await;
                        continue;
                    }

                    let current_acc = match engine_clone.db.get_account(&account_id) {
                        Ok(Some(a)) if a.is_active => a,
                        _ => break,
                    };
                    if ProviderRegistry::is_google_mail_auth_disabled(
                        &current_acc.email,
                        &current_acc.provider_type,
                        &current_acc.auth_mode,
                    ) {
                        break;
                    }

                    let secret = match CredentialVault::get_secret(&account_id) {
                        Ok(s) if !s.trim().is_empty() => s,
                        _ => {
                            sleep(Duration::from_secs(30)).await;
                            continue;
                        }
                    };

                    let (password, use_oauth2) = match OAuthTokenManager::resolve_secret(
                        Some(&account_id),
                        &current_acc.auth_mode,
                        &secret,
                    )
                    .await
                    {
                        Ok(p) => p,
                        Err(_) => {
                            sleep(Duration::from_secs(60)).await;
                            continue;
                        }
                    };

                    let config = ImapSessionConfig {
                        host: current_acc.imap_host.clone(),
                        port: current_acc.imap_port,
                        ssl: current_acc.imap_ssl,
                        username: current_acc.email.clone(),
                        password,
                        use_oauth2,
                    };

                    match CelestialImapClient::wait_inbox_idle_once(
                        &config,
                        Duration::from_secs(20 * 60),
                    )
                    .await
                    {
                        Ok(true) => {
                            if let Ok(mut pending) = engine_clone.idle_pending_accounts.lock() {
                                if !pending.contains(&account_id) {
                                    pending.push(account_id.clone());
                                }
                            }
                        }
                        Ok(false) => {
                            // 20-minute RFC 2177 IDLE refresh; loop immediately
                        }
                        Err(_) => {
                            // IDLE unsupported or connection dropped; back off and let polling fallback handle it
                            sleep(Duration::from_secs(60)).await;
                        }
                    }
                }

                if let Ok(mut active) = engine_clone.idle_active_accounts.lock() {
                    active.remove(&account_id);
                }
            });
        }
    }

    /// Drains and returns account IDs that received IMAP IDLE notifications.
    pub fn poll_idle_updates(&self) -> Vec<String> {
        if let Ok(mut pending) = self.idle_pending_accounts.lock() {
            std::mem::take(&mut *pending)
        } else {
            Vec::new()
        }
    }
}
