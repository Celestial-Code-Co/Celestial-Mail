use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use tokio::io::{
    AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, ReadBuf, ReadHalf, WriteHalf,
};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, Mutex as AsyncMutex, OwnedSemaphorePermit, Semaphore};
use tokio_native_tls::TlsStream;

use crate::account_engine::tls::build_tls_connector;
use crate::protocols::{
    is_loopback_test_endpoint, parse_mime_bytes_with_options, validate_endpoint,
};
use crate::storage::db::MailDatabase;
use crate::storage::models::MessageRecord;
use crate::storage::rules::categorize_message_deterministic;
use crate::synchronization::telemetry::{MeteredStream, SyncPhase, SyncTelemetryTracker};

const POP3_BUF_CAPACITY: usize = 256 * 1024;
const POP3_DEFAULT_DB_BATCH_COUNT: usize = 100;
const POP3_FIRST_FLUSH_COUNT: usize = 25;
const POP3_DB_BATCH_FLUSH_INTERVAL: Duration = Duration::from_millis(250);
const POP3_DEFAULT_QUEUE_DEPTH: usize = 16;
const POP3_DB_BATCH_TEXT_BYTES: usize = 4 * 1024 * 1024;
const POP3_LARGE_MSG_FLUSH_BYTES: usize = 2 * 1024 * 1024;
const POP3_BUDGET_UNIT_BYTES: usize = 4096;
const POP3_RAW_BUDGET_BYTES: usize = 16 * 1024 * 1024;
const POP3_PARSED_BUDGET_BYTES: usize = 16 * 1024 * 1024;
const POP3_MAX_RAW_PREALLOC: usize = 8 * 1024 * 1024;
const POP3_MAX_INFLIGHT_PIPELINE_BYTES: u64 = 8 * 1024 * 1024;
const POP3_UNKNOWN_MSG_SIZE_ESTIMATE: u64 = 64 * 1024;
const POP3_DEFAULT_MAX_PIPELINE_DEPTH: usize = 16;
const POP3_MAX_PARALLEL_CONNECTIONS: usize = 4;
const POP3_MIN_PARALLEL_MESSAGES: usize = 16;
const POP3_DELE_PIPELINE_CHUNK: usize = 32;

#[derive(Debug, Clone)]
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
    pub max_concurrency: usize,
    pub enable_pipelining: bool,
    pub max_pipeline_depth: usize,
    pub allow_parallel_connections: bool,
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
            max_concurrency: 2,
            enable_pipelining: true,
            max_pipeline_depth: POP3_DEFAULT_MAX_PIPELINE_DEPTH,
            allow_parallel_connections: true,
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
            self.queue_depth.clamp(4, 64)
        }
    }

    pub fn effective_max_concurrency(&self) -> usize {
        if self.max_concurrency == 0 {
            1
        } else {
            self.max_concurrency.clamp(1, POP3_MAX_PARALLEL_CONNECTIONS)
        }
    }

    pub fn effective_max_pipeline_depth(&self) -> usize {
        if self.max_pipeline_depth == 0 {
            POP3_DEFAULT_MAX_PIPELINE_DEPTH
        } else {
            self.max_pipeline_depth.clamp(1, 32)
        }
    }

    pub fn retry_delay(&self, attempt: u32) -> Duration {
        let base = if self.retry_delay_ms == 0 {
            250
        } else {
            self.retry_delay_ms.clamp(100, 60_000)
        };
        if !self.exponential_backoff {
            return Duration::from_millis(base);
        }
        let mult = 1u64.checked_shl(attempt.min(6)).unwrap_or(64);
        Duration::from_millis(base.saturating_mul(mult).min(60_000))
    }
}

#[derive(Debug, Clone, Default)]
struct Pop3Capabilities {
    supported: bool,
    pipelining: bool,
    uidl: bool,
    top: bool,
    resp_codes: bool,
    login_delay_secs: u64,
    expire_days: Option<u32>,
    sasl_mechanisms: Vec<String>,
}

impl Pop3Capabilities {
    fn from_lines(lines: &[String]) -> Self {
        let mut caps = Self {
            supported: true,
            ..Default::default()
        };
        for raw in lines {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let mut parts = trimmed.split_whitespace();
            let Some(name) = parts.next() else {
                continue;
            };
            let upper = name.to_ascii_uppercase();
            match upper.as_str() {
                "PIPELINING" => caps.pipelining = true,
                "UIDL" => caps.uidl = true,
                "TOP" => caps.top = true,
                "RESP-CODES" => caps.resp_codes = true,
                "LOGIN-DELAY" => {
                    if let Some(secs_str) = parts.next() {
                        caps.login_delay_secs = secs_str.parse::<u64>().unwrap_or(0);
                    }
                }
                "EXPIRE" => {
                    if let Some(exp_str) = parts.next() {
                        caps.expire_days = exp_str.parse::<u32>().ok();
                    }
                }
                "SASL" => {
                    for mech in parts {
                        caps.sasl_mechanisms.push(mech.to_ascii_uppercase());
                    }
                }
                _ => {}
            }
        }
        caps
    }
}

#[derive(Debug, Clone)]
struct PendingPop3Msg {
    msg_num: u32,
    uidl: String,
    hinted_size: Option<u64>,
    attempts: u32,
}

struct InFlightRetr {
    item: PendingPop3Msg,
    reserved_bytes: u64,
}

struct RawPop3Message {
    msg_num: u32,
    uidl: String,
    bytes: Vec<u8>,
    _permit: Option<OwnedSemaphorePermit>,
}

struct ParsedPop3Message {
    record: MessageRecord,
    cid_attachments: Vec<(String, String)>,
    auto_category: Option<(String, String)>,
    raw_len: u64,
    body_len: usize,
    _permit: Option<OwnedSemaphorePermit>,
}

/// Adapts POP3 pipeline window depth to live server response times and temporary error signals.
struct AdaptivePop3Controller {
    window: usize,
    max_window: usize,
    baseline_rtt_ms: u64,
    ewma_duration_ms: f64,
    consecutive_ok: u32,
}

impl AdaptivePop3Controller {
    fn new(max_window: usize, initial_rtt_ms: u64) -> Self {
        let clamped_max = max_window.max(1);
        let initial_window = 4.min(clamped_max);
        let baseline = initial_rtt_ms.max(1);
        Self {
            window: initial_window,
            max_window: clamped_max,
            baseline_rtt_ms: baseline,
            ewma_duration_ms: baseline as f64,
            consecutive_ok: 0,
        }
    }

    fn on_success(
        &mut self,
        header_wait_ms: u64,
        total_ms: u64,
        raw_bytes: u64,
        pipelined_hit: bool,
    ) {
        let sample = total_ms.max(1) as f64;
        self.ewma_duration_ms = self.ewma_duration_ms * 0.75 + sample * 0.25;
        if !pipelined_hit && header_wait_ms > 0 {
            let bl = self.baseline_rtt_ms as f64;
            self.baseline_rtt_ms = ((bl * 0.8 + header_wait_ms as f64 * 0.2).round() as u64).max(1);
        }

        let spike_threshold_ms = self.baseline_rtt_ms.saturating_mul(6).max(5_000);
        if total_ms > spike_threshold_ms && raw_bytes < 512 * 1024 {
            self.window = ((self.window * 3) / 4).max(1);
            self.consecutive_ok = 0;
            return;
        }

        self.consecutive_ok = self.consecutive_ok.saturating_add(1);
        if self.consecutive_ok >= 2 && self.window < self.max_window {
            self.window = (self.window + 1).min(self.max_window);
            self.consecutive_ok = 0;
        }
    }

    fn on_temp_error(&mut self) {
        self.window = (self.window / 2).max(1);
        self.consecutive_ok = 0;
    }

    fn on_disconnect(&mut self) {
        self.window = (self.window / 2).max(1).min(2);
        self.consecutive_ok = 0;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LineState {
    LineStart,
    Normal,
    SawDot,
    SawDotCr,
}

fn budget_units(bytes: usize, max_bytes: usize) -> u32 {
    let max_units = (max_bytes / POP3_BUDGET_UNIT_BYTES).max(1);
    let raw_units = bytes.saturating_add(POP3_BUDGET_UNIT_BYTES - 1) / POP3_BUDGET_UNIT_BYTES;
    raw_units.clamp(1, max_units) as u32
}

async fn acquire_budget_cancellable(
    sem: &Arc<Semaphore>,
    units: u32,
) -> Option<OwnedSemaphorePermit> {
    sem.clone().acquire_many_owned(units).await.ok()
}

fn is_temp_pop3_error(err_line: &str) -> bool {
    let upper = err_line.to_ascii_uppercase();
    upper.contains("TEMP") || upper.contains("TRY AGAIN") || upper.contains("BUSY")
}

fn is_lock_or_limit_pop3_error(err_line: &str) -> bool {
    let upper = err_line.to_ascii_uppercase();
    upper.contains("IN-USE")
        || upper.contains("LOCK")
        || upper.contains("TOO MANY")
        || upper.contains("LIMIT")
        || upper.contains("SIMULTANEOUS")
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
    /// Connects to a POP3 server with verified TLS encryption (or plain TCP when ssl=false) and verifies authentication.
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
        let tcp_stream = tokio::time::timeout(Duration::from_secs(20), TcpStream::connect(&addr))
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
                Duration::from_secs(20),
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
                Duration::from_secs(15),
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
                Duration::from_secs(15),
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
                Duration::from_secs(20),
                tokio_tls.connect(&config.host, raw_tcp),
            )
            .await
            .map_err(|_| format!("POP3 STLS TLS handshake timed out for {}", config.host))?
            .map_err(|e| format!("POP3 STLS TLS handshake failed for {}: {}", config.host, e))?;
            (Pop3Stream::Tls(tls_stream), true)
        } else {
            if !is_loopback_test_endpoint(&config.host, config.port) {
                return Err(format!(
                    "POP3 plaintext connections without SSL/TLS or STARTTLS are only permitted on localhost/loopback test ports (blocked {}:{}).",
                    config.host, config.port
                ));
            }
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

            let (pre_caps, _) = Self::fetch_capabilities(&mut reader, &mut write_half).await;
            if pre_caps.supported
                && !pre_caps.sasl_mechanisms.is_empty()
                && !pre_caps.sasl_mechanisms.iter().any(|m| m == "XOAUTH2")
            {
                return Err(format!(
                    "POP3 unsupported authentication mechanism: {} does not advertise XOAUTH2 (SASL {})",
                    config.host,
                    pre_caps.sasl_mechanisms.join(" ")
                ));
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

    /// Queries RFC 2449 `CAPA` capabilities and measures command RTT.
    async fn fetch_capabilities(
        reader: &mut Pop3Reader,
        writer: &mut Pop3Writer,
    ) -> (Pop3Capabilities, u64) {
        let started = Instant::now();
        if writer.write_all(b"CAPA\r\n").await.is_err() || writer.flush().await.is_err() {
            return (Pop3Capabilities::default(), 0);
        }
        let mut header = String::new();
        match tokio::time::timeout(Duration::from_secs(2), reader.read_line(&mut header)).await {
            Ok(Ok(n)) if n > 0 && header.starts_with("+OK") => {}
            _ => {
                return (
                    Pop3Capabilities::default(),
                    started.elapsed().as_millis() as u64,
                )
            }
        }
        let rtt_ms = started.elapsed().as_millis() as u64;
        let mut lines = Vec::with_capacity(16);
        let mut line = String::with_capacity(64);
        loop {
            line.clear();
            match tokio::time::timeout(Duration::from_secs(5), reader.read_line(&mut line)).await {
                Ok(Ok(0)) | Ok(Err(_)) | Err(_) => break,
                Ok(Ok(_)) => {
                    let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
                    if trimmed == "." {
                        break;
                    }
                    lines.push(trimmed.to_string());
                }
            }
        }
        (Pop3Capabilities::from_lines(&lines), rtt_ms)
    }

    async fn read_uidl_response(reader: &mut Pop3Reader) -> Result<Vec<(u32, String)>, String> {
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
                return Err("POP3 UIDL connection closed before terminator".to_string());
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

    async fn read_list_response(reader: &mut Pop3Reader) -> Result<HashMap<u32, u64>, String> {
        let mut list_header = String::new();
        match tokio::time::timeout(Duration::from_secs(5), reader.read_line(&mut list_header)).await
        {
            Ok(Ok(n)) if n > 0 && list_header.starts_with("+OK") => {}
            Ok(Ok(_)) => return Ok(HashMap::new()),
            Ok(Err(e)) => return Err(e.to_string()),
            Err(_) => return Ok(HashMap::new()),
        }

        let mut sizes: HashMap<u32, u64> = HashMap::new();
        let mut line = String::with_capacity(64);
        loop {
            line.clear();
            let bytes =
                match tokio::time::timeout(Duration::from_secs(5), reader.read_line(&mut line))
                    .await
                {
                    Ok(Ok(n)) => n,
                    Ok(Err(e)) => return Err(e.to_string()),
                    Err(_) => break,
                };
            if bytes == 0 {
                return Err("POP3 LIST connection closed before terminator".to_string());
            }
            let trimmed = line.trim();
            if trimmed == "." {
                break;
            }
            let mut parts = trimmed.split_whitespace();
            if let (Some(num_str), Some(size_str)) = (parts.next(), parts.next()) {
                if let (Ok(msg_num), Ok(size)) = (num_str.parse::<u32>(), size_str.parse::<u64>()) {
                    sizes.insert(msg_num, size);
                }
            }
        }
        Ok(sizes)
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
        Self::read_uidl_response(reader).await
    }

    /// Fetches `UIDL` and `LIST` (pipelined in 1 RTT when the server advertises `PIPELINING`,
    /// otherwise strictly sequential). Gracefully tolerates servers rejecting `LIST`.
    async fn fetch_uidl_and_list(
        reader: &mut Pop3Reader,
        writer: &mut Pop3Writer,
        pipelined: bool,
    ) -> Result<(Vec<PendingPop3Msg>, u64), String> {
        let started = Instant::now();
        let (uidls, sizes) = if pipelined {
            writer
                .write_all(b"UIDL\r\nLIST\r\n")
                .await
                .map_err(|e| e.to_string())?;
            writer.flush().await.map_err(|e| e.to_string())?;
            let uidls = Self::read_uidl_response(reader).await?;
            let sizes = Self::read_list_response(reader).await?;
            (uidls, sizes)
        } else {
            let uidls = Self::fetch_uidl_list(reader, writer).await?;
            let sizes =
                if writer.write_all(b"LIST\r\n").await.is_ok() && writer.flush().await.is_ok() {
                    Self::read_list_response(reader).await.unwrap_or_default()
                } else {
                    HashMap::new()
                };
            (uidls, sizes)
        };
        let rtt_ms = started.elapsed().as_millis() as u64;
        let items = uidls
            .into_iter()
            .map(|(msg_num, uidl)| PendingPop3Msg {
                hinted_size: sizes.get(&msg_num).copied(),
                msg_num,
                uidl,
                attempts: 0,
            })
            .collect();
        Ok((items, rtt_ms))
    }

    /// Reads one POP3 multi-line `RETR` response body (after the command has already been sent).
    /// Uses bulk `fill_buf()` scanning + RFC 1939 dot-unstuffing without per-line allocations and
    /// stops on the exact byte after `.\r\n` / `.\n` so pipelined responses remain aligned.
    async fn read_retr_response(
        reader: &mut Pop3Reader,
        hinted_size: Option<u64>,
        header_buf: &mut String,
        cancel_flag: Option<&AtomicBool>,
    ) -> Result<(Option<Vec<u8>>, Option<String>, u64), String> {
        let wait_started = Instant::now();
        header_buf.clear();
        let n_hdr = reader
            .read_line(header_buf)
            .await
            .map_err(|e| e.to_string())?;
        let header_wait_ms = wait_started.elapsed().as_millis() as u64;
        if n_hdr == 0 {
            return Err("POP3 RETR connection closed before response header".to_string());
        }
        if !header_buf.starts_with("+OK") {
            return Ok((None, Some(header_buf.trim().to_string()), header_wait_ms));
        }

        // Pre-allocate from "+OK <n> octets" if present, else from LIST size hint.
        let hdr_octet_hint = header_buf
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse::<u64>().ok());
        let cap = hdr_octet_hint
            .or(hinted_size)
            .map(|n| (n as usize).min(POP3_MAX_RAW_PREALLOC))
            .unwrap_or(8192);
        let mut raw_bytes = Vec::with_capacity(cap);
        let mut state = LineState::LineStart;
        let mut bytes_since_cancel_check: usize = 0;

        loop {
            let chunk = reader.fill_buf().await.map_err(|e| e.to_string())?;
            if chunk.is_empty() {
                return Err("POP3 RETR connection closed before message terminator".to_string());
            }

            let mut idx = 0usize;
            let len = chunk.len();
            let mut terminated = false;

            while idx < len {
                match state {
                    LineState::LineStart => {
                        if chunk[idx] == b'.' {
                            state = LineState::SawDot;
                            idx += 1;
                        } else {
                            state = LineState::Normal;
                        }
                    }
                    LineState::SawDot => {
                        let b = chunk[idx];
                        if b == b'\r' {
                            state = LineState::SawDotCr;
                            idx += 1;
                        } else if b == b'\n' {
                            idx += 1;
                            terminated = true;
                            break;
                        } else if b == b'.' {
                            // RFC 1939 dot-unstuffing: leading ".." becomes single "."
                            raw_bytes.push(b'.');
                            idx += 1;
                            state = LineState::Normal;
                        } else {
                            raw_bytes.push(b'.');
                            state = LineState::Normal;
                        }
                    }
                    LineState::SawDotCr => {
                        if chunk[idx] == b'\n' {
                            idx += 1;
                            terminated = true;
                            break;
                        } else {
                            raw_bytes.extend_from_slice(b".\r");
                            state = LineState::Normal;
                        }
                    }
                    LineState::Normal => {
                        if let Some(rel) = chunk[idx..].iter().position(|&b| b == b'\n') {
                            let end = idx + rel + 1;
                            raw_bytes.extend_from_slice(&chunk[idx..end]);
                            idx = end;
                            state = LineState::LineStart;
                        } else {
                            raw_bytes.extend_from_slice(&chunk[idx..]);
                            idx = len;
                        }
                    }
                }
            }

            reader.consume(idx);
            if terminated {
                return Ok((Some(raw_bytes), None, header_wait_ms));
            }

            bytes_since_cancel_check += idx;
            if bytes_since_cancel_check >= 256 * 1024 {
                bytes_since_cancel_check = 0;
                if let Some(flag) = cancel_flag {
                    if flag.load(Ordering::Relaxed) {
                        return Err("SYNC_CANCELLED".to_string());
                    }
                }
            }
        }
    }

    async fn read_retr_payload(
        reader: &mut Pop3Reader,
        writer: &mut Pop3Writer,
        msg_num: u32,
        hinted_size: Option<u64>,
        header_buf: &mut String,
        cancel_flag: Option<&AtomicBool>,
    ) -> Result<(Option<Vec<u8>>, Option<String>, u64), String> {
        let retr_cmd = format!("RETR {}\r\n", msg_num);
        writer
            .write_all(retr_cmd.as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        writer.flush().await.map_err(|e| e.to_string())?;
        Self::read_retr_response(reader, hinted_size, header_buf, cancel_flag).await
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
        let (caps, _) = Self::fetch_capabilities(&mut reader, &mut writer).await;
        let (server_messages, _) =
            Self::fetch_uidl_and_list(&mut reader, &mut writer, caps.pipelining).await?;

        let known_set: HashSet<&str> = known_uidls.iter().map(|s| s.as_str()).collect();
        let new_messages: Vec<PendingPop3Msg> = server_messages
            .into_iter()
            .filter(|item| !known_set.contains(item.uidl.as_str()))
            .collect();

        let fetch_count = if batch_limit == 0 {
            new_messages.len()
        } else {
            new_messages.len().min(batch_limit as usize)
        };

        let mut fetched_records = Vec::with_capacity(fetch_count);
        let mut header_buf = String::with_capacity(128);

        for item in new_messages.into_iter().take(fetch_count) {
            let (Some(raw_bytes), _, _) = Self::read_retr_payload(
                &mut reader,
                &mut writer,
                item.msg_num,
                item.hinted_size,
                &mut header_buf,
                None,
            )
            .await?
            else {
                continue;
            };

            let msg_size = raw_bytes.len() as u64;
            let msg_id = format!("pop_{}_{}", account_id, item.uidl);
            let parsed = parse_mime_bytes_with_options(&raw_bytes, &msg_id, attachments_dir, false);
            let timestamp = parsed
                .date_millis
                .unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
            let has_attachments = !parsed.attachments.is_empty();

            fetched_records.push(MessageRecord {
                id: msg_id,
                account_id: account_id.to_string(),
                folder_id: folder_id.to_string(),
                server_uid: item.msg_num,
                server_uidl: Some(item.uidl),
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

    /// Streams ALL eligible POP3 messages (or up to `options.max_messages` if > 0) using a
    /// decoupled 3-stage bounded pipeline (network -> parallel MIME parse/attachments -> batched SQLite writer):
    /// - Uses RFC 2449 sliding-window `PIPELINING` when explicitly advertised in `CAPA`.
    /// - Uses capability-gated parallel POP3 connections when `CAPA` succeeds without `PIPELINING`
    ///   and with `LOGIN-DELAY 0` (safe read-only mode, automatically falling back on rejection).
    /// - Falls back strictly to RFC 1939 sequential `RETR` on all legacy/locking servers.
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

        let (caps, capa_rtt_ms) = Self::fetch_capabilities(&mut reader, &mut writer).await;
        let use_pipelining = caps.pipelining && options.enable_pipelining;
        let (server_messages, list_rtt_ms) = if !caps.supported && capa_rtt_ms >= 1_900 {
            // Server ignored CAPA silently instead of returning -ERR; skip LIST to avoid another timeout.
            let started = Instant::now();
            let uidls = Self::fetch_uidl_list(&mut reader, &mut writer).await?;
            let items = uidls
                .into_iter()
                .map(|(msg_num, uidl)| PendingPop3Msg {
                    hinted_size: None,
                    msg_num,
                    uidl,
                    attempts: 0,
                })
                .collect();
            (items, started.elapsed().as_millis() as u64)
        } else {
            Self::fetch_uidl_and_list(&mut reader, &mut writer, use_pipelining).await?
        };
        let handshake_rtt_ms = capa_rtt_ms.max(list_rtt_ms);
        if handshake_rtt_ms > 0 {
            if let Some(ref t) = telemetry {
                t.set_mail_latency_ms(handshake_rtt_ms);
            }
        }

        let known_set: HashSet<&str> = known_uidls.iter().map(|s| s.as_str()).collect();
        let all_new_messages: Vec<PendingPop3Msg> = server_messages
            .into_iter()
            .filter(|item| !known_set.contains(item.uidl.as_str()))
            .collect();

        let total_discovered = all_new_messages.len() as u32;
        if let Some(ref t) = telemetry {
            t.set_discovered_messages(total_discovered);
        }

        let hit_limit =
            options.max_messages > 0 && all_new_messages.len() > options.max_messages as usize;
        let new_messages: Vec<PendingPop3Msg> = if options.max_messages > 0 {
            all_new_messages
                .into_iter()
                .take(options.max_messages as usize)
                .collect()
        } else {
            all_new_messages
        };

        if let Some(ref t) = telemetry {
            let estimated_bytes: u64 = new_messages.iter().filter_map(|m| m.hinted_size).sum();
            if estimated_bytes > 0 {
                t.add_estimated_total_bytes(estimated_bytes);
            }
        }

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

        let db_batch_count = options.effective_db_batch_count();
        let raw_queue_depth = options.effective_queue_depth().max(16);
        let parsed_queue_depth = (db_batch_count * 2).clamp(32, 256);
        let max_concurrency = options.effective_max_concurrency();
        let has_rules = db.has_enabled_mail_rules().unwrap_or(false);
        let has_workflows = db.has_enabled_workflows().unwrap_or(false);
        let need_rule_pass = has_rules || has_workflows;

        if let Some(ref t) = telemetry {
            let mode_label = if use_pipelining {
                "POP3 PIPELINING"
            } else {
                "POP3"
            };
            t.set_phase(
                SyncPhase::DownloadingMessages,
                format!(
                    "Connected to {}:{} ({})",
                    config.host, config.port, mode_label
                ),
            );
        }

        // Byte-budget semaphores keep RAM strictly bounded regardless of attachment sizes.
        let raw_budget = Arc::new(Semaphore::new(
            POP3_RAW_BUDGET_BYTES / POP3_BUDGET_UNIT_BYTES,
        ));
        let parsed_budget = Arc::new(Semaphore::new(
            POP3_PARSED_BUDGET_BYTES / POP3_BUDGET_UNIT_BYTES,
        ));

        let (raw_tx, raw_rx) = mpsc::channel::<RawPop3Message>(raw_queue_depth);
        let (parsed_tx, mut parsed_rx) = mpsc::channel::<ParsedPop3Message>(parsed_queue_depth);

        // Stage 3: Dedicated SQLite batch writer with smooth 250 ms time-based flushes.
        let db_writer_db = db.clone();
        let db_writer_tel = telemetry.clone();
        let db_writer_handle = tokio::spawn(async move {
            let mut batch: Vec<MessageRecord> = Vec::with_capacity(db_batch_count);
            let mut batch_cids: Vec<(String, String)> = Vec::new();
            let mut batch_cats: Vec<(String, String)> = Vec::new();
            let mut batch_msg_nums: Vec<u32> = Vec::with_capacity(db_batch_count);
            let mut batch_permits: Vec<Option<OwnedSemaphorePermit>> =
                Vec::with_capacity(db_batch_count);
            let mut saved_msg_nums: Vec<u32> = Vec::new();
            let mut batch_text_bytes: usize = 0;
            let mut total_inserted: u32 = 0;
            let mut total_updated: u32 = 0;
            let mut first_flush_done = false;
            let mut channel_closed = false;
            let mut batch_started_at = Instant::now();

            enum WaitEvent {
                Item(ParsedPop3Message),
                Closed,
                Timeout,
            }

            while !channel_closed || !batch.is_empty() {
                let mut should_flush = false;
                if !channel_closed {
                    let event = if batch.is_empty() {
                        match parsed_rx.recv().await {
                            Some(item) => WaitEvent::Item(item),
                            None => WaitEvent::Closed,
                        }
                    } else {
                        let remaining =
                            POP3_DB_BATCH_FLUSH_INTERVAL.saturating_sub(batch_started_at.elapsed());
                        if remaining.is_zero() {
                            WaitEvent::Timeout
                        } else {
                            match tokio::time::timeout(remaining, parsed_rx.recv()).await {
                                Ok(Some(item)) => WaitEvent::Item(item),
                                Ok(None) => WaitEvent::Closed,
                                Err(_) => WaitEvent::Timeout,
                            }
                        }
                    };

                    match event {
                        WaitEvent::Item(item) => {
                            if batch.is_empty() {
                                batch_started_at = Instant::now();
                            }
                            let raw_len = item.raw_len;
                            batch_text_bytes += item.body_len;
                            batch_msg_nums.push(item.record.server_uid);
                            batch_cids.extend(item.cid_attachments);
                            if let Some(cat) = item.auto_category {
                                batch_cats.push(cat);
                            }
                            batch.push(item.record);
                            batch_permits.push(item._permit);

                            let threshold = if first_flush_done {
                                db_batch_count
                            } else {
                                POP3_FIRST_FLUSH_COUNT.min(db_batch_count)
                            };
                            if batch.len() >= threshold
                                || batch_text_bytes >= POP3_DB_BATCH_TEXT_BYTES
                                || raw_len >= POP3_LARGE_MSG_FLUSH_BYTES as u64
                                || batch_started_at.elapsed() >= POP3_DB_BATCH_FLUSH_INTERVAL
                            {
                                should_flush = true;
                            }
                        }
                        WaitEvent::Closed => {
                            channel_closed = true;
                            should_flush = !batch.is_empty();
                        }
                        WaitEvent::Timeout => {
                            should_flush = !batch.is_empty();
                        }
                    }
                } else {
                    should_flush = !batch.is_empty();
                }

                if should_flush && !batch.is_empty() {
                    let commit_batch =
                        std::mem::replace(&mut batch, Vec::with_capacity(db_batch_count));
                    let commit_cids = std::mem::take(&mut batch_cids);
                    let commit_cats = std::mem::take(&mut batch_cats);
                    let commit_nums = std::mem::take(&mut batch_msg_nums);
                    let commit_permits = std::mem::take(&mut batch_permits);
                    batch_text_bytes = 0;

                    let db_c = db_writer_db.clone();
                    let tel_c = db_writer_tel.clone();
                    let (mut rec_batch, mut rec_cids, mut rec_cats, ins, upd) =
                        tokio::task::spawn_blocking(
                            move || -> Result<
                                (
                                    Vec<MessageRecord>,
                                    Vec<(String, String)>,
                                    Vec<(String, String)>,
                                    u32,
                                    u32,
                                ),
                                String,
                            > {
                                let (ins, upd) = db_c
                                    .save_messages_batch_with_meta(
                                        &commit_batch,
                                        &commit_cids,
                                        &commit_cats,
                                    )
                                    .map_err(|e| format!("Failed to save POP3 batch: {}", e))?;
                                if let Some(ref t) = tel_c {
                                    t.increment_downloaded(commit_batch.len() as u32);
                                }
                                if need_rule_pass && ins > 0 {
                                    let _ = crate::storage::rules::apply_rules_to_messages(
                                        &db_c,
                                        &commit_batch,
                                        true,
                                    );
                                }
                                drop(commit_permits);
                                let mut b = commit_batch;
                                b.clear();
                                let mut c = commit_cids;
                                c.clear();
                                let mut k = commit_cats;
                                k.clear();
                                Ok((b, c, k, ins, upd))
                            },
                        )
                        .await
                        .map_err(|e| format!("POP3 DB writer panicked: {}", e))??;

                    if channel_closed {
                        // Nothing more to read; finish immediately.
                        saved_msg_nums.extend_from_slice(&commit_nums);
                        total_inserted += ins;
                        total_updated += upd;
                        break;
                    }
                    // Reuse cleared vector capacities across flushes.
                    std::mem::swap(&mut batch, &mut rec_batch);
                    std::mem::swap(&mut batch_cids, &mut rec_cids);
                    std::mem::swap(&mut batch_cats, &mut rec_cats);
                    saved_msg_nums.extend_from_slice(&commit_nums);
                    total_inserted += ins;
                    total_updated += upd;
                    first_flush_done = true;
                }
            }

            Ok::<(u32, u32, Vec<u32>), String>((total_inserted, total_updated, saved_msg_nums))
        });

        // Stage 2: Parallel MIME parsing & attachment persistence pool (decoupled from socket & SQLite).
        let cpu_cores = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(2);
        let parser_workers = if new_messages.len() <= 2 {
            1
        } else {
            cpu_cores.clamp(2, 4).min(max_concurrency.max(2))
        };
        let shared_raw_rx = Arc::new(AsyncMutex::new(raw_rx));
        let mut parser_handles = Vec::with_capacity(parser_workers);
        for _ in 0..parser_workers {
            let rx_shared = shared_raw_rx.clone();
            let p_tx = parsed_tx.clone();
            let p_budget = parsed_budget.clone();
            let acc_owned = account_id.to_string();
            let fld_owned = folder_id.to_string();
            let att_dir = attachments_dir.clone();
            let tel_p = telemetry.clone();
            let cancel_p = cancel_flag.clone();

            parser_handles.push(tokio::spawn(async move {
                loop {
                    let raw_opt = {
                        let mut guard = rx_shared.lock().await;
                        guard.recv().await
                    };
                    let Some(raw) = raw_opt else {
                        break;
                    };

                    let acc_c = acc_owned.clone();
                    let fld_c = fld_owned.clone();
                    let att_c = att_dir.clone();
                    let tel_c = tel_p.clone();
                    let parsed_res = tokio::task::spawn_blocking(move || {
                        let raw_len = raw.bytes.len() as u64;
                        let msg_id = format!("pop_{}_{}", acc_c, raw.uidl);
                        let parsed = parse_mime_bytes_with_options(
                            &raw.bytes,
                            &msg_id,
                            att_c.as_deref(),
                            false,
                        );
                        // Release raw MIME bytes and raw byte-budget permit immediately after parse.
                        drop(raw.bytes);
                        drop(raw._permit);

                        let timestamp = parsed
                            .date_millis
                            .unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
                        if let Some(ref t) = tel_c {
                            t.set_latest_message_timestamp(timestamp);
                        }
                        let has_attachments = !parsed.attachments.is_empty();
                        let body_len = parsed.body_text.len()
                            + parsed.body_html.as_ref().map(|h| h.len()).unwrap_or(0);

                        let record = MessageRecord {
                            id: msg_id.clone(),
                            account_id: acc_c,
                            folder_id: fld_c,
                            server_uid: raw.msg_num,
                            server_uidl: Some(raw.uidl),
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
                        };

                        let auto_category = if !has_rules {
                            let cat = categorize_message_deterministic(&record, None);
                            if cat != "primary" {
                                Some((msg_id, cat.to_string()))
                            } else {
                                None
                            }
                        } else {
                            None
                        };

                        (
                            record,
                            parsed.cid_attachments,
                            auto_category,
                            raw_len,
                            body_len,
                        )
                    })
                    .await;

                    let Ok((record, cid_attachments, auto_category, raw_len, body_len)) =
                        parsed_res
                    else {
                        break;
                    };

                    let units = budget_units(body_len.max(1024), POP3_PARSED_BUDGET_BYTES);
                    let permit = acquire_budget_cancellable(&p_budget, units).await;
                    let item = ParsedPop3Message {
                        record,
                        cid_attachments,
                        auto_category,
                        raw_len,
                        body_len,
                        _permit: permit,
                    };
                    if p_tx.send(item).await.is_err() {
                        break;
                    }
                    if let Some(ref f) = cancel_p {
                        if f.load(Ordering::Relaxed) && rx_shared.try_lock().is_err() {
                            continue;
                        }
                    }
                }
            }));
        }
        drop(parsed_tx);

        // Stage 1: Network Download Stage
        let speed_limit_active = telemetry
            .as_ref()
            .map(|t| t.get_download_speed_limit() > 0)
            .unwrap_or(false);
        let can_parallel = !use_pipelining
            && caps.supported
            && caps.login_delay_secs == 0
            && options.allow_parallel_connections
            && max_concurrency > 1
            && !options.delete_after_download
            && config.leave_on_server
            && !speed_limit_active
            && new_messages.len() >= POP3_MIN_PARALLEL_MESSAGES;

        let mut network_error: Option<String> = None;
        let mut was_cancelled = false;
        let mut failed_messages: u32 = 0;
        let mut errors: Vec<String> = Vec::new();
        let mut skip_quit_due_to_dirty_pipeline = false;

        if use_pipelining {
            let max_window = options.effective_max_pipeline_depth();
            let mut adaptive = AdaptivePop3Controller::new(max_window, handshake_rtt_ms);
            let mut pending: VecDeque<PendingPop3Msg> = new_messages.into_iter().collect();
            let mut in_flight: VecDeque<InFlightRetr> = VecDeque::with_capacity(max_window);
            let mut in_flight_bytes: u64 = 0;
            let mut header_buf = String::with_capacity(128);
            let mut cmd_buf = Vec::with_capacity(256);
            let mut reconnects_used: u32 = 0;

            while !pending.is_empty() || !in_flight.is_empty() {
                if is_cancelled() {
                    was_cancelled = true;
                    skip_quit_due_to_dirty_pipeline = !in_flight.is_empty();
                    break;
                }

                // Top up the sliding RFC 2449 pipeline window in a single write+flush.
                cmd_buf.clear();
                let mut sent_any = false;
                while let Some(front) = pending.front() {
                    if in_flight.len() >= adaptive.window {
                        break;
                    }
                    let est = front.hinted_size.unwrap_or(POP3_UNKNOWN_MSG_SIZE_ESTIMATE);
                    if !in_flight.is_empty()
                        && in_flight_bytes.saturating_add(est) > POP3_MAX_INFLIGHT_PIPELINE_BYTES
                    {
                        break;
                    }
                    let item = pending.pop_front().unwrap();
                    let cmd = format!("RETR {}\r\n", item.msg_num);
                    cmd_buf.extend_from_slice(cmd.as_bytes());
                    in_flight_bytes = in_flight_bytes.saturating_add(est);
                    in_flight.push_back(InFlightRetr {
                        item,
                        reserved_bytes: est,
                    });
                    sent_any = true;
                }

                if sent_any {
                    let write_res = match writer.write_all(&cmd_buf).await {
                        Ok(()) => writer.flush().await,
                        Err(e) => Err(e),
                    };
                    if let Err(e) = write_res {
                        let err = e.to_string();
                        if !Self::recover_pipelined_connection(
                            &mut reader,
                            &mut writer,
                            &mut pending,
                            &mut in_flight,
                            &mut in_flight_bytes,
                            &mut adaptive,
                            &mut reconnects_used,
                            &options,
                            config,
                            telemetry.as_ref(),
                            &cancel_flag,
                        )
                        .await
                        {
                            network_error = Some(err);
                            skip_quit_due_to_dirty_pipeline = true;
                            break;
                        }
                        continue;
                    }
                }

                let Some(inflight) = in_flight.pop_front() else {
                    break;
                };
                in_flight_bytes = in_flight_bytes.saturating_sub(inflight.reserved_bytes);
                let req_started = Instant::now();
                let had_buffered_data = !reader.buffer().is_empty();

                match Self::read_retr_response(
                    &mut reader,
                    inflight.item.hinted_size,
                    &mut header_buf,
                    cancel_flag.as_deref(),
                )
                .await
                {
                    Ok((Some(raw_bytes), _, header_wait_ms)) => {
                        let measured_ms = req_started.elapsed().as_millis() as u64;
                        if let Some(ref t) = telemetry {
                            t.set_network_request_duration_ms(measured_ms);
                        }
                        adaptive.on_success(
                            header_wait_ms,
                            measured_ms,
                            raw_bytes.len() as u64,
                            had_buffered_data,
                        );
                        let units = budget_units(raw_bytes.len(), POP3_RAW_BUDGET_BYTES);
                        let permit = acquire_budget_cancellable(&raw_budget, units).await;
                        let raw_msg = RawPop3Message {
                            msg_num: inflight.item.msg_num,
                            uidl: inflight.item.uidl,
                            bytes: raw_bytes,
                            _permit: permit,
                        };
                        // Never drop a completely downloaded message on cancel; commit it so resume skips it.
                        if raw_tx.send(raw_msg).await.is_err() {
                            break;
                        }
                    }
                    Ok((None, err_opt, _)) => {
                        // In RFC 2449 pipelining, `-ERR` consumes exactly this RETR response;
                        // remaining in-flight responses stay synchronized in FIFO order.
                        adaptive.on_temp_error();
                        let err_str = err_opt.unwrap_or_else(|| "-ERR".to_string());
                        let max_attempts = if options.retry_failed { 2 } else { 1 };
                        let mut retry_item = inflight.item;
                        retry_item.attempts += 1;
                        if retry_item.attempts < max_attempts && is_temp_pop3_error(&err_str) {
                            if let Some(ref t) = telemetry {
                                t.increment_retried(1);
                            }
                            pending.push_back(retry_item);
                        } else {
                            failed_messages += 1;
                            errors.push(format!(
                                "POP3 message {} (UIDL {}) failed to download: {}",
                                retry_item.msg_num, retry_item.uidl, err_str
                            ));
                            if let Some(ref t) = telemetry {
                                t.increment_failed(1);
                            }
                        }
                    }
                    Err(err) if err == "SYNC_CANCELLED" => {
                        was_cancelled = true;
                        skip_quit_due_to_dirty_pipeline = true;
                        break;
                    }
                    Err(err) => {
                        // Put the interrupted message back at the front before any other in-flight items.
                        in_flight.push_front(inflight);
                        if !Self::recover_pipelined_connection(
                            &mut reader,
                            &mut writer,
                            &mut pending,
                            &mut in_flight,
                            &mut in_flight_bytes,
                            &mut adaptive,
                            &mut reconnects_used,
                            &options,
                            config,
                            telemetry.as_ref(),
                            &cancel_flag,
                        )
                        .await
                        {
                            network_error = Some(err);
                            skip_quit_due_to_dirty_pipeline = true;
                            break;
                        }
                    }
                }
            }
        } else if can_parallel {
            let shared_queue = Arc::new(AsyncMutex::new(
                new_messages.into_iter().collect::<VecDeque<_>>(),
            ));
            let parallel_abort = Arc::new(AtomicBool::new(false));
            let mut helper_handles = Vec::new();
            let extra_workers = max_concurrency.saturating_sub(1);

            for _ in 0..extra_workers {
                let q = shared_queue.clone();
                let abort = parallel_abort.clone();
                let cfg_w = config.clone();
                let tel_w = telemetry.clone();
                let tx_w = raw_tx.clone();
                let budget_w = raw_budget.clone();
                let cancel_w = cancel_flag.clone();
                let opts_w = options.clone();

                helper_handles.push(tokio::spawn(async move {
                    if abort.load(Ordering::Relaxed)
                        || cancel_w.as_ref().is_some_and(|f| f.load(Ordering::Relaxed))
                    {
                        return (0u32, Vec::<String>::new());
                    }
                    let Ok((mut w_reader, mut w_writer)) =
                        Self::connect_and_login(&cfg_w, tel_w.as_ref()).await
                    else {
                        abort.store(true, Ordering::Relaxed);
                        return (0, Vec::new());
                    };
                    let Ok(uidl_list) = Self::fetch_uidl_list(&mut w_reader, &mut w_writer).await
                    else {
                        abort.store(true, Ordering::Relaxed);
                        let _ = w_writer.write_all(b"QUIT\r\n").await;
                        let _ = w_writer.flush().await;
                        return (0, Vec::new());
                    };
                    let uidl_map: HashMap<String, u32> = uidl_list
                        .into_iter()
                        .map(|(num, uidl)| (uidl, num))
                        .collect();

                    let mut header_buf = String::with_capacity(128);
                    let mut local_failed = 0u32;
                    let mut local_errors = Vec::new();

                    loop {
                        if abort.load(Ordering::Relaxed)
                            || cancel_w.as_ref().is_some_and(|f| f.load(Ordering::Relaxed))
                        {
                            break;
                        }
                        let next = { q.lock().await.pop_front() };
                        let Some(item) = next else {
                            break;
                        };
                        let Some(&msg_num) = uidl_map.get(&item.uidl) else {
                            // Server numbering mismatch; return item to primary and retire helper.
                            q.lock().await.push_front(item);
                            abort.store(true, Ordering::Relaxed);
                            break;
                        };

                        let req_started = Instant::now();
                        match Self::read_retr_payload(
                            &mut w_reader,
                            &mut w_writer,
                            msg_num,
                            item.hinted_size,
                            &mut header_buf,
                            cancel_w.as_deref(),
                        )
                        .await
                        {
                            Ok((Some(raw_bytes), _, _)) => {
                                if let Some(ref t) = tel_w {
                                    t.set_network_request_duration_ms(
                                        req_started.elapsed().as_millis() as u64,
                                    );
                                }
                                let units = budget_units(raw_bytes.len(), POP3_RAW_BUDGET_BYTES);
                                let permit = acquire_budget_cancellable(&budget_w, units).await;
                                let raw_msg = RawPop3Message {
                                    msg_num,
                                    uidl: item.uidl,
                                    bytes: raw_bytes,
                                    _permit: permit,
                                };
                                if tx_w.send(raw_msg).await.is_err() {
                                    break;
                                }
                            }
                            Ok((None, err_opt, _)) => {
                                let err_str = err_opt.unwrap_or_else(|| "-ERR".to_string());
                                if is_lock_or_limit_pop3_error(&err_str)
                                    || (opts_w.retry_failed && item.attempts == 0)
                                {
                                    let mut requeue = item;
                                    requeue.attempts += 1;
                                    q.lock().await.push_front(requeue);
                                    abort.store(true, Ordering::Relaxed);
                                    break;
                                }
                                local_failed += 1;
                                local_errors.push(format!(
                                    "POP3 message {} (UIDL {}) failed to download: {}",
                                    msg_num, item.uidl, err_str
                                ));
                                if let Some(ref t) = tel_w {
                                    t.increment_failed(1);
                                }
                            }
                            Err(err) if err == "SYNC_CANCELLED" => break,
                            Err(_) => {
                                // Return message to shared queue so primary connection completes it safely.
                                q.lock().await.push_front(item);
                                abort.store(true, Ordering::Relaxed);
                                break;
                            }
                        }
                    }

                    let _ = w_writer.write_all(b"QUIT\r\n").await;
                    let _ = w_writer.flush().await;
                    (local_failed, local_errors)
                }));
            }

            // Primary connection drains the shared queue alongside helper workers.
            let mut header_buf = String::with_capacity(128);
            loop {
                if is_cancelled() {
                    was_cancelled = true;
                    break;
                }
                let next = { shared_queue.lock().await.pop_front() };
                let Some(mut item) = next else {
                    break;
                };
                match Self::fetch_single_sequential_with_retry(
                    &mut reader,
                    &mut writer,
                    &mut item,
                    &mut header_buf,
                    &options,
                    config,
                    telemetry.as_ref(),
                    cancel_flag.as_deref(),
                )
                .await
                {
                    SequentialFetchOutcome::Fetched(raw_bytes) => {
                        let units = budget_units(raw_bytes.len(), POP3_RAW_BUDGET_BYTES);
                        let permit = acquire_budget_cancellable(&raw_budget, units).await;
                        let raw_msg = RawPop3Message {
                            msg_num: item.msg_num,
                            uidl: item.uidl,
                            bytes: raw_bytes,
                            _permit: permit,
                        };
                        if raw_tx.send(raw_msg).await.is_err() {
                            break;
                        }
                    }
                    SequentialFetchOutcome::Cancelled => {
                        was_cancelled = true;
                        break;
                    }
                    SequentialFetchOutcome::MessageFailed(err_str) => {
                        failed_messages += 1;
                        errors.push(format!(
                            "POP3 message {} (UIDL {}) failed to download: {}",
                            item.msg_num, item.uidl, err_str
                        ));
                        if let Some(ref t) = telemetry {
                            t.increment_failed(1);
                        }
                    }
                    SequentialFetchOutcome::NetworkError(err) => {
                        network_error = Some(err);
                        break;
                    }
                }
            }

            for h in helper_handles {
                if let Ok((f_cnt, f_errs)) = h.await {
                    failed_messages += f_cnt;
                    errors.extend(f_errs);
                }
            }

            // Drain any items re-queued by retired helper workers so none are silently skipped.
            while !was_cancelled && network_error.is_none() {
                if is_cancelled() {
                    was_cancelled = true;
                    break;
                }
                let next = { shared_queue.lock().await.pop_front() };
                let Some(mut item) = next else {
                    break;
                };
                match Self::fetch_single_sequential_with_retry(
                    &mut reader,
                    &mut writer,
                    &mut item,
                    &mut header_buf,
                    &options,
                    config,
                    telemetry.as_ref(),
                    cancel_flag.as_deref(),
                )
                .await
                {
                    SequentialFetchOutcome::Fetched(raw_bytes) => {
                        let units = budget_units(raw_bytes.len(), POP3_RAW_BUDGET_BYTES);
                        let permit = acquire_budget_cancellable(&raw_budget, units).await;
                        let raw_msg = RawPop3Message {
                            msg_num: item.msg_num,
                            uidl: item.uidl,
                            bytes: raw_bytes,
                            _permit: permit,
                        };
                        if raw_tx.send(raw_msg).await.is_err() {
                            break;
                        }
                    }
                    SequentialFetchOutcome::Cancelled => {
                        was_cancelled = true;
                        break;
                    }
                    SequentialFetchOutcome::MessageFailed(err_str) => {
                        failed_messages += 1;
                        errors.push(format!(
                            "POP3 message {} (UIDL {}) failed to download: {}",
                            item.msg_num, item.uidl, err_str
                        ));
                        if let Some(ref t) = telemetry {
                            t.increment_failed(1);
                        }
                    }
                    SequentialFetchOutcome::NetworkError(err) => {
                        network_error = Some(err);
                        break;
                    }
                }
            }
        } else {
            // Strict RFC 1939 sequential fallback (with LIST pre-sizing & bulk fill_buf scanner).
            let mut header_buf = String::with_capacity(128);
            for mut item in new_messages {
                if is_cancelled() {
                    was_cancelled = true;
                    break;
                }
                match Self::fetch_single_sequential_with_retry(
                    &mut reader,
                    &mut writer,
                    &mut item,
                    &mut header_buf,
                    &options,
                    config,
                    telemetry.as_ref(),
                    cancel_flag.as_deref(),
                )
                .await
                {
                    SequentialFetchOutcome::Fetched(raw_bytes) => {
                        let units = budget_units(raw_bytes.len(), POP3_RAW_BUDGET_BYTES);
                        let permit = acquire_budget_cancellable(&raw_budget, units).await;
                        let raw_msg = RawPop3Message {
                            msg_num: item.msg_num,
                            uidl: item.uidl,
                            bytes: raw_bytes,
                            _permit: permit,
                        };
                        if raw_tx.send(raw_msg).await.is_err() {
                            break;
                        }
                    }
                    SequentialFetchOutcome::Cancelled => {
                        was_cancelled = true;
                        break;
                    }
                    SequentialFetchOutcome::MessageFailed(err_str) => {
                        failed_messages += 1;
                        errors.push(format!(
                            "POP3 message {} (UIDL {}) failed to download: {}",
                            item.msg_num, item.uidl, err_str
                        ));
                        if let Some(ref t) = telemetry {
                            t.increment_failed(1);
                        }
                    }
                    SequentialFetchOutcome::NetworkError(err) => {
                        network_error = Some(err);
                        break;
                    }
                }
            }
        }

        // Drain pipeline stages cleanly in order: raw_tx -> parsers -> parsed_tx -> SQLite batch writer.
        drop(raw_tx);
        for h in parser_handles {
            let _ = h.await;
        }
        let (inserted, updated, saved_msg_nums) = db_writer_handle
            .await
            .map_err(|e| format!("POP3 DB writer join error: {}", e))??;

        // Only send DELE after messages are confirmed committed in SQLite.
        if (options.delete_after_download || !config.leave_on_server)
            && network_error.is_none()
            && !skip_quit_due_to_dirty_pipeline
            && !saved_msg_nums.is_empty()
        {
            if use_pipelining {
                for chunk in saved_msg_nums.chunks(POP3_DELE_PIPELINE_CHUNK) {
                    let mut dele_buf = Vec::with_capacity(chunk.len() * 12);
                    for &msg_num in chunk {
                        dele_buf.extend_from_slice(format!("DELE {}\r\n", msg_num).as_bytes());
                    }
                    if writer.write_all(&dele_buf).await.is_err() || writer.flush().await.is_err() {
                        break;
                    }
                    let mut resp = String::with_capacity(64);
                    let mut ok = true;
                    for _ in chunk {
                        resp.clear();
                        if reader.read_line(&mut resp).await.is_err() {
                            ok = false;
                            break;
                        }
                    }
                    if !ok {
                        break;
                    }
                }
            } else {
                let mut dele_resp = String::with_capacity(64);
                for msg_num in saved_msg_nums {
                    let dele_cmd = format!("DELE {}\r\n", msg_num);
                    if writer.write_all(dele_cmd.as_bytes()).await.is_err() {
                        break;
                    }
                    let _ = writer.flush().await;
                    dele_resp.clear();
                    if reader.read_line(&mut dele_resp).await.is_err() {
                        break;
                    }
                }
            }
        }

        // Skip QUIT if unconsumed pipelined responses remain on the socket (lets server roll back cleanly).
        if !skip_quit_due_to_dirty_pipeline {
            let _ = writer.write_all(b"QUIT\r\n").await;
            let _ = writer.flush().await;
        }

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

    async fn recover_pipelined_connection(
        reader: &mut Pop3Reader,
        writer: &mut Pop3Writer,
        pending: &mut VecDeque<PendingPop3Msg>,
        in_flight: &mut VecDeque<InFlightRetr>,
        in_flight_bytes: &mut u64,
        adaptive: &mut AdaptivePop3Controller,
        reconnects_used: &mut u32,
        options: &Pop3SyncOptions,
        config: &Pop3SessionConfig,
        telemetry: Option<&SyncTelemetryTracker>,
        cancel_flag: &Option<Arc<AtomicBool>>,
    ) -> bool {
        if !options.retry_failed || *reconnects_used >= 1 {
            return false;
        }
        if cancel_flag
            .as_ref()
            .is_some_and(|f| f.load(Ordering::Relaxed))
        {
            return false;
        }
        *reconnects_used += 1;
        adaptive.on_disconnect();
        if let Some(t) = telemetry {
            t.increment_retried(1);
        }
        tokio::time::sleep(options.retry_delay(0)).await;
        if cancel_flag
            .as_ref()
            .is_some_and(|f| f.load(Ordering::Relaxed))
        {
            return false;
        }

        let Ok((mut new_reader, mut new_writer)) = Self::connect_and_login(config, telemetry).await
        else {
            return false;
        };
        let (new_caps, _) = Self::fetch_capabilities(&mut new_reader, &mut new_writer).await;
        if !new_caps.pipelining {
            adaptive.window = 1;
            adaptive.max_window = 1;
        }
        let Ok(refreshed_uidls) = Self::fetch_uidl_list(&mut new_reader, &mut new_writer).await
        else {
            let _ = new_writer.write_all(b"QUIT\r\n").await;
            let _ = new_writer.flush().await;
            return false;
        };
        let uidl_to_num: HashMap<String, u32> = refreshed_uidls
            .into_iter()
            .map(|(num, uidl)| (uidl, num))
            .collect();

        // Re-prepend unfinished in-flight items ahead of pending queue with refreshed message numbers.
        while let Some(inf) = in_flight.pop_back() {
            pending.push_front(inf.item);
        }
        *in_flight_bytes = 0;

        pending.retain_mut(|item| {
            if let Some(&new_num) = uidl_to_num.get(&item.uidl) {
                item.msg_num = new_num;
                true
            } else {
                false
            }
        });

        *reader = new_reader;
        *writer = new_writer;
        true
    }

    async fn fetch_single_sequential_with_retry(
        reader: &mut Pop3Reader,
        writer: &mut Pop3Writer,
        item: &mut PendingPop3Msg,
        header_buf: &mut String,
        options: &Pop3SyncOptions,
        config: &Pop3SessionConfig,
        telemetry: Option<&SyncTelemetryTracker>,
        cancel_flag: Option<&AtomicBool>,
    ) -> SequentialFetchOutcome {
        let max_attempts: u32 = if options.retry_failed { 2 } else { 1 };
        let mut attempt: u32 = 0;
        let mut last_err: Option<String> = None;

        while attempt < max_attempts {
            attempt += 1;
            let request_started = Instant::now();
            match Self::read_retr_payload(
                reader,
                writer,
                item.msg_num,
                item.hinted_size,
                header_buf,
                cancel_flag,
            )
            .await
            {
                Ok((Some(raw_bytes), _, _)) => {
                    if let Some(t) = telemetry {
                        t.set_network_request_duration_ms(
                            request_started.elapsed().as_millis() as u64
                        );
                    }
                    return SequentialFetchOutcome::Fetched(raw_bytes);
                }
                Ok((None, err_opt, _)) => {
                    last_err = Some(err_opt.unwrap_or_else(|| "-ERR".to_string()));
                    if attempt < max_attempts {
                        tokio::time::sleep(options.retry_delay(attempt.saturating_sub(1))).await;
                    }
                }
                Err(err) if err == "SYNC_CANCELLED" => {
                    return SequentialFetchOutcome::Cancelled;
                }
                Err(err) => {
                    if let Some(t) = telemetry {
                        t.set_network_request_duration_ms(
                            request_started.elapsed().as_millis() as u64
                        );
                    }
                    if attempt < max_attempts {
                        if let Some(t) = telemetry {
                            t.increment_retried(1);
                        }
                        tokio::time::sleep(options.retry_delay(attempt.saturating_sub(1))).await;
                        if let Ok((mut new_reader, mut new_writer)) =
                            Self::connect_and_login(config, telemetry).await
                        {
                            if let Ok(server_messages) =
                                Self::fetch_uidl_list(&mut new_reader, &mut new_writer).await
                            {
                                if let Some((refreshed_num, _)) = server_messages
                                    .iter()
                                    .find(|(_, candidate_uidl)| candidate_uidl == &item.uidl)
                                {
                                    item.msg_num = *refreshed_num;
                                    *reader = new_reader;
                                    *writer = new_writer;
                                    continue;
                                }
                            }
                            let _ = new_writer.write_all(b"QUIT\r\n").await;
                            let _ = new_writer.flush().await;
                        }
                    }
                    return SequentialFetchOutcome::NetworkError(err);
                }
            }
        }

        SequentialFetchOutcome::MessageFailed(
            last_err.unwrap_or_else(|| "server rejected the message".to_string()),
        )
    }
}

enum SequentialFetchOutcome {
    Fetched(Vec<u8>),
    Cancelled,
    MessageFailed(String),
    NetworkError(String),
}
