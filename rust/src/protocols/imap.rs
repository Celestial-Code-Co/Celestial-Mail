use std::collections::HashSet;
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Instant;

use async_imap::Client;
use futures::StreamExt;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, ReadBuf};
use tokio::net::TcpStream;
use tokio_native_tls::TlsStream;

use crate::account_engine::tls::build_tls_connector;
use crate::protocols::parse_mime_bytes_with_dir;
use crate::protocols::{is_loopback_test_endpoint, validate_endpoint};
use crate::storage::db::MailDatabase;
use crate::storage::models::{AttachmentRecord, FolderRecord, MessageRecord, SyncStateRecord};
use crate::synchronization::telemetry::{MeteredStream, SyncPhase, SyncTelemetryTracker};

const IMAP_DEFAULT_FETCH_CHUNK_SIZE: usize = 100;

pub struct ImapSessionConfig {
    pub host: String,
    pub port: u16,
    pub ssl: bool,
    pub username: String,
    pub password: String,
    pub use_oauth2: bool,
}

struct XOAuth2Authenticator {
    user: String,
    access_token: String,
    responded: bool,
}

impl async_imap::Authenticator for XOAuth2Authenticator {
    type Response = String;

    fn process(&mut self, _challenge: &[u8]) -> Self::Response {
        if !self.responded {
            self.responded = true;
            format!(
                "user={}\x01auth=Bearer {}\x01\x01",
                self.user, self.access_token
            )
        } else {
            // Send empty response on error challenge so server finishes cleanly with tagged NO.
            String::new()
        }
    }
}

pub struct ImapFetchResult {
    pub messages: Vec<MessageRecord>,
    pub attachments: Vec<AttachmentRecord>,
    pub highest_uid: u32,
    pub uid_validity: u32,
    pub backfill_cursor_uid: u32,
    pub uid_validity_changed: bool,
}

pub struct ImapFolderSyncSummary {
    pub messages_discovered: u32,
    pub messages_downloaded: u32,
    pub messages_updated: u32,
    pub failed_uids: Vec<u32>,
    pub highest_uid: u32,
    pub uid_validity: u32,
    pub backfill_cursor_uid: u32,
    pub hit_limit: bool,
    pub cancelled: bool,
}

struct ImapChunkSyncResult {
    inserted: u32,
    updated: u32,
    persisted_uids: Vec<u32>,
    failed_uids: Vec<u32>,
}

fn advance_contiguous_uid_checkpoint(
    server_uids: &[u32],
    persisted_uids: &HashSet<u32>,
    current_checkpoint: u32,
) -> u32 {
    let mut checkpoint = current_checkpoint;
    for uid in server_uids.iter().filter(|uid| **uid > current_checkpoint) {
        if !persisted_uids.contains(uid) {
            break;
        }
        checkpoint = *uid;
    }
    checkpoint
}

fn unresolved_uid_cursor(server_uids: &[u32], persisted_uids: &HashSet<u32>) -> u32 {
    server_uids
        .iter()
        .filter(|uid| !persisted_uids.contains(uid))
        .max()
        .map(|uid| uid.saturating_add(1))
        .unwrap_or(0)
}

#[derive(Debug, Clone, Default)]
pub struct ImapSyncOptions {
    pub max_messages: u32,
    pub headers_only: bool,
    pub since_date_imap: Option<String>,
    pub retry_failed: bool,
    pub chunk_size: usize,
    pub retry_delay_ms: u64,
    pub exponential_backoff: bool,
    pub skip_attachments_disk: bool,
}

impl ImapSyncOptions {
    pub fn effective_chunk_size(&self) -> usize {
        if self.chunk_size == 0 {
            IMAP_DEFAULT_FETCH_CHUNK_SIZE
        } else {
            self.chunk_size.clamp(25, 200)
        }
    }

    pub fn retry_delay(&self, attempt: u32) -> std::time::Duration {
        let base = if self.retry_delay_ms == 0 {
            500
        } else {
            self.retry_delay_ms.clamp(100, 60_000)
        };
        if !self.exponential_backoff {
            return std::time::Duration::from_millis(base);
        }
        let mult = 1u64.checked_shl(attempt.min(6)).unwrap_or(64);
        std::time::Duration::from_millis(base.saturating_mul(mult).min(60_000))
    }
}

#[derive(Debug)]
enum ImapInnerStream {
    Tls(TlsStream<TcpStream>),
    Plain(TcpStream),
}

impl AsyncRead for ImapInnerStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            ImapInnerStream::Tls(s) => Pin::new(s).poll_read(cx, buf),
            ImapInnerStream::Plain(s) => Pin::new(s).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for ImapInnerStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match self.get_mut() {
            ImapInnerStream::Tls(s) => Pin::new(s).poll_write(cx, buf),
            ImapInnerStream::Plain(s) => Pin::new(s).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            ImapInnerStream::Tls(s) => Pin::new(s).poll_flush(cx),
            ImapInnerStream::Plain(s) => Pin::new(s).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            ImapInnerStream::Tls(s) => Pin::new(s).poll_shutdown(cx),
            ImapInnerStream::Plain(s) => Pin::new(s).poll_shutdown(cx),
        }
    }
}

#[derive(Debug)]
pub struct ImapTransportStream {
    inner: MeteredStream<ImapInnerStream>,
}

impl ImapTransportStream {
    fn plain(stream: TcpStream, telemetry: Option<SyncTelemetryTracker>) -> Self {
        Self {
            inner: MeteredStream::new(ImapInnerStream::Plain(stream), telemetry),
        }
    }

    fn tls(stream: TlsStream<TcpStream>, telemetry: Option<SyncTelemetryTracker>) -> Self {
        Self {
            inner: MeteredStream::new(ImapInnerStream::Tls(stream), telemetry),
        }
    }
}

impl AsyncRead for ImapTransportStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for ImapTransportStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.get_mut().inner).poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}

pub struct CelestialImapClient;

impl CelestialImapClient {
    /// Connects using implicit TLS or STARTTLS, allowing plaintext only on loopback ephemeral ports.
    pub async fn connect_with_telemetry(
        config: &ImapSessionConfig,
        telemetry: Option<&SyncTelemetryTracker>,
    ) -> Result<async_imap::Session<ImapTransportStream>, String> {
        validate_endpoint(&config.host, config.port, "IMAP")?;
        if !config.ssl && config.port == 993 {
            return Err(
                "IMAP port 993 requires implicit TLS. Enable SSL/TLS or use port 143 for STARTTLS."
                    .to_string(),
            );
        }
        let username = config.username.trim();
        if username.is_empty() {
            return Err("IMAP username is required".to_string());
        }
        if username.contains('\r') || username.contains('\n') {
            return Err("IMAP username contains invalid line-break characters".to_string());
        }
        if config.password.contains('\r') || config.password.contains('\n') {
            return Err("IMAP password contains invalid line-break characters".to_string());
        }

        if let Some(t) = telemetry {
            t.set_phase(
                SyncPhase::Connecting,
                format!("Connecting to {}:{}...", config.host, config.port),
            );
        }

        let addr = format!("{}:{}", config.host, config.port);
        let connect_start = Instant::now();
        let tcp_stream = tokio::time::timeout(
            std::time::Duration::from_secs(20),
            TcpStream::connect(&addr),
        )
        .await
        .map_err(|_| format!("Connection timed out connecting to {}", addr))?
        .map_err(|e| format!("Failed to connect to {}: {}", addr, e))?;

        let _ = tcp_stream.set_nodelay(true);
        let latency_ms = connect_start.elapsed().as_millis() as u64;
        if let Some(t) = telemetry {
            t.set_mail_latency_ms(latency_ms);
        }

        let (stream, greeting_already_read) = if config.ssl {
            let tokio_tls = build_tls_connector()?;

            let tls_stream = tokio::time::timeout(
                std::time::Duration::from_secs(20),
                tokio_tls.connect(&config.host, tcp_stream),
            )
            .await
            .map_err(|_| format!("TLS handshake timed out for {}", config.host))?
            .map_err(|e| format!("TLS handshake failed: {}", e))?;

            (
                ImapTransportStream::tls(tls_stream, telemetry.cloned()),
                false,
            )
        } else if config.port == 143 || !is_loopback_test_endpoint(&config.host, config.port) {
            // Negotiate STARTTLS before sending credentials on standard and custom ports.
            let mut reader = BufReader::new(tcp_stream);
            let mut greeting = String::new();
            tokio::time::timeout(
                std::time::Duration::from_secs(15),
                reader.read_line(&mut greeting),
            )
            .await
            .map_err(|_| "Timed out waiting for IMAP STARTTLS greeting".to_string())?
            .map_err(|e| format!("Failed reading IMAP STARTTLS greeting: {}", e))?;
            if greeting.trim().is_empty() {
                return Err("IMAP server closed connection before greeting".to_string());
            }

            let inner = reader.get_mut();
            inner
                .write_all(b"S001 STARTTLS\r\n")
                .await
                .map_err(|e| format!("Failed sending IMAP STARTTLS: {}", e))?;
            inner
                .flush()
                .await
                .map_err(|e| format!("Failed flushing IMAP STARTTLS: {}", e))?;

            loop {
                let mut line = String::new();
                tokio::time::timeout(
                    std::time::Duration::from_secs(15),
                    reader.read_line(&mut line),
                )
                .await
                .map_err(|_| "Timed out waiting for IMAP STARTTLS confirmation".to_string())?
                .map_err(|e| format!("Failed reading IMAP STARTTLS response: {}", e))?;
                if line.starts_with("S001 OK") {
                    break;
                }
                if line.starts_with("S001 ") || line.is_empty() {
                    return Err(format!("IMAP server rejected STARTTLS: {}", line.trim()));
                }
            }

            let raw_tcp = reader.into_inner();
            let tokio_tls = build_tls_connector()?;
            let tls_stream = tokio::time::timeout(
                std::time::Duration::from_secs(20),
                tokio_tls.connect(&config.host, raw_tcp),
            )
            .await
            .map_err(|_| format!("IMAP STARTTLS handshake timed out for {}", config.host))?
            .map_err(|e| format!("IMAP STARTTLS handshake failed: {}", e))?;

            (
                ImapTransportStream::tls(tls_stream, telemetry.cloned()),
                true,
            )
        } else {
            (
                ImapTransportStream::plain(tcp_stream, telemetry.cloned()),
                false,
            )
        };

        let mut client = Client::new(stream);
        let mut greeting_caps_text: Option<String> = None;
        if !greeting_already_read {
            match client.read_response().await {
                Some(Ok(resp)) => {
                    greeting_caps_text = Some(format!("{:?}", resp));
                }
                Some(Err(e)) => return Err(format!("Failed to read IMAP server greeting: {}", e)),
                None => return Err("IMAP server closed connection before greeting".to_string()),
            }
        }

        if let Some(t) = telemetry {
            t.set_phase(
                SyncPhase::Authenticating,
                format!("Authenticating {}...", config.username),
            );
        }

        let session = if config.use_oauth2 {
            if config.password.trim().is_empty() {
                return Err(format!(
                    "IMAP XOAUTH2 access token is empty for {}",
                    config.username
                ));
            }
            if let Some(ref caps_dbg) = greeting_caps_text {
                let upper_caps = caps_dbg.to_ascii_uppercase();
                if upper_caps.contains("AUTH=") && !upper_caps.contains("XOAUTH2") {
                    return Err(format!(
                        "IMAP unsupported authentication mechanism: {} does not advertise AUTH=XOAUTH2",
                        config.host
                    ));
                }
            }
            let auth = XOAuth2Authenticator {
                user: username.to_string(),
                access_token: config.password.clone(),
                responded: false,
            };
            client
                .authenticate("XOAUTH2", auth)
                .await
                .map_err(|(e, _)| {
                    let msg = crate::security::redact_secret_and_sensitive_text(
                        &e.to_string(),
                        &[&config.password],
                    );
                    let lower = msg.to_ascii_lowercase();
                    if lower.contains("unsupported")
                        || lower.contains("unknown mechanism")
                        || lower.contains("unrecognized authentication")
                        || lower.contains("auth=xoauth2")
                    {
                        format!(
                            "IMAP unsupported authentication mechanism on {}: {}",
                            config.host, msg
                        )
                    } else {
                        format!(
                            "IMAP XOAUTH2 authentication failed for {}: {}",
                            username, msg
                        )
                    }
                })?
        } else {
            client
                .login(username, &config.password)
                .await
                .map_err(|(e, _)| {
                    let safe = crate::security::redact_secret_and_sensitive_text(
                        &e.to_string(),
                        &[&config.password],
                    );
                    format!("IMAP login failed for {}: {}", username, safe)
                })?
        };

        Ok(session)
    }

    async fn connect(
        config: &ImapSessionConfig,
    ) -> Result<async_imap::Session<ImapTransportStream>, String> {
        Self::connect_with_telemetry(config, None).await
    }

    /// Tests IMAP TLS handshake and authentication credentials
    pub async fn test_connection(config: &ImapSessionConfig) -> Result<(), String> {
        let mut session = Self::connect(config).await?;
        let _ = session.logout().await;
        Ok(())
    }

    /// Discovers selectable mailboxes on an already-authenticated session.
    pub async fn list_folders_on_session(
        account_id: &str,
        session: &mut async_imap::Session<ImapTransportStream>,
    ) -> Result<Vec<FolderRecord>, String> {
        let mut names_stream = session
            .list(Some(""), Some("*"))
            .await
            .map_err(|e| format!("IMAP LIST failed: {}", e))?;

        let mut folders = Vec::new();
        let mut assigned_primary_types: HashSet<&'static str> = HashSet::new();
        let mut seen_ids: HashSet<String> = HashSet::new();

        while let Some(name_res) = names_stream.next().await {
            let name = match name_res {
                Ok(n) => n,
                Err(_) => continue,
            };

            // Skip \Noselect container mailboxes (e.g. [Gmail])
            if name
                .attributes()
                .iter()
                .any(|attr| matches!(attr, async_imap::types::NameAttribute::NoSelect))
            {
                continue;
            }

            let mailbox_name = name.name();
            let lower = mailbox_name.to_lowercase();

            let mut special_type: Option<&'static str> = None;
            for attr in name.attributes() {
                let debug_attr = format!("{:?}", attr).to_ascii_lowercase();
                if debug_attr.contains("sent") {
                    special_type = Some("sent");
                    break;
                } else if debug_attr.contains("drafts") {
                    special_type = Some("drafts");
                    break;
                } else if debug_attr.contains("trash") {
                    special_type = Some("trash");
                    break;
                } else if debug_attr.contains("junk") {
                    special_type = Some("spam");
                    break;
                } else if debug_attr.contains("archive") {
                    special_type = Some("archive");
                    break;
                } else if debug_attr.contains("all") {
                    special_type = Some("all_mail");
                    break;
                }
            }

            let folder_type: &'static str = if lower == "inbox" {
                "inbox"
            } else if let Some(st) = special_type {
                st
            } else if matches!(
                lower.as_str(),
                "sent"
                    | "sent items"
                    | "sent messages"
                    | "[gmail]/sent mail"
                    | "[google mail]/sent mail"
            ) {
                "sent"
            } else if matches!(
                lower.as_str(),
                "drafts" | "draft" | "[gmail]/drafts" | "[google mail]/drafts"
            ) {
                "drafts"
            } else if matches!(
                lower.as_str(),
                "trash"
                    | "deleted"
                    | "deleted items"
                    | "deleted messages"
                    | "bin"
                    | "[gmail]/trash"
                    | "[gmail]/bin"
                    | "[google mail]/trash"
                    | "[google mail]/bin"
            ) {
                "trash"
            } else if matches!(
                lower.as_str(),
                "spam"
                    | "junk"
                    | "junk email"
                    | "bulk mail"
                    | "[gmail]/spam"
                    | "[google mail]/spam"
            ) {
                "spam"
            } else if matches!(lower.as_str(), "archive" | "archived") {
                "archive"
            } else if matches!(
                lower.as_str(),
                "[gmail]/all mail" | "[google mail]/all mail"
            ) {
                "all_mail"
            } else {
                "custom"
            };

            let clean_name = mailbox_name
                .to_lowercase()
                .replace(' ', "_")
                .replace('/', "_")
                .replace('\\', "_")
                .replace('[', "")
                .replace(']', "");

            let mut fld_id =
                if folder_type != "custom" && !assigned_primary_types.contains(folder_type) {
                    assigned_primary_types.insert(folder_type);
                    format!("fld_{}_{}", account_id, folder_type)
                } else {
                    format!("fld_{}_{}", account_id, clean_name)
                };

            if !seen_ids.insert(fld_id.clone()) {
                fld_id = format!("fld_{}_{}_{}", account_id, clean_name, folders.len());
                seen_ids.insert(fld_id.clone());
            }

            folders.push(FolderRecord {
                id: fld_id,
                account_id: account_id.to_string(),
                name: mailbox_name.to_string(),
                server_path: mailbox_name.to_string(),
                folder_type: folder_type.to_string(),
                total_count: 0,
                unread_count: 0,
                parent_id: None,
                is_favorite: false,
                is_local_only: false,
                sort_order: 0,
            });
        }

        drop(names_stream);
        Ok(folders)
    }

    /// Discovers all selectable server mailboxes and maps them to normalized FolderRecords
    pub async fn list_folders(
        account_id: &str,
        config: &ImapSessionConfig,
    ) -> Result<Vec<FolderRecord>, String> {
        let mut session = Self::connect(config).await?;
        let folders = Self::list_folders_on_session(account_id, &mut session).await?;
        let _ = session.logout().await;
        Ok(folders)
    }

    /// Performs delta synchronization while preserving resumable backward history backfill.
    pub async fn sync_folder(
        account_id: &str,
        folder_id: &str,
        mailbox_path: &str,
        last_seen_uid: u32,
        expected_uid_validity: u32,
        batch_limit: u32,
        config: &ImapSessionConfig,
    ) -> Result<ImapFetchResult, String> {
        Self::sync_folder_with_options(
            account_id,
            folder_id,
            mailbox_path,
            last_seen_uid,
            expected_uid_validity,
            0,
            batch_limit,
            None,
            config,
        )
        .await
    }

    /// Synchronizes new messages (UID > last_seen_uid) AND incrementally backfills older history
    /// when `backfill_before_uid > 1` so large mailboxes are never permanently truncated at 100 messages.
    pub async fn sync_folder_with_options(
        account_id: &str,
        folder_id: &str,
        mailbox_path: &str,
        last_seen_uid: u32,
        expected_uid_validity: u32,
        backfill_before_uid: u32,
        batch_limit: u32,
        attachments_dir: Option<&Path>,
        config: &ImapSessionConfig,
    ) -> Result<ImapFetchResult, String> {
        let mut session = Self::connect(config).await?;

        let mailbox = session
            .select(mailbox_path)
            .await
            .map_err(|e| format!("SELECT {} failed: {}", mailbox_path, e))?;

        let uid_validity = mailbox.uid_validity.unwrap_or(0);
        let uid_validity_changed = expected_uid_validity != 0
            && uid_validity != 0
            && expected_uid_validity != uid_validity;
        let effective_last_uid = if uid_validity_changed {
            0
        } else {
            last_seen_uid
        };

        let mut fetched_messages = Vec::new();
        let mut fetched_attachments = Vec::new();
        let mut current_highest_uid = effective_last_uid;
        let mut next_backfill_cursor = if uid_validity_changed {
            0
        } else {
            backfill_before_uid
        };

        let search_query = if effective_last_uid == 0 {
            "ALL".to_string()
        } else {
            format!("UID {}:*", effective_last_uid + 1)
        };

        let uids = session
            .uid_search(&search_query)
            .await
            .map_err(|e| format!("UID SEARCH failed: {}", e))?;

        let mut new_uids: Vec<u32> = uids
            .into_iter()
            .filter(|&u| u > effective_last_uid)
            .collect();
        new_uids.sort_unstable();

        let page_size = (batch_limit.max(100)) as usize;
        if effective_last_uid == 0 && new_uids.len() > page_size {
            let start = new_uids.len() - page_size;
            let oldest_fetched = new_uids[start];
            current_highest_uid = *new_uids.last().unwrap_or(&0);
            next_backfill_cursor = oldest_fetched;
            new_uids = new_uids[start..].to_vec();
        } else if effective_last_uid == 0 {
            next_backfill_cursor = 0;
        }

        let mut target_uids = new_uids;
        if effective_last_uid > 0 && next_backfill_cursor > 1 {
            let range_query = format!("UID 1:{}", next_backfill_cursor - 1);
            if let Ok(older_set) = session.uid_search(&range_query).await {
                let mut older_uids: Vec<u32> = older_set
                    .into_iter()
                    .filter(|&u| u > 0 && u < next_backfill_cursor)
                    .collect();
                older_uids.sort_unstable();
                if older_uids.len() > page_size {
                    let start = older_uids.len() - page_size;
                    next_backfill_cursor = older_uids[start];
                    older_uids = older_uids[start..].to_vec();
                } else {
                    next_backfill_cursor = 0;
                }
                for u in older_uids {
                    if !target_uids.contains(&u) {
                        target_uids.push(u);
                    }
                }
                target_uids.sort_unstable();
            }
        }

        for chunk in target_uids.chunks(batch_limit.max(1) as usize) {
            let uid_set = chunk
                .iter()
                .map(|u| u.to_string())
                .collect::<Vec<_>>()
                .join(",");

            let mut messages_stream = session
                .uid_fetch(&uid_set, "(FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[])")
                .await
                .map_err(|e| format!("UID FETCH failed for {}: {}", uid_set, e))?;

            while let Some(msg_res) = messages_stream.next().await {
                let msg = match msg_res {
                    Ok(m) => m,
                    Err(_) => continue,
                };

                let uid = msg.uid.unwrap_or(0);
                if uid == 0 {
                    continue;
                }
                if uid > current_highest_uid {
                    current_highest_uid = uid;
                }

                let msg_id = format!("msg_{}_{}_{}", account_id, folder_id, uid);
                let flags: Vec<_> = msg.flags().collect();
                let is_read = flags.iter().any(|f| *f == async_imap::types::Flag::Seen);
                let is_starred = flags.iter().any(|f| *f == async_imap::types::Flag::Flagged);

                let raw_body = msg.body().unwrap_or(&[]);
                let parsed = parse_mime_bytes_with_dir(raw_body, &msg_id, attachments_dir);

                let timestamp = msg
                    .internal_date()
                    .map(|d| d.timestamp_millis())
                    .or(parsed.date_millis)
                    .unwrap_or_else(|| chrono::Utc::now().timestamp_millis());

                let has_attachments = !parsed.attachments.is_empty();
                fetched_attachments.extend(parsed.attachments.clone());

                fetched_messages.push(MessageRecord {
                    id: msg_id,
                    account_id: account_id.to_string(),
                    folder_id: folder_id.to_string(),
                    server_uid: uid,
                    server_uidl: None,
                    sender_name: parsed.sender_name,
                    sender_address: parsed.sender_address,
                    to_recipients: parsed.to_recipients,
                    cc_recipients: parsed.cc_recipients,
                    bcc_recipients: parsed.bcc_recipients,
                    subject: parsed.subject,
                    snippet: parsed.snippet,
                    body_text: parsed.body_text,
                    body_html: parsed.body_html,
                    timestamp,
                    is_read,
                    is_starred,
                    is_important: false,
                    is_draft: false,
                    has_attachments,
                    size_bytes: msg.size.unwrap_or(raw_body.len() as u32) as u64,
                    attachments: parsed.attachments,
                    tag_ids: Vec::new(),
                });
            }
        }

        let _ = session.logout().await;

        Ok(ImapFetchResult {
            messages: fetched_messages,
            attachments: fetched_attachments,
            highest_uid: current_highest_uid,
            uid_validity,
            backfill_cursor_uid: next_backfill_cursor,
            uid_validity_changed,
        })
    }

    /// Streams ALL eligible messages in a folder on an existing authenticated IMAP session,
    /// persisting in bounded batches with resumable cursor checkpoints and cancellation support.
    pub async fn sync_folder_streaming_on_session(
        session: &mut async_imap::Session<ImapTransportStream>,
        account_id: &str,
        folder: &FolderRecord,
        sync_state: Option<&SyncStateRecord>,
        attachments_dir: Option<&Path>,
        db: &Arc<MailDatabase>,
        telemetry: Option<&SyncTelemetryTracker>,
    ) -> Result<ImapFolderSyncSummary, String> {
        Self::sync_folder_streaming_on_session_with_options(
            session,
            account_id,
            folder,
            sync_state,
            attachments_dir,
            db,
            telemetry,
            ImapSyncOptions::default(),
        )
        .await
    }

    pub async fn sync_folder_streaming_on_session_with_options(
        session: &mut async_imap::Session<ImapTransportStream>,
        account_id: &str,
        folder: &FolderRecord,
        sync_state: Option<&SyncStateRecord>,
        attachments_dir: Option<&Path>,
        db: &Arc<MailDatabase>,
        telemetry: Option<&SyncTelemetryTracker>,
        options: ImapSyncOptions,
    ) -> Result<ImapFolderSyncSummary, String> {
        let cancel_flag = telemetry.map(|t| t.cancel_token());
        let is_cancelled = || {
            cancel_flag
                .as_ref()
                .map(|f| f.load(Ordering::Relaxed))
                .unwrap_or(false)
        };

        if let Some(t) = telemetry {
            t.set_current_folder(Some(folder.name.clone()));
            t.set_phase(
                SyncPhase::DiscoveringMessages,
                format!("Discovering messages in {}...", folder.name),
            );
        }

        let mailbox = session
            .select(&folder.server_path)
            .await
            .map_err(|e| format!("SELECT {} failed: {}", folder.server_path, e))?;

        let uid_validity = mailbox.uid_validity.unwrap_or(0);
        let prev_highest = sync_state.map(|s| s.highest_uid).unwrap_or(0);
        let prev_validity = sync_state.map(|s| s.uid_validity).unwrap_or(0);
        let prev_backfill = sync_state.map(|s| s.backfill_cursor_uid).unwrap_or(0);

        let uid_validity_changed =
            prev_validity != 0 && uid_validity != 0 && prev_validity != uid_validity;
        if uid_validity_changed {
            let _ = db.delete_folder_messages(account_id, &folder.id);
        }

        let effective_last_uid = if uid_validity_changed {
            0
        } else {
            prev_highest
        };
        let mut current_highest_uid = effective_last_uid;
        let mut next_backfill_cursor = if uid_validity_changed {
            0
        } else {
            prev_backfill
        };

        let chunk_cap = options.effective_chunk_size();
        let mut persisted_uids = db
            .get_folder_imap_server_uids(account_id, &folder.id)
            .map_err(|e| format!("Failed to load persisted IMAP UIDs: {}", e))?;
        let local_imap_count = persisted_uids.len() as u32;
        let reconcile_missing_uids = effective_last_uid > 0
            && local_imap_count < mailbox.exists
            && options.since_date_imap.is_none();
        // Fast-path only when UIDNEXT proves no new messages exist, no backfill remains,
        // and local IMAP UIDs account for every message the server reports.
        let uid_next_unchanged = effective_last_uid > 0
            && !uid_validity_changed
            && next_backfill_cursor == 0
            && local_imap_count >= mailbox.exists
            && mailbox
                .uid_next
                .is_some_and(|next| next <= effective_last_uid.saturating_add(1));

        let server_uids: Vec<u32> = if uid_next_unchanged {
            Vec::new()
        } else {
            let search_query = if effective_last_uid == 0 {
                if let Some(ref since) = options.since_date_imap {
                    format!("SINCE {}", since)
                } else {
                    "ALL".to_string()
                }
            } else if reconcile_missing_uids {
                "ALL".to_string()
            } else {
                format!("UID {}:*", effective_last_uid + 1)
            };

            let uids = session
                .uid_search(&search_query)
                .await
                .map_err(|e| format!("UID SEARCH failed: {}", e))?;

            let mut list: Vec<u32> = uids
                .into_iter()
                .filter(|&u| reconcile_missing_uids || u > effective_last_uid)
                .collect();
            list.sort_unstable();
            list
        };
        let new_uids: Vec<u32> = server_uids
            .iter()
            .copied()
            .filter(|uid| !persisted_uids.contains(uid))
            .collect();
        if reconcile_missing_uids {
            current_highest_uid = 0;
            next_backfill_cursor = 0;
        }
        current_highest_uid =
            advance_contiguous_uid_checkpoint(&server_uids, &persisted_uids, current_highest_uid);

        // Also gather any unfinished older backfill UIDs
        let mut older_server_uids: Vec<u32> = Vec::new();
        let mut older_search_completed = false;
        if effective_last_uid > 0 && next_backfill_cursor > 1 && !reconcile_missing_uids {
            let range_query = format!("UID 1:{}", next_backfill_cursor - 1);
            if let Ok(older_set) = session.uid_search(&range_query).await {
                older_search_completed = true;
                older_server_uids = older_set
                    .into_iter()
                    .filter(|&u| u > 0 && u < next_backfill_cursor && u <= effective_last_uid)
                    .collect();
                older_server_uids.sort_unstable();
            }
        }
        let older_uids: Vec<u32> = older_server_uids
            .iter()
            .copied()
            .filter(|uid| !persisted_uids.contains(uid))
            .collect();
        if effective_last_uid == 0 {
            next_backfill_cursor = unresolved_uid_cursor(&server_uids, &persisted_uids);
        } else if older_search_completed {
            next_backfill_cursor = unresolved_uid_cursor(&older_server_uids, &persisted_uids);
        }

        let total_discovered = (new_uids.len() + older_uids.len()) as u32;

        if let Some(t) = telemetry {
            t.add_discovered_messages(total_discovered);
        }

        let mut total_inserted: u32 = 0;
        let mut total_updated: u32 = 0;
        let mut total_processed_this_folder: u32 = 0;
        let mut failed_uids = Vec::new();
        let mut hit_limit = false;
        let mut was_cancelled = false;
        let max_msgs = options.max_messages;

        if total_discovered > 0 {
            if let Some(t) = telemetry {
                t.set_phase(
                    SyncPhase::DownloadingMessages,
                    format!("Downloading {}...", folder.name),
                );
            }

            if effective_last_uid == 0 {
                // Initial sync: fetch newest chunks first while monotonically advancing backfill_cursor down to 0
                let mut idx = new_uids.len();
                while idx > 0 {
                    if is_cancelled() {
                        was_cancelled = true;
                        break;
                    }
                    if max_msgs > 0 && total_processed_this_folder >= max_msgs {
                        hit_limit = true;
                        break;
                    }
                    let remaining_budget = if max_msgs > 0 {
                        (max_msgs - total_processed_this_folder) as usize
                    } else {
                        chunk_cap
                    };
                    let chunk_len = chunk_cap.min(remaining_budget.max(1));
                    let start = idx.saturating_sub(chunk_len);
                    let chunk = &new_uids[start..idx];

                    let chunk_result = Self::fetch_and_save_imap_chunk_with_options(
                        session,
                        account_id,
                        &folder.id,
                        chunk,
                        attachments_dir,
                        db,
                        telemetry,
                        &options,
                    )
                    .await?;

                    total_inserted += chunk_result.inserted;
                    total_updated += chunk_result.updated;
                    persisted_uids.extend(chunk_result.persisted_uids);
                    failed_uids.extend(chunk_result.failed_uids);
                    total_processed_this_folder += chunk.len() as u32;
                    current_highest_uid = advance_contiguous_uid_checkpoint(
                        &server_uids,
                        &persisted_uids,
                        current_highest_uid,
                    );
                    next_backfill_cursor = unresolved_uid_cursor(&server_uids, &persisted_uids);
                    idx = start;

                    let _ = db.update_sync_state(&SyncStateRecord {
                        account_id: account_id.to_string(),
                        folder_id: folder.id.clone(),
                        highest_uid: current_highest_uid,
                        uid_validity,
                        last_sync_time: chrono::Utc::now().timestamp_millis(),
                        backfill_cursor_uid: next_backfill_cursor,
                    });

                    if max_msgs > 0 && total_processed_this_folder >= max_msgs && idx > 0 {
                        hit_limit = true;
                        break;
                    }
                }
            } else {
                // 1. Fetch new UIDs ascending so highest_uid advances monotonically
                let mut pos = 0;
                while pos < new_uids.len() {
                    if is_cancelled() {
                        was_cancelled = true;
                        break;
                    }
                    if max_msgs > 0 && total_processed_this_folder >= max_msgs {
                        hit_limit = true;
                        break;
                    }
                    let remaining_budget = if max_msgs > 0 {
                        (max_msgs - total_processed_this_folder) as usize
                    } else {
                        chunk_cap
                    };
                    let end = (pos + chunk_cap.min(remaining_budget.max(1))).min(new_uids.len());
                    let chunk = &new_uids[pos..end];
                    pos = end;

                    let chunk_result = Self::fetch_and_save_imap_chunk_with_options(
                        session,
                        account_id,
                        &folder.id,
                        chunk,
                        attachments_dir,
                        db,
                        telemetry,
                        &options,
                    )
                    .await?;
                    total_inserted += chunk_result.inserted;
                    total_updated += chunk_result.updated;
                    persisted_uids.extend(chunk_result.persisted_uids);
                    failed_uids.extend(chunk_result.failed_uids);
                    total_processed_this_folder += chunk.len() as u32;
                    current_highest_uid = advance_contiguous_uid_checkpoint(
                        &server_uids,
                        &persisted_uids,
                        current_highest_uid,
                    );

                    let _ = db.update_sync_state(&SyncStateRecord {
                        account_id: account_id.to_string(),
                        folder_id: folder.id.clone(),
                        highest_uid: current_highest_uid,
                        uid_validity,
                        last_sync_time: chrono::Utc::now().timestamp_millis(),
                        backfill_cursor_uid: next_backfill_cursor,
                    });
                }
                if max_msgs > 0
                    && total_processed_this_folder >= max_msgs
                    && (pos < new_uids.len() || !older_uids.is_empty())
                {
                    hit_limit = true;
                }

                // 2. Finish any remaining older backfill UIDs descending
                if !was_cancelled && !hit_limit && !older_uids.is_empty() {
                    let mut idx = older_uids.len();
                    while idx > 0 {
                        if is_cancelled() {
                            was_cancelled = true;
                            break;
                        }
                        if max_msgs > 0 && total_processed_this_folder >= max_msgs {
                            hit_limit = true;
                            break;
                        }
                        let remaining_budget = if max_msgs > 0 {
                            (max_msgs - total_processed_this_folder) as usize
                        } else {
                            chunk_cap
                        };
                        let start = idx.saturating_sub(chunk_cap.min(remaining_budget.max(1)));
                        let chunk = &older_uids[start..idx];

                        let chunk_result = Self::fetch_and_save_imap_chunk_with_options(
                            session,
                            account_id,
                            &folder.id,
                            chunk,
                            attachments_dir,
                            db,
                            telemetry,
                            &options,
                        )
                        .await?;
                        total_inserted += chunk_result.inserted;
                        total_updated += chunk_result.updated;
                        persisted_uids.extend(chunk_result.persisted_uids);
                        failed_uids.extend(chunk_result.failed_uids);
                        total_processed_this_folder += chunk.len() as u32;
                        next_backfill_cursor =
                            unresolved_uid_cursor(&older_server_uids, &persisted_uids);
                        idx = start;

                        let _ = db.update_sync_state(&SyncStateRecord {
                            account_id: account_id.to_string(),
                            folder_id: folder.id.clone(),
                            highest_uid: current_highest_uid,
                            uid_validity,
                            last_sync_time: chrono::Utc::now().timestamp_millis(),
                            backfill_cursor_uid: next_backfill_cursor,
                        });

                        if max_msgs > 0 && total_processed_this_folder >= max_msgs && idx > 0 {
                            hit_limit = true;
                            break;
                        }
                    }
                }
            }
        } else {
            let _ = db.update_sync_state(&SyncStateRecord {
                account_id: account_id.to_string(),
                folder_id: folder.id.clone(),
                highest_uid: current_highest_uid,
                uid_validity,
                last_sync_time: chrono::Utc::now().timestamp_millis(),
                backfill_cursor_uid: next_backfill_cursor,
            });
        }

        // Reconcile server \Seen / \Flagged flags on the SAME session (zero extra TCP/TLS connection!)
        if !was_cancelled && !hit_limit && effective_last_uid > 0 && !uid_validity_changed {
            if let Ok(flags) = Self::fetch_folder_flags_selected(session, effective_last_uid).await
            {
                if let Ok(reconciled) = db.reconcile_folder_flags(account_id, &folder.id, &flags) {
                    total_updated += reconciled;
                }
            }
        }

        Ok(ImapFolderSyncSummary {
            messages_discovered: total_discovered,
            messages_downloaded: total_inserted,
            messages_updated: total_updated,
            failed_uids,
            highest_uid: current_highest_uid,
            uid_validity,
            backfill_cursor_uid: next_backfill_cursor,
            hit_limit,
            cancelled: was_cancelled,
        })
    }

    async fn fetch_and_save_imap_chunk_with_options(
        session: &mut async_imap::Session<ImapTransportStream>,
        account_id: &str,
        folder_id: &str,
        chunk: &[u32],
        attachments_dir: Option<&Path>,
        db: &Arc<MailDatabase>,
        telemetry: Option<&SyncTelemetryTracker>,
        options: &ImapSyncOptions,
    ) -> Result<ImapChunkSyncResult, String> {
        let uid_set = chunk
            .iter()
            .map(|u| u.to_string())
            .collect::<Vec<_>>()
            .join(",");

        let fetch_attr = if options.headers_only {
            "(FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[HEADER])"
        } else {
            "(FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[])"
        };

        let effective_att_dir = if options.skip_attachments_disk {
            None
        } else {
            attachments_dir
        };
        let first_err = match session.uid_fetch(&uid_set, fetch_attr).await {
            Ok(s) => {
                return Self::process_imap_fetch_stream(
                    s,
                    account_id,
                    folder_id,
                    chunk,
                    effective_att_dir,
                    db,
                    telemetry,
                )
                .await
                .map_err(|err| format!("IMAP FETCH chunk [{}] failed: {}", uid_set, err));
            }
            Err(e) => e.to_string(),
        };

        if options.retry_failed {
            tokio::time::sleep(options.retry_delay(0)).await;
            let s = session
                .uid_fetch(&uid_set, fetch_attr)
                .await
                .map_err(|e2| {
                    if let Some(t) = telemetry {
                        t.increment_failed(chunk.len() as u32);
                    }
                    format!(
                        "UID FETCH failed for {} after retry: {} (initial: {})",
                        uid_set, e2, first_err
                    )
                })?;
            return Self::process_imap_fetch_stream(
                s,
                account_id,
                folder_id,
                chunk,
                effective_att_dir,
                db,
                telemetry,
            )
            .await
            .map_err(|err| format!("IMAP FETCH chunk [{}] failed after retry: {}", uid_set, err));
        }

        if let Some(t) = telemetry {
            t.increment_failed(chunk.len() as u32);
        }
        Err(format!("UID FETCH failed for {}: {}", uid_set, first_err))
    }

    async fn process_imap_fetch_stream<'a>(
        mut messages_stream: impl futures::Stream<Item = Result<async_imap::types::Fetch, async_imap::error::Error>>
            + Unpin,
        account_id: &str,
        folder_id: &str,
        chunk: &[u32],
        attachments_dir: Option<&Path>,
        db: &Arc<MailDatabase>,
        telemetry: Option<&SyncTelemetryTracker>,
    ) -> Result<ImapChunkSyncResult, String> {
        struct RawImapMsg {
            uid: u32,
            is_read: bool,
            is_starred: bool,
            internal_date_ms: Option<i64>,
            rfc822_size: Option<u32>,
            body: Vec<u8>,
        }

        let mut raw_batch = Vec::with_capacity(chunk.len());
        let requested_uids: HashSet<u32> = chunk.iter().copied().collect();
        let mut fetched_uids = HashSet::with_capacity(chunk.len());
        while let Some(msg_res) = messages_stream.next().await {
            let msg = match msg_res {
                Ok(m) => m,
                Err(_) => continue,
            };
            let uid = msg.uid.unwrap_or(0);
            if uid == 0 || !requested_uids.contains(&uid) || !fetched_uids.insert(uid) {
                continue;
            }
            let flags: Vec<_> = msg.flags().collect();
            let is_read = flags.iter().any(|f| *f == async_imap::types::Flag::Seen);
            let is_starred = flags.iter().any(|f| *f == async_imap::types::Flag::Flagged);
            let internal_date_ms = msg.internal_date().map(|d| d.timestamp_millis());
            let rfc822_size = msg.size;
            let body = msg.body().or_else(|| msg.header()).unwrap_or(&[]).to_vec();

            if let Some(t) = telemetry {
                t.increment_downloaded(1);
            }

            raw_batch.push(RawImapMsg {
                uid,
                is_read,
                is_starred,
                internal_date_ms,
                rfc822_size,
                body,
            });
        }
        drop(messages_stream);

        let mut failed_uids: Vec<u32> = chunk
            .iter()
            .copied()
            .filter(|uid| !fetched_uids.contains(uid))
            .collect();
        failed_uids.sort_unstable();
        if !failed_uids.is_empty() {
            if let Some(t) = telemetry {
                t.increment_failed(failed_uids.len() as u32);
                let chunk_uids = chunk
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(",");
                t.record_error(format!(
                    "IMAP FETCH incomplete: folder_id={} chunk=[{}] failed_uids=[{}]",
                    folder_id,
                    chunk_uids,
                    failed_uids
                        .iter()
                        .map(u32::to_string)
                        .collect::<Vec<_>>()
                        .join(",")
                ));
            }
        }

        if raw_batch.is_empty() {
            return Ok(ImapChunkSyncResult {
                inserted: 0,
                updated: 0,
                persisted_uids: Vec::new(),
                failed_uids,
            });
        }

        let mut persisted_uids: Vec<u32> = fetched_uids.into_iter().collect();
        persisted_uids.sort_unstable();
        let db_clone = db.clone();
        let acc_id = account_id.to_string();
        let fld_id = folder_id.to_string();
        let att_dir = attachments_dir.map(Path::to_path_buf);
        let tel_clone = telemetry.cloned();

        let result = tokio::task::spawn_blocking(move || -> Result<(u32, u32), String> {
            let mut records = Vec::with_capacity(raw_batch.len());
            let mut cid_pairs: Vec<(String, String)> = Vec::new();
            for item in raw_batch {
                let msg_id = format!("msg_{}_{}_{}", acc_id, fld_id, item.uid);
                let parsed = parse_mime_bytes_with_dir(&item.body, &msg_id, att_dir.as_deref());
                cid_pairs.extend(parsed.cid_attachments);
                let body_len = item.body.len() as u32;
                drop(item.body);

                let timestamp = item
                    .internal_date_ms
                    .or(parsed.date_millis)
                    .unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
                if let Some(ref t) = tel_clone {
                    t.set_latest_message_timestamp(timestamp);
                }
                let has_attachments = !parsed.attachments.is_empty();

                records.push(MessageRecord {
                    id: msg_id,
                    account_id: acc_id.clone(),
                    folder_id: fld_id.clone(),
                    server_uid: item.uid,
                    server_uidl: None,
                    sender_name: parsed.sender_name,
                    sender_address: parsed.sender_address,
                    to_recipients: parsed.to_recipients,
                    cc_recipients: parsed.cc_recipients,
                    bcc_recipients: parsed.bcc_recipients,
                    subject: parsed.subject,
                    snippet: parsed.snippet,
                    body_text: parsed.body_text,
                    body_html: parsed.body_html,
                    timestamp,
                    is_read: item.is_read,
                    is_starred: item.is_starred,
                    is_important: false,
                    is_draft: false,
                    has_attachments,
                    size_bytes: item.rfc822_size.unwrap_or(body_len) as u64,
                    attachments: parsed.attachments,
                    tag_ids: Vec::new(),
                });
            }
            let res = db_clone
                .save_messages_batch(&records)
                .map_err(|e| format!("SQLite save error: {}", e))?;
            for (att_id, cid) in cid_pairs {
                let _ = db_clone.set_attachment_cid_and_hash(&att_id, Some(&cid), true, None);
            }
            if res.0 > 0 {
                let _ = crate::storage::rules::apply_rules_to_messages(&db_clone, &records, true);
            }
            Ok(res)
        })
        .await
        .map_err(|e| format!("IMAP parse/save task failed: {}", e))??;
        let (inserted, updated) = result;
        Ok(ImapChunkSyncResult {
            inserted,
            updated,
            persisted_uids,
            failed_uids,
        })
    }

    async fn fetch_folder_flags_selected(
        session: &mut async_imap::Session<ImapTransportStream>,
        max_uid: u32,
    ) -> Result<Vec<(u32, bool, bool)>, String> {
        if max_uid == 0 {
            return Ok(Vec::new());
        }
        let uid_range = format!("1:{}", max_uid);
        let mut stream = session
            .uid_fetch(&uid_range, "(FLAGS)")
            .await
            .map_err(|e| format!("UID FETCH FLAGS failed: {}", e))?;

        let mut results = Vec::new();
        while let Some(item) = stream.next().await {
            if let Ok(msg) = item {
                if let Some(uid) = msg.uid {
                    let flags: Vec<_> = msg.flags().collect();
                    let seen = flags.iter().any(|f| *f == async_imap::types::Flag::Seen);
                    let flagged = flags.iter().any(|f| *f == async_imap::types::Flag::Flagged);
                    results.push((uid, seen, flagged));
                }
            }
        }
        drop(stream);
        Ok(results)
    }

    /// Reconciles server \Seen and \Flagged flags for synced UIDs up to `max_uid`.
    pub async fn fetch_folder_flags(
        mailbox_path: &str,
        max_uid: u32,
        config: &ImapSessionConfig,
    ) -> Result<Vec<(u32, bool, bool)>, String> {
        if max_uid == 0 {
            return Ok(Vec::new());
        }
        let mut session = Self::connect(config).await?;
        session
            .select(mailbox_path)
            .await
            .map_err(|e| format!("SELECT {} failed: {}", mailbox_path, e))?;

        let results = Self::fetch_folder_flags_selected(&mut session, max_uid).await?;
        let _ = session.logout().await;
        Ok(results)
    }

    /// Updates read status on the server
    pub async fn set_flag_seen(
        mailbox_path: &str,
        uid: u32,
        seen: bool,
        config: &ImapSessionConfig,
    ) -> Result<(), String> {
        let mut session = Self::connect(config).await?;
        session
            .select(mailbox_path)
            .await
            .map_err(|e| e.to_string())?;

        let flags = if seen {
            "+FLAGS (\\Seen)"
        } else {
            "-FLAGS (\\Seen)"
        };
        let mut stream = session
            .uid_store(&uid.to_string(), flags)
            .await
            .map_err(|e| e.to_string())?;
        while let Some(_) = stream.next().await {}
        drop(stream);

        let _ = session.logout().await;
        Ok(())
    }

    /// Updates starred (\Flagged) status on the server
    pub async fn set_flag_flagged(
        mailbox_path: &str,
        uid: u32,
        flagged: bool,
        config: &ImapSessionConfig,
    ) -> Result<(), String> {
        let mut session = Self::connect(config).await?;
        session
            .select(mailbox_path)
            .await
            .map_err(|e| e.to_string())?;

        let flags = if flagged {
            "+FLAGS (\\Flagged)"
        } else {
            "-FLAGS (\\Flagged)"
        };
        let mut stream = session
            .uid_store(&uid.to_string(), flags)
            .await
            .map_err(|e| e.to_string())?;
        while let Some(_) = stream.next().await {}
        drop(stream);

        let _ = session.logout().await;
        Ok(())
    }

    /// Moves a message to another folder on the server
    pub async fn move_message(
        source_mailbox: &str,
        dest_mailbox: &str,
        uid: u32,
        config: &ImapSessionConfig,
    ) -> Result<(), String> {
        let mut session = Self::connect(config).await?;
        session
            .select(source_mailbox)
            .await
            .map_err(|e| e.to_string())?;

        session
            .uid_copy(&uid.to_string(), dest_mailbox)
            .await
            .map_err(|e| e.to_string())?;
        {
            let mut store_stream = session
                .uid_store(&uid.to_string(), "+FLAGS (\\Deleted)")
                .await
                .map_err(|e| e.to_string())?;
            while let Some(_) = store_stream.next().await {}
        }
        {
            let expunge_stream = session.expunge().await.map_err(|e| e.to_string())?;
            tokio::pin!(expunge_stream);
            while let Some(_) = expunge_stream.next().await {}
        }

        let _ = session.logout().await;
        Ok(())
    }

    /// Deletes (expunges) a message from the server mailbox
    pub async fn delete_message_uid(
        mailbox_path: &str,
        uid: u32,
        config: &ImapSessionConfig,
    ) -> Result<(), String> {
        let mut session = Self::connect(config).await?;
        session
            .select(mailbox_path)
            .await
            .map_err(|e| e.to_string())?;

        {
            let mut store_stream = session
                .uid_store(&uid.to_string(), "+FLAGS (\\Deleted)")
                .await
                .map_err(|e| e.to_string())?;
            while let Some(_) = store_stream.next().await {}
        }
        {
            let expunge_stream = session.expunge().await.map_err(|e| e.to_string())?;
            tokio::pin!(expunge_stream);
            while let Some(_) = expunge_stream.next().await {}
        }

        let _ = session.logout().await;
        Ok(())
    }

    /// Fetches the full MIME body and attachments for a single message UID on demand
    /// (used when messages were initially synced with `headers_only = true`).
    pub async fn fetch_single_message_body(
        account_id: &str,
        folder_id: &str,
        mailbox_path: &str,
        uid: u32,
        attachments_dir: Option<&Path>,
        db: &Arc<MailDatabase>,
        config: &ImapSessionConfig,
    ) -> Result<MessageRecord, String> {
        let mut session = Self::connect(config).await?;
        session
            .select(mailbox_path)
            .await
            .map_err(|e| format!("SELECT {} failed: {}", mailbox_path, e))?;

        let mut stream = session
            .uid_fetch(
                &uid.to_string(),
                "(FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[])",
            )
            .await
            .map_err(|e| format!("UID FETCH {} failed: {}", uid, e))?;

        let mut raw_body: Option<Vec<u8>> = None;
        let mut is_read = false;
        let mut is_starred = false;
        let mut internal_ts: Option<i64> = None;
        let mut msg_size: Option<u32> = None;

        while let Some(item) = stream.next().await {
            if let Ok(msg) = item {
                let flags: Vec<_> = msg.flags().collect();
                is_read = flags.iter().any(|f| *f == async_imap::types::Flag::Seen);
                is_starred = flags.iter().any(|f| *f == async_imap::types::Flag::Flagged);
                internal_ts = msg.internal_date().map(|d| d.timestamp_millis());
                msg_size = msg.size;
                if let Some(body) = msg.body() {
                    raw_body = Some(body.to_vec());
                }
            }
        }
        drop(stream);
        let _ = session.logout().await;

        let raw_bytes =
            raw_body.ok_or_else(|| format!("Server returned empty body for UID {}", uid))?;
        let msg_id = format!("msg_{}_{}_{}", account_id, folder_id, uid);
        let parsed = parse_mime_bytes_with_dir(&raw_bytes, &msg_id, attachments_dir);

        let timestamp = internal_ts
            .or(parsed.date_millis)
            .unwrap_or_else(|| chrono::Utc::now().timestamp_millis());

        let has_attachments = !parsed.attachments.is_empty();
        let size_bytes = msg_size.unwrap_or(raw_bytes.len() as u32) as u64;
        let record = MessageRecord {
            id: msg_id.clone(),
            account_id: account_id.to_string(),
            folder_id: folder_id.to_string(),
            server_uid: uid,
            server_uidl: None,
            sender_name: parsed.sender_name,
            sender_address: parsed.sender_address,
            to_recipients: parsed.to_recipients,
            cc_recipients: parsed.cc_recipients,
            bcc_recipients: parsed.bcc_recipients,
            subject: parsed.subject,
            snippet: parsed.snippet,
            body_text: parsed.body_text,
            body_html: parsed.body_html,
            timestamp,
            is_read,
            is_starred,
            is_important: false,
            is_draft: false,
            has_attachments,
            size_bytes,
            attachments: parsed.attachments.clone(),
            tag_ids: Vec::new(),
        };

        db.save_messages_batch(std::slice::from_ref(&record))
            .map_err(|e| format!("Failed to save fetched message body: {}", e))?;
        if !parsed.attachments.is_empty() {
            db.save_attachments_batch(&parsed.attachments)
                .map_err(|e| format!("Failed to save attachments: {}", e))?;
            for (att_id, cid) in parsed.cid_attachments {
                let _ = db.set_attachment_cid_and_hash(&att_id, Some(&cid), true, None);
            }
        }

        Ok(record)
    }

    /// Enters IMAP IDLE on `INBOX` and waits up to `timeout` for server `NewData` notifications.
    /// Returns `Ok(true)` if new mailbox activity was reported, `Ok(false)` on timeout,
    /// or `Err` if IDLE is unsupported or the connection dropped.
    pub async fn wait_inbox_idle_once(
        config: &ImapSessionConfig,
        timeout: std::time::Duration,
    ) -> Result<bool, String> {
        let mut session = Self::connect(config).await?;
        let caps = session.capabilities().await.map_err(|e| e.to_string())?;
        if !caps.has_str("IDLE") {
            let _ = session.logout().await;
            return Err("IMAP server does not advertise IDLE capability".to_string());
        }

        session
            .select("INBOX")
            .await
            .map_err(|e| format!("SELECT INBOX failed: {}", e))?;

        let mut idle = session.idle();
        idle.init()
            .await
            .map_err(|e| format!("IDLE init failed: {}", e))?;
        let (wait_future, _interrupt) = idle.wait_with_timeout(timeout);
        let outcome = wait_future
            .await
            .map_err(|e| format!("IDLE wait failed: {}", e))?;
        let mut session = idle
            .done()
            .await
            .map_err(|e| format!("IDLE done failed: {}", e))?;
        let _ = session.logout().await;

        Ok(matches!(
            outcome,
            async_imap::extensions::idle::IdleResponse::NewData(_)
        ))
    }
}

#[cfg(test)]
mod checkpoint_tests {
    use super::*;

    struct TempDirCleanup(std::path::PathBuf);

    impl Drop for TempDirCleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    async fn fetch_stream_error_reports_requested_uid_as_unresolved() {
        let temp_dir = std::env::temp_dir().join(format!(
            "celestial_imap_stream_error_{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let _cleanup = TempDirCleanup(temp_dir.clone());
        let db_path = temp_dir.join("test.db");
        let db = Arc::new(MailDatabase::new(&db_path).unwrap());
        let telemetry = SyncTelemetryTracker::new();
        telemetry.begin_sync("account", "account", "imap");
        let stream = futures::stream::iter(vec![Err(async_imap::error::Error::ConnectionLost)]);

        let result = CelestialImapClient::process_imap_fetch_stream(
            stream,
            "account",
            "folder",
            &[42],
            None,
            &db,
            Some(&telemetry),
        )
        .await
        .unwrap();

        assert_eq!(result.failed_uids, vec![42]);
        assert!(telemetry
            .snapshot()
            .error_message
            .unwrap()
            .contains("failed_uids=[42]"));
    }
}
