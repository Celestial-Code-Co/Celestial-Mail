use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Instant;

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use tokio::io::{
    AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, ReadBuf, ReadHalf, WriteHalf,
};
use tokio::net::TcpStream;
use tokio_native_tls::TlsStream;

use crate::account_engine::tls::build_tls_connector;
use crate::protocols::parse_mime_bytes_with_dir;
use crate::protocols::validate_endpoint;
use crate::storage::db::MailDatabase;
use crate::storage::models::MessageRecord;
use crate::synchronization::telemetry::{MeteredStream, SyncPhase, SyncTelemetryTracker};

const POP3_BUF_CAPACITY: usize = 128 * 1024;
const POP3_DEFAULT_DB_BATCH_COUNT: usize = 100;
const POP3_DEFAULT_QUEUE_DEPTH: usize = 8;
const POP3_DB_BATCH_TEXT_BYTES: usize = 4 * 1024 * 1024;
const POP3_LARGE_MSG_FLUSH_BYTES: usize = 2 * 1024 * 1024;

pub struct Pop3SessionConfig {
    pub host: String,
    pub port: u16,
    pub ssl: bool,
    pub starttls: bool,
    pub username: String,
    pub password: String,
    pub use_oauth2: bool,
    pub leave_on_server: bool,
}

pub struct Pop3SyncSummary {
    pub messages_discovered: u32,
    pub messages_downloaded: u32,
    pub messages_updated: u32,
    pub failed_messages: u32,
    pub errors: Vec<String>,
    pub hit_limit: bool,
    pub cancelled: bool,
}

#[derive(Debug, Clone)]
pub struct Pop3SyncOptions {
    pub max_messages: u32,
    pub delete_after_download: bool,
    pub retry_failed: bool,
    pub db_batch_count: usize,
    pub queue_depth: usize,
    pub retry_delay_ms: u64,
    pub exponential_backoff: bool,
}

impl Default for Pop3SyncOptions {
    fn default() -> Self {
        Self {
            max_messages: 0,
            delete_after_download: false,
            retry_failed: true,
            db_batch_count: POP3_DEFAULT_DB_BATCH_COUNT,
            queue_depth: POP3_DEFAULT_QUEUE_DEPTH,
            retry_delay_ms: 500,
            exponential_backoff: true,
        }
    }
}

impl Pop3SyncOptions {
    pub fn effective_db_batch_count(&self) -> usize {
        if self.db_batch_count == 0 {
            POP3_DEFAULT_DB_BATCH_COUNT
        } else {
            self.db_batch_count.clamp(25, 250)
        }
    }

    pub fn effective_queue_depth(&self) -> usize {
        if self.queue_depth == 0 {
            POP3_DEFAULT_QUEUE_DEPTH
        } else {
            self.queue_depth.clamp(2, 16)
        }
    }

    pub fn retry_delay(&self, attempt: u32) -> std::time::Duration {
        let base = if self.retry_delay_ms == 0 {
            250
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

enum Pop3Stream {
    Tls(TlsStream<TcpStream>),
    Plain(TcpStream),
}

impl AsyncRead for Pop3Stream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Pop3Stream::Tls(s) => Pin::new(s).poll_read(cx, buf),
            Pop3Stream::Plain(s) => Pin::new(s).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for Pop3Stream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match self.get_mut() {
            Pop3Stream::Tls(s) => Pin::new(s).poll_write(cx, buf),
            Pop3Stream::Plain(s) => Pin::new(s).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Pop3Stream::Tls(s) => Pin::new(s).poll_flush(cx),
            Pop3Stream::Plain(s) => Pin::new(s).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Pop3Stream::Tls(s) => Pin::new(s).poll_shutdown(cx),
            Pop3Stream::Plain(s) => Pin::new(s).poll_shutdown(cx),
        }
    }
}

type Pop3Reader = BufReader<ReadHalf<MeteredStream<Pop3Stream>>>;
type Pop3Writer = WriteHalf<MeteredStream<Pop3Stream>>;

pub struct CelestialPop3Client;

impl CelestialPop3Client {
    /// Connects to a POP3 server with verified TLS encryption (or plain TCP when ssl=false) and verifies authentication
    pub async fn test_connection(config: &Pop3SessionConfig) -> Result<(), String> {
        let (mut reader, mut writer) = Self::connect_and_login(config, None).await?;
        let _ = writer.write_all(b"QUIT\r\n").await;
        let _ = writer.flush().await;
        let mut resp = String::new();
        let _ = reader.read_line(&mut resp).await;
        Ok(())
    }

    /// Establishes connection, records TCP connect latency, validates greeting, upgrades via STLS when requested, and authenticates.
    async fn connect_and_login(
        config: &Pop3SessionConfig,
        telemetry: Option<&SyncTelemetryTracker>,
    ) -> Result<(Pop3Reader, Pop3Writer), String> {
        validate_endpoint(&config.host, config.port, "POP3")?;
        let username = config.username.trim();
        if username.is_empty() {
            return Err("POP3 username is required".to_string());
        }
        if username.contains('\r') || username.contains('\n') {
            return Err("POP3 username contains invalid line-break characters".to_string());
        }
        if config.password.contains('\r') || config.password.contains('\n') {
            return Err("POP3 password contains invalid line-break characters".to_string());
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
        .map_err(|_| format!("POP3 connection timed out to {}", addr))?
        .map_err(|e| format!("POP3 TCP connect error to {}: {}", addr, e))?;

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
            .map_err(|_| format!("POP3 TLS handshake timed out for {}", config.host))?
            .map_err(|e| format!("POP3 TLS handshake failed for {}: {}", config.host, e))?;

            (Pop3Stream::Tls(tls_stream), false)
        } else if config.starttls {
            // RFC 2595 POP3 STLS negotiation before sending credentials.
            let mut plain_reader = BufReader::new(tcp_stream);
            let mut greeting = String::new();
            tokio::time::timeout(
                std::time::Duration::from_secs(15),
                plain_reader.read_line(&mut greeting),
            )
            .await
            .map_err(|_| "Timed out waiting for POP3 greeting".to_string())?
            .map_err(|e| format!("Failed to read POP3 greeting: {}", e))?;
            if !greeting.starts_with("+OK") {
                return Err(format!(
                    "POP3 server rejected connection: {}",
                    greeting.trim()
                ));
            }
            let inner = plain_reader.get_mut();
            inner
                .write_all(b"STLS\r\n")
                .await
                .map_err(|e| format!("Failed sending POP3 STLS: {}", e))?;
            inner
                .flush()
                .await
                .map_err(|e| format!("Failed flushing POP3 STLS: {}", e))?;
            let mut stls_resp = String::new();
            tokio::time::timeout(
                std::time::Duration::from_secs(15),
                plain_reader.read_line(&mut stls_resp),
            )
            .await
            .map_err(|_| "Timed out waiting for POP3 STLS response".to_string())?
            .map_err(|e| format!("Failed reading POP3 STLS response: {}", e))?;
            if !stls_resp.starts_with("+OK") {
                return Err(format!(
                    "POP3 server does not support STARTTLS (STLS rejected: {})",
                    stls_resp.trim()
                ));
            }
            let raw_tcp = plain_reader.into_inner();
            let tokio_tls = build_tls_connector()?;
            let tls_stream = tokio::time::timeout(
                std::time::Duration::from_secs(20),
                tokio_tls.connect(&config.host, raw_tcp),
            )
            .await
            .map_err(|_| format!("POP3 STLS TLS handshake timed out for {}", config.host))?
            .map_err(|e| format!("POP3 STLS TLS handshake failed for {}: {}", config.host, e))?;
            (Pop3Stream::Tls(tls_stream), true)
        } else {
            (Pop3Stream::Plain(tcp_stream), false)
        };

        let metered = MeteredStream::new(stream, telemetry.cloned());
        let (read_half, mut write_half) = tokio::io::split(metered);
        let mut reader = BufReader::with_capacity(POP3_BUF_CAPACITY, read_half);

        if !greeting_already_read {
            let mut greeting = String::new();
            reader
                .read_line(&mut greeting)
                .await
                .map_err(|e| format!("Failed to read POP3 greeting: {}", e))?;

            if !greeting.starts_with("+OK") {
                return Err(format!(
                    "POP3 server rejected connection: {}",
                    greeting.trim()
                ));
            }
        }

        if let Some(t) = telemetry {
            t.set_phase(
                SyncPhase::Authenticating,
                format!("Authenticating {}...", config.username),
            );
        }

        if config.use_oauth2 {
            if config.password.trim().is_empty() {
                return Err(format!(
                    "POP3 XOAUTH2 access token is empty for {}",
                    config.username
                ));
            }

            // Query CAPA when available to verify SASL XOAUTH2 support without downgrading to USER/PASS.
            if write_half.write_all(b"CAPA\r\n").await.is_ok() && write_half.flush().await.is_ok() {
                let mut capa_header = String::new();
                if reader.read_line(&mut capa_header).await.is_ok()
                    && capa_header.starts_with("+OK")
                {
                    let mut sasl_line: Option<String> = None;
                    let mut cap_line = String::new();
                    loop {
                        cap_line.clear();
                        if reader.read_line(&mut cap_line).await.unwrap_or(0) == 0 {
                            break;
                        }
                        let trimmed = cap_line.trim_end_matches(&['\r', '\n'][..]);
                        if trimmed == "." {
                            break;
                        }
                        if trimmed.to_ascii_uppercase().starts_with("SASL") {
                            sasl_line = Some(trimmed.to_string());
                        }
                    }
                    if let Some(sasl) = sasl_line {
                        if !sasl.to_ascii_uppercase().contains("XOAUTH2") {
                            return Err(format!(
                                "POP3 unsupported authentication mechanism: {} does not advertise XOAUTH2 ({})",
                                config.host, sasl
                            ));
                        }
                    }
                }
            }

            let sasl_payload = format!(
                "user={}\x01auth=Bearer {}\x01\x01",
                username, config.password
            );
            let b64 = BASE64.encode(sasl_payload.as_bytes());
            let auth_cmd = format!("AUTH XOAUTH2 {}\r\n", b64);
            write_half
                .write_all(auth_cmd.as_bytes())
                .await
                .map_err(|e| format!("POP3 XOAUTH2 write error: {}", e))?;
            write_half
                .flush()
                .await
                .map_err(|e| format!("POP3 XOAUTH2 flush error: {}", e))?;

            let mut auth_resp = String::new();
            reader
                .read_line(&mut auth_resp)
                .await
                .map_err(|e| format!("Failed reading POP3 XOAUTH2 response: {}", e))?;
            let trimmed_resp = auth_resp.trim();

            if trimmed_resp.starts_with("+OK") {
                return Ok((reader, write_half));
            }

            if trimmed_resp.starts_with('+') {
                // Server sent a SASL challenge (either waiting for payload or base64 JSON error).
                let _ = write_half.write_all(b"\r\n").await;
                let _ = write_half.flush().await;
                let mut final_resp = String::new();
                let _ = reader.read_line(&mut final_resp).await;
                let detail = crate::security::redact_secret_and_sensitive_text(
                    if final_resp.trim().is_empty() {
                        trimmed_resp
                    } else {
                        final_resp.trim()
                    },
                    &[&config.password],
                );
                return Err(format!(
                    "POP3 XOAUTH2 authentication rejected for {}: {}",
                    username, detail
                ));
            }

            let safe_resp = crate::security::redact_secret_and_sensitive_text(
                trimmed_resp,
                &[&config.password],
            );
            let lower_resp = trimmed_resp.to_ascii_lowercase();
            if lower_resp.contains("unsupported")
                || lower_resp.contains("unknown")
                || lower_resp.contains("unrecognized")
                || lower_resp.contains("not implemented")
                || lower_resp.contains("mechanism")
            {
                return Err(format!(
                    "POP3 unsupported authentication mechanism for {}: {}",
                    config.host, safe_resp
                ));
            }
            return Err(format!(
                "POP3 XOAUTH2 authentication failed for {}: {}",
                username, safe_resp
            ));
        }

        let user_cmd = format!("USER {}\r\n", username);
        write_half
            .write_all(user_cmd.as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        write_half.flush().await.map_err(|e| e.to_string())?;

        let mut user_resp = String::new();
        reader
            .read_line(&mut user_resp)
            .await
            .map_err(|e| e.to_string())?;
        if !user_resp.starts_with("+OK") {
            let safe_resp = crate::security::redact_secret_and_sensitive_text(
                user_resp.trim(),
                &[&config.password],
            );
            return Err(format!(
                "POP3 username rejected for {}: {}",
                username, safe_resp
            ));
        }

        let pass_cmd = format!("PASS {}\r\n", config.password);
        write_half
            .write_all(pass_cmd.as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        write_half.flush().await.map_err(|e| e.to_string())?;

        let mut pass_resp = String::new();
        reader
            .read_line(&mut pass_resp)
            .await
            .map_err(|e| e.to_string())?;
        if !pass_resp.starts_with("+OK") {
            let safe_resp = crate::security::redact_secret_and_sensitive_text(
                pass_resp.trim(),
                &[&config.password],
            );
            return Err(format!(
                "POP3 password rejected for {}: {}",
                username, safe_resp
            ));
        }

        Ok((reader, write_half))
    }

    async fn fetch_uidl_list(
        reader: &mut Pop3Reader,
        writer: &mut Pop3Writer,
    ) -> Result<Vec<(u32, String)>, String> {
        writer
            .write_all(b"UIDL\r\n")
            .await
            .map_err(|e| e.to_string())?;
        writer.flush().await.map_err(|e| e.to_string())?;

        let mut uidl_header = String::new();
        reader
            .read_line(&mut uidl_header)
            .await
            .map_err(|e| e.to_string())?;
        if !uidl_header.starts_with("+OK") {
            return Err(format!("POP3 UIDL command failed: {}", uidl_header.trim()));
        }

        let mut server_messages: Vec<(u32, String)> = Vec::new();
        let mut line = String::with_capacity(128);
        loop {
            line.clear();
            let bytes = reader
                .read_line(&mut line)
                .await
                .map_err(|e| e.to_string())?;
            if bytes == 0 {
                break;
            }
            let trimmed = line.trim();
            if trimmed == "." {
                break;
            }
            let mut parts = trimmed.split_whitespace();
            if let (Some(num_str), Some(uidl_str)) = (parts.next(), parts.next()) {
                if let Ok(msg_num) = num_str.parse::<u32>() {
                    server_messages.push((msg_num, uidl_str.to_string()));
                }
            }
        }
        Ok(server_messages)
    }

    /// Reads one POP3 multi-line RETR payload using a reusable line buffer.
    /// Returns `Ok(None)` if the server returned `-ERR`, or `Err("SYNC_CANCELLED")` if cancelled mid-stream.
    async fn read_retr_payload(
        reader: &mut Pop3Reader,
        writer: &mut Pop3Writer,
        msg_num: u32,
        header_buf: &mut String,
        line_buf: &mut Vec<u8>,
        cancel_flag: Option<&AtomicBool>,
    ) -> Result<Option<Vec<u8>>, String> {
        let retr_cmd = format!("RETR {}\r\n", msg_num);
        writer
            .write_all(retr_cmd.as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        writer.flush().await.map_err(|e| e.to_string())?;

        header_buf.clear();
        reader
            .read_line(header_buf)
            .await
            .map_err(|e| e.to_string())?;
        if !header_buf.starts_with("+OK") {
            return Ok(None);
        }

        // Parse optional octet hint from "+OK 12345 octets" to pre-size allocation accurately.
        let hinted_cap = header_buf
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse::<usize>().ok())
            .map(|n| n.min(8 * 1024 * 1024))
            .unwrap_or(4096);
        let mut raw_bytes = Vec::with_capacity(hinted_cap);
        let mut bytes_since_cancel_check: usize = 0;

        loop {
            line_buf.clear();
            let n = reader
                .read_until(b'\n', line_buf)
                .await
                .map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            if line_buf == b".\r\n" || line_buf == b".\n" {
                break;
            }
            if line_buf.starts_with(b"..") {
                raw_bytes.extend_from_slice(&line_buf[1..]);
            } else {
                raw_bytes.extend_from_slice(line_buf);
            }
            bytes_since_cancel_check += n;
            if bytes_since_cancel_check >= 256 * 1024 {
                bytes_since_cancel_check = 0;
                if let Some(flag) = cancel_flag {
                    if flag.load(Ordering::Relaxed) {
                        return Err("SYNC_CANCELLED".to_string());
                    }
                }
            }
        }

        Ok(Some(raw_bytes))
    }

    /// Fetches UIDLs from the server, compares against known_uidls, and downloads messages
    /// (pass `batch_limit == 0` to fetch all eligible messages; positive `batch_limit` caps the run).
    pub async fn sync_messages(
        account_id: &str,
        folder_id: &str,
        known_uidls: &[String],
        config: &Pop3SessionConfig,
        batch_limit: u32,
    ) -> Result<Vec<MessageRecord>, String> {
        Self::sync_messages_to_dir(
            account_id,
            folder_id,
            known_uidls,
            config,
            batch_limit,
            None,
        )
        .await
    }

    pub async fn sync_messages_to_dir(
        account_id: &str,
        folder_id: &str,
        known_uidls: &[String],
        config: &Pop3SessionConfig,
        batch_limit: u32,
        attachments_dir: Option<&Path>,
    ) -> Result<Vec<MessageRecord>, String> {
        let (mut reader, mut writer) = Self::connect_and_login(config, None).await?;
        let server_messages = Self::fetch_uidl_list(&mut reader, &mut writer).await?;

        let known_set: HashSet<&str> = known_uidls.iter().map(|s| s.as_str()).collect();
        let new_messages: Vec<(u32, String)> = server_messages
            .into_iter()
            .filter(|(_, uidl)| !known_set.contains(uidl.as_str()))
            .collect();

        let fetch_count = if batch_limit == 0 {
            new_messages.len()
        } else {
            new_messages.len().min(batch_limit as usize)
        };

        let mut fetched_records = Vec::with_capacity(fetch_count);
        let mut header_buf = String::with_capacity(128);
        let mut line_buf = Vec::with_capacity(4096);

        for (msg_num, uidl) in new_messages.into_iter().take(fetch_count) {
            let Some(raw_bytes) = Self::read_retr_payload(
                &mut reader,
                &mut writer,
                msg_num,
                &mut header_buf,
                &mut line_buf,
                None,
            )
            .await?
            else {
                continue;
            };

            let msg_size = raw_bytes.len() as u64;
            let msg_id = format!("pop_{}_{}", account_id, uidl);
            let parsed = parse_mime_bytes_with_dir(&raw_bytes, &msg_id, attachments_dir);
            let timestamp = parsed
                .date_millis
                .unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
            let has_attachments = !parsed.attachments.is_empty();

            fetched_records.push(MessageRecord {
                id: msg_id,
                account_id: account_id.to_string(),
                folder_id: folder_id.to_string(),
                server_uid: msg_num,
                server_uidl: Some(uidl),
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
                is_read: false,
                is_starred: false,
                is_important: false,
                is_draft: false,
                has_attachments,
                size_bytes: msg_size,
                attachments: parsed.attachments,
                tag_ids: Vec::new(),
            });
        }

        let _ = writer.write_all(b"QUIT\r\n").await;
        let _ = writer.flush().await;

        Ok(fetched_records)
    }

    /// Streams ALL eligible POP3 messages (or up to `options.max_messages` if > 0) on a single
    /// RFC-safe sequential POP3 session, overlapping socket reads with bounded background MIME parsing,
    /// attachment disk persistence, and batched SQLite commits so memory stays bounded and interrupted syncs resume cleanly.
    pub async fn sync_messages_streaming(
        account_id: &str,
        folder_id: &str,
        known_uidls: &[String],
        config: &Pop3SessionConfig,
        attachments_dir: Option<PathBuf>,
        db: Arc<MailDatabase>,
        telemetry: Option<SyncTelemetryTracker>,
    ) -> Result<Pop3SyncSummary, String> {
        Self::sync_messages_streaming_with_options(
            account_id,
            folder_id,
            known_uidls,
            config,
            attachments_dir,
            db,
            telemetry,
            Pop3SyncOptions::default(),
        )
        .await
    }

    pub async fn sync_messages_streaming_with_options(
        account_id: &str,
        folder_id: &str,
        known_uidls: &[String],
        config: &Pop3SessionConfig,
        attachments_dir: Option<PathBuf>,
        db: Arc<MailDatabase>,
        telemetry: Option<SyncTelemetryTracker>,
        options: Pop3SyncOptions,
    ) -> Result<Pop3SyncSummary, String> {
        let cancel_flag = telemetry.as_ref().map(|t| t.cancel_token());
        let is_cancelled = || {
            cancel_flag
                .as_ref()
                .map(|f| f.load(Ordering::Relaxed))
                .unwrap_or(false)
        };

        let (mut reader, mut writer) = Self::connect_and_login(config, telemetry.as_ref()).await?;

        if is_cancelled() {
            let _ = writer.write_all(b"QUIT\r\n").await;
            let _ = writer.flush().await;
            return Ok(Pop3SyncSummary {
                messages_discovered: 0,
                messages_downloaded: 0,
                messages_updated: 0,
                failed_messages: 0,
                errors: Vec::new(),
                hit_limit: false,
                cancelled: true,
            });
        }

        if let Some(ref t) = telemetry {
            t.set_phase(
                SyncPhase::DiscoveringMessages,
                format!("Discovering messages on {}...", config.host),
            );
        }

        let server_messages = Self::fetch_uidl_list(&mut reader, &mut writer).await?;
        let known_set: HashSet<&str> = known_uidls.iter().map(|s| s.as_str()).collect();
        let all_new_messages: Vec<(u32, String)> = server_messages
            .into_iter()
            .filter(|(_, uidl)| !known_set.contains(uidl.as_str()))
            .collect();

        let total_discovered = all_new_messages.len() as u32;
        if let Some(ref t) = telemetry {
            t.set_discovered_messages(total_discovered);
        }

        let hit_limit =
            options.max_messages > 0 && all_new_messages.len() > options.max_messages as usize;
        let new_messages: Vec<(u32, String)> = if options.max_messages > 0 {
            all_new_messages
                .into_iter()
                .take(options.max_messages as usize)
                .collect()
        } else {
            all_new_messages
        };

        if new_messages.is_empty() || is_cancelled() {
            let cancelled = is_cancelled();
            let _ = writer.write_all(b"QUIT\r\n").await;
            let _ = writer.flush().await;
            return Ok(Pop3SyncSummary {
                messages_discovered: total_discovered,
                messages_downloaded: 0,
                messages_updated: 0,
                failed_messages: 0,
                errors: Vec::new(),
                hit_limit,
                cancelled,
            });
        }

        if let Some(ref t) = telemetry {
            t.set_phase(
                SyncPhase::DownloadingMessages,
                format!("Connected to {}:{} (POP3)", config.host, config.port),
            );
        }

        let db_batch_count = options.effective_db_batch_count();
        let queue_depth = options.effective_queue_depth();
        // Bounded channel overlaps socket RETR with MIME parse + DB batch writes while bounding RAM.
        let (tx, mut rx) = tokio::sync::mpsc::channel::<(u32, String, Vec<u8>)>(queue_depth);
        let acc_id_owned = account_id.to_string();
        let fld_id_owned = folder_id.to_string();
        let db_worker = db.clone();
        let telemetry_worker = telemetry.clone();

        let worker_handle =
            tokio::task::spawn_blocking(move || -> Result<(u32, u32, Vec<u32>), String> {
                let mut batch: Vec<MessageRecord> = Vec::with_capacity(db_batch_count);
                let mut batch_cids: Vec<(String, String)> = Vec::new();
                let mut batch_msg_nums: Vec<u32> = Vec::with_capacity(db_batch_count);
                let mut saved_msg_nums: Vec<u32> = Vec::new();
                let mut batch_text_bytes: usize = 0;
                let mut total_inserted: u32 = 0;
                let mut total_updated: u32 = 0;

                while let Some((msg_num, uidl, raw_bytes)) = rx.blocking_recv() {
                    let raw_len = raw_bytes.len() as u64;
                    let msg_id = format!("pop_{}_{}", acc_id_owned, uidl);

                    let parsed =
                        parse_mime_bytes_with_dir(&raw_bytes, &msg_id, attachments_dir.as_deref());
                    batch_cids.extend(parsed.cid_attachments);
                    drop(raw_bytes);

                    let timestamp = parsed
                        .date_millis
                        .unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
                    if let Some(ref t) = telemetry_worker {
                        t.set_latest_message_timestamp(timestamp);
                    }
                    let has_attachments = !parsed.attachments.is_empty();
                    let body_len = parsed.body_text.len()
                        + parsed.body_html.as_ref().map(|h| h.len()).unwrap_or(0);

                    batch.push(MessageRecord {
                        id: msg_id,
                        account_id: acc_id_owned.clone(),
                        folder_id: fld_id_owned.clone(),
                        server_uid: msg_num,
                        server_uidl: Some(uidl),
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
                        is_read: false,
                        is_starred: false,
                        is_important: false,
                        is_draft: false,
                        has_attachments,
                        size_bytes: raw_len,
                        attachments: parsed.attachments,
                        tag_ids: Vec::new(),
                    });
                    batch_msg_nums.push(msg_num);
                    batch_text_bytes += body_len;

                    if let Some(ref t) = telemetry_worker {
                        t.increment_downloaded(1);
                    }

                    if batch.len() >= db_batch_count
                        || batch_text_bytes >= POP3_DB_BATCH_TEXT_BYTES
                        || raw_len >= POP3_LARGE_MSG_FLUSH_BYTES as u64
                    {
                        let (ins, upd) = db_worker
                            .save_messages_batch(&batch)
                            .map_err(|e| format!("Failed to save POP3 batch: {}", e))?;
                        for (att_id, cid) in batch_cids.drain(..) {
                            let _ = db_worker.set_attachment_cid_and_hash(
                                &att_id,
                                Some(&cid),
                                true,
                                None,
                            );
                        }
                        if ins > 0 {
                            let _ = crate::storage::rules::apply_rules_to_messages(
                                &db_worker, &batch, true,
                            );
                        }
                        total_inserted += ins;
                        total_updated += upd;
                        saved_msg_nums.extend_from_slice(&batch_msg_nums);
                        batch.clear();
                        batch_msg_nums.clear();
                        batch_text_bytes = 0;
                    }
                }

                if !batch.is_empty() {
                    if let Some(ref t) = telemetry_worker {
                        t.set_phase(SyncPhase::SavingToDatabase, "Saving batch to SQLite...");
                    }
                    let (ins, upd) = db_worker
                        .save_messages_batch(&batch)
                        .map_err(|e| format!("Failed to save final POP3 batch: {}", e))?;
                    for (att_id, cid) in batch_cids.drain(..) {
                        let _ =
                            db_worker.set_attachment_cid_and_hash(&att_id, Some(&cid), true, None);
                    }
                    if ins > 0 {
                        let _ = crate::storage::rules::apply_rules_to_messages(
                            &db_worker, &batch, true,
                        );
                    }
                    total_inserted += ins;
                    total_updated += upd;
                    saved_msg_nums.extend_from_slice(&batch_msg_nums);
                }

                Ok((total_inserted, total_updated, saved_msg_nums))
            });

        let mut header_buf = String::with_capacity(128);
        let mut line_buf = Vec::with_capacity(4096);
        let mut network_error: Option<String> = None;
        let mut was_cancelled = false;
        let mut failed_messages: u32 = 0;
        let mut errors = Vec::new();

        for (msg_num, uidl) in new_messages {
            if is_cancelled() {
                was_cancelled = true;
                break;
            }

            let max_attempts: u32 = if options.retry_failed { 2 } else { 1 };
            let mut attempt: u32 = 0;
            let mut fetched: Option<Vec<u8>> = None;
            let mut last_err: Option<String> = None;

            while attempt < max_attempts {
                attempt += 1;
                match Self::read_retr_payload(
                    &mut reader,
                    &mut writer,
                    msg_num,
                    &mut header_buf,
                    &mut line_buf,
                    cancel_flag.as_deref(),
                )
                .await
                {
                    Ok(Some(raw_bytes)) => {
                        fetched = Some(raw_bytes);
                        last_err = None;
                        break;
                    }
                    Ok(None) => {
                        // Server returned -ERR for this message; back off briefly before retry
                        last_err = Some("-ERR".to_string());
                        if attempt < max_attempts {
                            tokio::time::sleep(options.retry_delay(attempt.saturating_sub(1)))
                                .await;
                        }
                    }
                    Err(err) if err == "SYNC_CANCELLED" => {
                        was_cancelled = true;
                        break;
                    }
                    Err(err) => {
                        network_error = Some(err);
                        break;
                    }
                }
            }

            if was_cancelled || network_error.is_some() {
                break;
            }

            if let Some(raw_bytes) = fetched {
                if tx.send((msg_num, uidl, raw_bytes)).await.is_err() {
                    break;
                }
            } else if last_err.is_some() {
                failed_messages += 1;
                errors.push(format!(
                    "POP3 message {} (UIDL {}) failed to download: {}",
                    msg_num,
                    uidl,
                    last_err.as_deref().unwrap_or("server rejected the message")
                ));
                if let Some(ref t) = telemetry {
                    t.increment_failed(1);
                }
            }
        }

        drop(tx);
        let worker_res = worker_handle
            .await
            .map_err(|e| format!("POP3 parser worker panicked: {}", e))?;

        let (inserted, updated, saved_msg_nums) = worker_res?;

        // Only send DELE after messages are confirmed saved in SQLite
        if (options.delete_after_download || !config.leave_on_server)
            && network_error.is_none()
            && !saved_msg_nums.is_empty()
        {
            for msg_num in saved_msg_nums {
                let dele_cmd = format!("DELE {}\r\n", msg_num);
                if writer.write_all(dele_cmd.as_bytes()).await.is_err() {
                    break;
                }
                let _ = writer.flush().await;
                let mut dele_resp = String::new();
                if reader.read_line(&mut dele_resp).await.is_err() {
                    break;
                }
            }
        }

        let _ = writer.write_all(b"QUIT\r\n").await;
        let _ = writer.flush().await;

        if let Some(err) = network_error {
            return Err(err);
        }

        Ok(Pop3SyncSummary {
            messages_discovered: total_discovered,
            messages_downloaded: inserted,
            messages_updated: updated,
            failed_messages,
            errors,
            hit_limit,
            cancelled: was_cancelled,
        })
    }
}
