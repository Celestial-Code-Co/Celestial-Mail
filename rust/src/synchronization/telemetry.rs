use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use native_tls::TlsConnector;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpStream;
use tokio_native_tls::TlsConnector as TokioTlsConnector;

use crate::storage::models::{InternetSpeedProbeResult, SyncProgressSnapshot};

const ROLLING_WINDOW: Duration = Duration::from_millis(2500);
const IDLE_ZERO_THRESHOLD: Duration = Duration::from_millis(2000);
const SAMPLE_COALESCE_INTERVAL: Duration = Duration::from_millis(40);
const MAX_ETA_SECS: f64 = 86400.0 * 7.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncPhase {
    Idle,
    Connecting,
    Authenticating,
    DiscoveringMessages,
    DownloadingMessages,
    ProcessingAttachments,
    SavingToDatabase,
    Completed,
    Cancelled,
    Failed,
}

impl SyncPhase {
    pub fn as_str(&self) -> &'static str {
        match self {
            SyncPhase::Idle => "idle",
            SyncPhase::Connecting => "connecting",
            SyncPhase::Authenticating => "authenticating",
            SyncPhase::DiscoveringMessages => "discovering_messages",
            SyncPhase::DownloadingMessages => "downloading_messages",
            SyncPhase::ProcessingAttachments => "processing_attachments",
            SyncPhase::SavingToDatabase => "saving_to_database",
            SyncPhase::Completed => "completed",
            SyncPhase::Cancelled => "cancelled",
            SyncPhase::Failed => "failed",
        }
    }
}

/// Token-bucket rate limiter for controlling download bandwidth.
/// When `rate_bytes_per_sec` is 0, the limiter is disabled (unlimited throughput).
#[derive(Debug)]
pub struct TokenBucketLimiter {
    pub rate_bytes_per_sec: u64,
    tokens: f64,
    capacity: f64,
    last_refill: Instant,
}

impl TokenBucketLimiter {
    pub fn new(rate_bytes_per_sec: u64) -> Self {
        let capacity = if rate_bytes_per_sec == 0 {
            0.0
        } else {
            (rate_bytes_per_sec as f64) * 2.0 // 2× rate for smooth throughput
        };
        Self {
            rate_bytes_per_sec,
            tokens: capacity,
            capacity,
            last_refill: Instant::now(),
        }
    }

    pub fn unlimited() -> Self {
        Self::new(0)
    }

    pub fn set_rate(&mut self, bytes_per_sec: u64) {
        self.rate_bytes_per_sec = bytes_per_sec;
        if bytes_per_sec == 0 {
            self.capacity = 0.0;
            self.tokens = 0.0;
        } else {
            self.capacity = (bytes_per_sec as f64) * 2.0;
            self.tokens = self.tokens.min(self.capacity);
        }
        self.last_refill = Instant::now();
    }

    fn refill(&mut self) {
        if self.rate_bytes_per_sec == 0 {
            return;
        }
        let now = Instant::now();
        let elapsed = now
            .saturating_duration_since(self.last_refill)
            .as_secs_f64();
        if elapsed > 0.0 {
            let new_tokens = elapsed * self.rate_bytes_per_sec as f64;
            self.tokens = (self.tokens + new_tokens).min(self.capacity);
            self.last_refill = now;
        }
    }

    /// Returns how many bytes can be consumed right now. If rate is 0, returns `requested` (unlimited).
    pub fn try_consume(&mut self, requested: usize) -> usize {
        if self.rate_bytes_per_sec == 0 {
            return requested;
        }
        self.refill();
        let available = self.tokens.floor() as usize;
        let consume = requested.min(available);
        if consume > 0 {
            self.tokens -= consume as f64;
        }
        consume
    }

    /// Returns the duration to wait before `min_bytes` tokens will be available.
    pub fn time_until_available(&self, min_bytes: usize) -> Duration {
        if self.rate_bytes_per_sec == 0 || self.tokens >= min_bytes as f64 {
            return Duration::ZERO;
        }
        let deficit = (min_bytes as f64) - self.tokens;
        let secs = deficit / self.rate_bytes_per_sec as f64;
        Duration::from_secs_f64(secs.max(0.001))
    }
}

/// Rolling-window throughput meter computed solely from actual transferred bytes and elapsed wall time.
#[derive(Debug, Default)]
pub struct RollingSpeedMeter {
    started_at: Option<Instant>,
    ended_at: Option<Instant>,
    transfer_started_at: Option<Instant>,
    last_sample_at: Option<Instant>,
    total_bytes: u64,
    samples: VecDeque<(Instant, u64)>,
    pruned_past_window: bool,
}

impl RollingSpeedMeter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.started_at = Some(Instant::now());
        self.ended_at = None;
        self.transfer_started_at = None;
        self.last_sample_at = None;
        self.total_bytes = 0;
        self.samples.clear();
        self.pruned_past_window = false;
    }

    pub fn record_bytes(&mut self, bytes: u64) {
        if bytes == 0 {
            return;
        }
        let now = Instant::now();
        if self.started_at.is_none() {
            self.started_at = Some(now);
        }
        if self.transfer_started_at.is_none() {
            self.transfer_started_at = Some(now);
        }
        self.total_bytes = self.total_bytes.saturating_add(bytes);
        self.last_sample_at = Some(now);

        if let Some((last_ts, last_bytes)) = self.samples.back_mut() {
            if now.saturating_duration_since(*last_ts) <= SAMPLE_COALESCE_INTERVAL {
                *last_bytes = last_bytes.saturating_add(bytes);
            } else {
                self.samples.push_back((now, bytes));
            }
        } else {
            self.samples.push_back((now, bytes));
        }

        self.prune_old(now);
    }

    fn prune_old(&mut self, now: Instant) {
        let cutoff = now.checked_sub(ROLLING_WINDOW);
        if let Some(cutoff_ts) = cutoff {
            while let Some((ts, _)) = self.samples.front() {
                if *ts < cutoff_ts {
                    self.samples.pop_front();
                    self.pruned_past_window = true;
                } else {
                    break;
                }
            }
        }
    }

    pub fn finish(&mut self) {
        self.ended_at = Some(Instant::now());
    }

    pub fn total_bytes(&self) -> u64 {
        self.total_bytes
    }

    pub fn elapsed_ms(&self) -> u64 {
        let Some(start) = self.started_at else {
            return 0;
        };
        let end = self.ended_at.unwrap_or_else(Instant::now);
        end.saturating_duration_since(start).as_millis() as u64
    }

    pub fn transfer_elapsed_secs(&self) -> f64 {
        let Some(start) = self.transfer_started_at.or(self.started_at) else {
            return 0.0;
        };
        let end = self.ended_at.unwrap_or_else(Instant::now);
        end.saturating_duration_since(start).as_secs_f64()
    }

    /// Current speed in bytes/sec over a rolling window. Returns `0.0` when idle or finished.
    pub fn current_bytes_per_sec(&mut self) -> f64 {
        if self.ended_at.is_some() || self.total_bytes == 0 {
            return 0.0;
        }
        let Some(last) = self.last_sample_at else {
            return 0.0;
        };
        let now = Instant::now();
        if now.saturating_duration_since(last) > IDLE_ZERO_THRESHOLD {
            return 0.0;
        }

        self.prune_old(now);
        let window_bytes: u64 = self.samples.iter().map(|(_, b)| *b).sum();
        if window_bytes == 0 {
            return 0.0;
        }

        let window_origin = if self.pruned_past_window {
            now.checked_sub(ROLLING_WINDOW)
                .unwrap_or_else(|| self.samples.front().map(|(t, _)| *t).unwrap_or(now))
        } else {
            self.transfer_started_at
                .or(self.started_at)
                .unwrap_or_else(|| self.samples.front().map(|(t, _)| *t).unwrap_or(now))
        };

        let span_secs = now.saturating_duration_since(window_origin).as_secs_f64();
        if span_secs <= 1e-6 {
            return 0.0;
        }
        window_bytes as f64 / span_secs
    }

    /// Average speed in bytes/sec across the active transfer duration.
    pub fn average_bytes_per_sec(&self) -> f64 {
        if self.total_bytes == 0 {
            return 0.0;
        }
        let secs = self.transfer_elapsed_secs();
        if secs <= 1e-6 {
            return 0.0;
        }
        self.total_bytes as f64 / secs
    }
}

#[derive(Debug)]
struct TelemetryInner {
    is_syncing: bool,
    account_id: Option<String>,
    account_name: Option<String>,
    protocol: Option<String>,
    phase: SyncPhase,
    connection_status: String,
    current_folder: Option<String>,
    messages_discovered: u32,
    messages_downloaded: u32,
    failed_messages: u32,
    retried_messages: u32,
    network_request_duration_ms: u64,
    estimated_total_bytes: Option<u64>,
    meter: RollingSpeedMeter,
    download_phase_started_at: Option<Instant>,
    mail_latency_ms: Option<u64>,
    internet_speed_test: Option<InternetSpeedProbeResult>,
    error_message: Option<String>,
    latest_message_timestamp_ms: Option<i64>,
}

impl Default for TelemetryInner {
    fn default() -> Self {
        Self {
            is_syncing: false,
            account_id: None,
            account_name: None,
            protocol: None,
            phase: SyncPhase::Idle,
            connection_status: "Idle".to_string(),
            current_folder: None,
            messages_discovered: 0,
            messages_downloaded: 0,
            failed_messages: 0,
            retried_messages: 0,
            network_request_duration_ms: 0,
            estimated_total_bytes: None,
            meter: RollingSpeedMeter::new(),
            download_phase_started_at: None,
            mail_latency_ms: None,
            internet_speed_test: None,
            error_message: None,
            latest_message_timestamp_ms: None,
        }
    }
}

/// Thread-safe synchronization progress & throughput tracker shared across protocol I/O,
/// parser/DB batch workers, and FFI status polling.
#[derive(Debug, Clone)]
pub struct SyncTelemetryTracker {
    inner: Arc<Mutex<TelemetryInner>>,
    cancel_flag: Arc<AtomicBool>,
    speed_limiter: Arc<Mutex<TokenBucketLimiter>>,
    download_speed_limit: Arc<AtomicU64>,
}

impl Default for SyncTelemetryTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl SyncTelemetryTracker {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(TelemetryInner::default())),
            cancel_flag: Arc::new(AtomicBool::new(false)),
            speed_limiter: Arc::new(Mutex::new(TokenBucketLimiter::unlimited())),
            download_speed_limit: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn with_cancel_flag(&self, cancel_flag: Arc<AtomicBool>) -> Self {
        Self {
            inner: self.inner.clone(),
            cancel_flag,
            speed_limiter: self.speed_limiter.clone(),
            download_speed_limit: self.download_speed_limit.clone(),
        }
    }

    pub fn cancel_token(&self) -> Arc<AtomicBool> {
        self.cancel_flag.clone()
    }

    pub fn request_cancel(&self) {
        self.cancel_flag.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel_flag.load(Ordering::Relaxed)
    }

    pub fn begin_sync(&self, account_id: &str, account_name: &str, protocol: &str) {
        self.cancel_flag.store(false, Ordering::SeqCst);
        let mut g = self.inner.lock().unwrap();
        g.is_syncing = true;
        g.account_id = Some(account_id.to_string());
        g.account_name = Some(account_name.to_string());
        g.protocol = Some(protocol.to_string());
        g.phase = SyncPhase::Connecting;
        g.connection_status = "Connecting...".to_string();
        g.current_folder = None;
        g.messages_discovered = 0;
        g.messages_downloaded = 0;
        g.failed_messages = 0;
        g.retried_messages = 0;
        g.network_request_duration_ms = 0;
        g.estimated_total_bytes = None;
        g.meter.reset();
        g.download_phase_started_at = None;
        g.mail_latency_ms = None;
        g.error_message = None;
        g.latest_message_timestamp_ms = None;
    }

    pub fn set_phase(&self, phase: SyncPhase, connection_status: impl Into<String>) {
        let mut g = self.inner.lock().unwrap();
        g.phase = phase;
        g.connection_status = connection_status.into();
        if phase == SyncPhase::DownloadingMessages && g.download_phase_started_at.is_none() {
            g.download_phase_started_at = Some(Instant::now());
        }
    }

    pub fn set_current_folder(&self, folder: Option<String>) {
        let mut g = self.inner.lock().unwrap();
        g.current_folder = folder;
    }

    pub fn set_mail_latency_ms(&self, latency_ms: u64) {
        let mut g = self.inner.lock().unwrap();
        g.mail_latency_ms = Some(latency_ms);
    }

    pub fn add_discovered_messages(&self, count: u32) {
        let mut g = self.inner.lock().unwrap();
        g.messages_discovered = g.messages_discovered.saturating_add(count);
    }

    pub fn set_discovered_messages(&self, count: u32) {
        let mut g = self.inner.lock().unwrap();
        g.messages_discovered = count;
    }

    pub fn add_estimated_total_bytes(&self, bytes: u64) {
        let mut g = self.inner.lock().unwrap();
        g.estimated_total_bytes = Some(g.estimated_total_bytes.unwrap_or(0).saturating_add(bytes));
    }

    pub fn increment_downloaded(&self, count: u32) {
        let mut g = self.inner.lock().unwrap();
        g.messages_downloaded = g.messages_downloaded.saturating_add(count);
    }

    pub fn record_bytes(&self, bytes: u64) {
        if bytes == 0 {
            return;
        }
        let mut g = self.inner.lock().unwrap();
        g.meter.record_bytes(bytes);
    }

    pub fn set_internet_speed_probe(&self, probe: InternetSpeedProbeResult) {
        let mut g = self.inner.lock().unwrap();
        g.internet_speed_test = Some(probe);
    }

    pub fn set_download_speed_limit(&self, bytes_per_sec: u64) {
        self.download_speed_limit
            .store(bytes_per_sec, Ordering::SeqCst);
        if let Ok(mut lim) = self.speed_limiter.lock() {
            lim.set_rate(bytes_per_sec);
        }
    }

    pub fn get_download_speed_limit(&self) -> u64 {
        self.download_speed_limit.load(Ordering::Relaxed)
    }

    pub fn speed_limit_atomic(&self) -> Arc<AtomicU64> {
        self.download_speed_limit.clone()
    }

    pub fn get_speed_limiter(&self) -> Arc<Mutex<TokenBucketLimiter>> {
        self.speed_limiter.clone()
    }

    pub fn increment_failed(&self, count: u32) {
        let mut g = self.inner.lock().unwrap();
        g.failed_messages = g.failed_messages.saturating_add(count);
    }

    pub fn increment_retried(&self, count: u32) {
        let mut g = self.inner.lock().unwrap();
        g.retried_messages = g.retried_messages.saturating_add(count);
    }

    pub fn set_network_request_duration_ms(&self, duration_ms: u64) {
        let mut g = self.inner.lock().unwrap();
        g.network_request_duration_ms = duration_ms;
    }

    pub fn record_error(&self, error: impl Into<String>) {
        let error = error.into();
        let mut g = self.inner.lock().unwrap();
        match &mut g.error_message {
            Some(existing) => {
                existing.push_str("; ");
                existing.push_str(&error);
            }
            None => g.error_message = Some(error),
        }
    }

    pub fn set_latest_message_timestamp(&self, ts_ms: i64) {
        let mut g = self.inner.lock().unwrap();
        match g.latest_message_timestamp_ms {
            Some(existing) if ts_ms > existing => g.latest_message_timestamp_ms = Some(ts_ms),
            None => g.latest_message_timestamp_ms = Some(ts_ms),
            _ => {}
        }
    }

    pub fn finish_sync(
        &self,
        phase: SyncPhase,
        connection_status: impl Into<String>,
        error: Option<String>,
    ) {
        let mut g = self.inner.lock().unwrap();
        g.is_syncing = false;
        g.phase = phase;
        g.connection_status = connection_status.into();
        g.error_message = error;
        g.meter.finish();
    }

    pub fn snapshot(&self) -> SyncProgressSnapshot {
        let mut g = self.inner.lock().unwrap();
        let remaining = g.messages_discovered.saturating_sub(g.messages_downloaded);
        let current_bps = g.meter.current_bytes_per_sec();
        let average_bps = g.meter.average_bytes_per_sec();
        let elapsed_ms = g.meter.elapsed_ms();
        let total_bytes = g.meter.total_bytes();
        let remaining_bytes = g
            .estimated_total_bytes
            .map(|estimated| estimated.saturating_sub(total_bytes));
        let messages_per_second = g
            .download_phase_started_at
            .map(|started| {
                let seconds = started.elapsed().as_secs_f64();
                if seconds > 0.0 {
                    g.messages_downloaded as f64 / seconds
                } else {
                    0.0
                }
            })
            .unwrap_or(0.0);

        // Only calculate ETA when enough samples are available (>= 3 downloaded messages & >= 300ms active download)
        let estimated_remaining_ms = if g.is_syncing && g.messages_downloaded >= 3 && remaining > 0
        {
            let dl_elapsed_secs = g
                .download_phase_started_at
                .map(|t| t.elapsed().as_secs_f64())
                .unwrap_or_else(|| g.meter.transfer_elapsed_secs());

            if dl_elapsed_secs >= 0.3 {
                let eta_secs = if let Some(est_total) = g.estimated_total_bytes {
                    let rem_bytes = est_total.saturating_sub(total_bytes);
                    let rate = if current_bps > 0.0 && average_bps > 0.0 {
                        (current_bps * 0.6) + (average_bps * 0.4)
                    } else {
                        current_bps.max(average_bps)
                    };
                    if rem_bytes > 0 && rate > 1.0 {
                        Some(rem_bytes as f64 / rate)
                    } else {
                        None
                    }
                } else {
                    let msg_rate = g.messages_downloaded as f64 / dl_elapsed_secs;
                    if msg_rate > 1e-6 {
                        Some(remaining as f64 / msg_rate)
                    } else {
                        None
                    }
                };
                eta_secs
                    .filter(|s| s.is_finite() && *s >= 0.0 && *s <= MAX_ETA_SECS)
                    .map(|s| (s * 1000.0).round() as u64)
            } else {
                None
            }
        } else {
            None
        };

        let mail_download_mbps = if current_bps > 0.0 {
            (current_bps * 8.0) / 1_000_000.0
        } else {
            0.0
        };

        SyncProgressSnapshot {
            is_syncing: g.is_syncing,
            account_id: g.account_id.clone(),
            account_name: g.account_name.clone(),
            protocol: g.protocol.clone(),
            phase: g.phase.as_str().to_string(),
            connection_status: g.connection_status.clone(),
            current_folder: g.current_folder.clone(),
            messages_discovered: g.messages_discovered,
            messages_downloaded: g.messages_downloaded,
            messages_remaining: remaining,
            failed_messages: g.failed_messages,
            retried_messages: g.retried_messages,
            total_bytes_downloaded: total_bytes,
            remaining_bytes,
            current_bytes_per_sec: current_bps,
            average_bytes_per_sec: average_bps,
            mail_download_mbps,
            messages_per_second,
            network_request_duration_ms: g.network_request_duration_ms,
            elapsed_ms,
            estimated_remaining_ms,
            mail_latency_ms: g.mail_latency_ms,
            internet_speed_test: g.internet_speed_test.clone(),
            cancellation_requested: self.cancel_flag.load(Ordering::Relaxed),
            error_message: g.error_message.clone(),
            updated_at_ms: chrono::Utc::now().timestamp_millis(),
            download_speed_limit_bytes_per_sec: self.download_speed_limit.load(Ordering::Relaxed),
            latest_message_timestamp_ms: g.latest_message_timestamp_ms,
        }
    }
}

/// AsyncRead/AsyncWrite wrapper that records real bytes read from the mail socket
/// directly into `SyncTelemetryTracker` on every ready poll, and enforces an optional
/// token-bucket bandwidth limit by inserting delays after each read.
pub struct MeteredStream<S> {
    inner: S,
    tracker: Option<SyncTelemetryTracker>,
    speed_limit_bytes_per_sec: Option<Arc<AtomicU64>>,
    delay: Option<Pin<Box<tokio::time::Sleep>>>,
}

impl<S: std::fmt::Debug> std::fmt::Debug for MeteredStream<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MeteredStream")
            .field("inner", &self.inner)
            .field("has_tracker", &self.tracker.is_some())
            .field("has_delay", &self.delay.is_some())
            .finish()
    }
}

impl<S> MeteredStream<S> {
    pub fn new(inner: S, tracker: Option<SyncTelemetryTracker>) -> Self {
        let speed_limit_bytes_per_sec = tracker.as_ref().map(|t| t.speed_limit_atomic());
        Self {
            inner,
            tracker,
            speed_limit_bytes_per_sec,
            delay: None,
        }
    }

    pub fn into_inner(self) -> S {
        self.inner
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for MeteredStream<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();

        // 1. If there's a pending rate-limit delay, wait for it
        if let Some(ref mut delay) = this.delay {
            match delay.as_mut().poll(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(()) => {}
            }
            this.delay = None;
        }

        // 2. Normal read from inner stream
        let before = buf.filled().len();
        let poll = Pin::new(&mut this.inner).poll_read(cx, buf);

        if let Poll::Ready(Ok(())) = &poll {
            let delta = buf.filled().len().saturating_sub(before);
            if delta > 0 {
                // Record bytes in tracker
                if let Some(ref tracker) = this.tracker {
                    tracker.record_bytes(delta as u64);
                }

                // Apply rate limit only when a positive cap is active (lock-free fast path otherwise).
                if let Some(ref limit_atomic) = this.speed_limit_bytes_per_sec {
                    let rate = limit_atomic.load(Ordering::Relaxed);
                    if rate > 0 {
                        let delay_secs = delta as f64 / rate as f64;
                        if delay_secs > 0.001 {
                            this.delay = Some(Box::pin(tokio::time::sleep(
                                Duration::from_secs_f64(delay_secs),
                            )));
                        }
                    }
                }
            }
        }
        poll
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for MeteredStream<S> {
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

struct ParsedProbeUrl {
    use_tls: bool,
    host: String,
    port: u16,
    host_header: String,
    path_and_query: String,
}

fn parse_probe_url(raw: &str) -> Result<ParsedProbeUrl, String> {
    let trimmed = raw.trim();
    let (use_tls, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        (false, r)
    } else {
        return Err("Speed test endpoint URL must begin with http:// or https://".to_string());
    };

    let (authority, path_and_query) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if authority.trim().is_empty() {
        return Err("Speed test endpoint URL is missing host".to_string());
    }

    let (host, port) = if let Some((h, p)) = authority.rsplit_once(':') {
        let port = p
            .parse::<u16>()
            .map_err(|_| "Invalid port in speed test URL".to_string())?;
        (h.to_string(), port)
    } else {
        (authority.to_string(), if use_tls { 443 } else { 80 })
    };

    Ok(ParsedProbeUrl {
        use_tls,
        host,
        port,
        host_header: authority.to_string(),
        path_and_query: path_and_query.to_string(),
    })
}

async fn connect_probe_stream(
    parsed: &ParsedProbeUrl,
) -> Result<
    (
        Box<dyn AsyncRead + Unpin + Send>,
        Box<dyn AsyncWrite + Unpin + Send>,
        u64,
    ),
    String,
> {
    let addr = format!("{}:{}", parsed.host, parsed.port);
    let tcp_start = Instant::now();
    let tcp_stream = tokio::time::timeout(Duration::from_secs(10), TcpStream::connect(&addr))
        .await
        .map_err(|_| format!("Timed out connecting to speed test endpoint {}", addr))?
        .map_err(|e| format!("Failed connecting to speed test endpoint {}: {}", addr, e))?;
    let _ = tcp_stream.set_nodelay(true);
    let latency_ms = tcp_start.elapsed().as_millis() as u64;

    if parsed.use_tls {
        let tls = TlsConnector::builder()
            .build()
            .map_err(|e| format!("TLS builder error: {}", e))?;
        let tokio_tls = TokioTlsConnector::from(tls);
        let tls_stream = tokio::time::timeout(
            Duration::from_secs(10),
            tokio_tls.connect(&parsed.host, tcp_stream),
        )
        .await
        .map_err(|_| format!("TLS handshake timed out for {}", parsed.host))?
        .map_err(|e| format!("TLS handshake failed for {}: {}", parsed.host, e))?;
        let (r, w) = tokio::io::split(tls_stream);
        Ok((Box::new(r), Box::new(w), latency_ms))
    } else {
        let (r, w) = tokio::io::split(tcp_stream);
        Ok((Box::new(r), Box::new(w), latency_ms))
    }
}

/// Runs a controlled HTTP/HTTPS throughput & latency measurement against user-configured endpoints.
/// Never reads NIC/Wi-Fi link speed and never extrapolates mail traffic to total internet speed.
pub async fn measure_controlled_speed(
    download_url: &str,
    upload_url: Option<&str>,
    upload_payload_bytes: usize,
) -> InternetSpeedProbeResult {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let parsed_dl = match parse_probe_url(download_url) {
        Ok(p) => p,
        Err(e) => {
            return InternetSpeedProbeResult {
                enabled: true,
                is_running: false,
                endpoint: Some(download_url.to_string()),
                error: Some(e),
                measured_at_ms: now_ms,
                ..Default::default()
            };
        }
    };

    let (mut reader, mut writer, latency_ms) = match connect_probe_stream(&parsed_dl).await {
        Ok(res) => res,
        Err(e) => {
            return InternetSpeedProbeResult {
                enabled: true,
                is_running: false,
                endpoint: Some(download_url.to_string()),
                error: Some(e),
                measured_at_ms: now_ms,
                ..Default::default()
            };
        }
    };

    let req = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: CelestialMail-SpeedProbe/1.0\r\nAccept: */*\r\nConnection: close\r\n\r\n",
        parsed_dl.path_and_query, parsed_dl.host_header
    );

    if let Err(e) = writer.write_all(req.as_bytes()).await {
        return InternetSpeedProbeResult {
            enabled: true,
            is_running: false,
            endpoint: Some(download_url.to_string()),
            latency_ms: Some(latency_ms),
            error: Some(format!("Failed sending download probe request: {}", e)),
            measured_at_ms: now_ms,
            ..Default::default()
        };
    }
    let _ = writer.flush().await;

    let dl_start = Instant::now();
    let mut header_buf = Vec::with_capacity(2048);
    let mut body_bytes: u64 = 0;
    let mut headers_done = false;
    let mut chunk = vec![0u8; 65536];
    let mut http_status: u16 = 0;

    let dl_result: Result<(), String> = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let n = reader
                .read(&mut chunk)
                .await
                .map_err(|e| format!("Download probe read error: {}", e))?;
            if n == 0 {
                break;
            }
            if !headers_done {
                header_buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = header_buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let hdr_str = String::from_utf8_lossy(&header_buf[..pos]);
                    http_status = hdr_str
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .and_then(|s| s.parse::<u16>().ok())
                        .unwrap_or(0);
                    let remainder = header_buf.len() - (pos + 4);
                    body_bytes = body_bytes.saturating_add(remainder as u64);
                    headers_done = true;
                    header_buf.clear();
                }
            } else {
                body_bytes = body_bytes.saturating_add(n as u64);
            }
        }
        Ok(())
    })
    .await
    .map_err(|_| "Download probe timed out".to_string())
    .and_then(|r| r);

    if let Err(e) = dl_result {
        return InternetSpeedProbeResult {
            enabled: true,
            is_running: false,
            endpoint: Some(download_url.to_string()),
            latency_ms: Some(latency_ms),
            bytes_downloaded: body_bytes,
            error: Some(e),
            measured_at_ms: chrono::Utc::now().timestamp_millis(),
            ..Default::default()
        };
    }

    if !(200..300).contains(&http_status) {
        return InternetSpeedProbeResult {
            enabled: true,
            is_running: false,
            endpoint: Some(download_url.to_string()),
            latency_ms: Some(latency_ms),
            bytes_downloaded: body_bytes,
            error: Some(format!("Download endpoint returned HTTP {}", http_status)),
            measured_at_ms: chrono::Utc::now().timestamp_millis(),
            ..Default::default()
        };
    }

    let dl_secs = dl_start.elapsed().as_secs_f64();
    let download_mbps = if body_bytes > 0 && dl_secs > 1e-6 {
        Some((body_bytes as f64 * 8.0) / dl_secs / 1_000_000.0)
    } else {
        Some(0.0)
    };

    // Optional upload probe if an explicit controlled upload endpoint is provided
    let mut upload_mbps: Option<f64> = None;
    let mut bytes_uploaded: u64 = 0;
    let mut upload_err: Option<String> = None;

    if let Some(up_url) = upload_url.map(str::trim).filter(|s| !s.is_empty()) {
        match parse_probe_url(up_url) {
            Ok(parsed_up) => match connect_probe_stream(&parsed_up).await {
                Ok((mut up_reader, mut up_writer, _)) => {
                    let payload_size = upload_payload_bytes.clamp(16 * 1024, 4 * 1024 * 1024);
                    let header = format!(
                        "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        parsed_up.path_and_query, parsed_up.host_header, payload_size
                    );
                    let payload_chunk = vec![0x55u8; 65536];
                    let up_start = Instant::now();

                    let write_res: Result<(), String> =
                        tokio::time::timeout(Duration::from_secs(20), async {
                            up_writer
                                .write_all(header.as_bytes())
                                .await
                                .map_err(|e| format!("Upload header write failed: {}", e))?;
                            let mut remaining = payload_size;
                            while remaining > 0 {
                                let to_send = remaining.min(payload_chunk.len());
                                up_writer
                                    .write_all(&payload_chunk[..to_send])
                                    .await
                                    .map_err(|e| format!("Upload payload write failed: {}", e))?;
                                bytes_uploaded = bytes_uploaded.saturating_add(to_send as u64);
                                remaining -= to_send;
                            }
                            up_writer
                                .flush()
                                .await
                                .map_err(|e| format!("Upload flush failed: {}", e))?;

                            let mut resp_buf = [0u8; 1024];
                            let _ = up_reader.read(&mut resp_buf).await;
                            Ok(())
                        })
                        .await
                        .map_err(|_| "Upload probe timed out".to_string())
                        .and_then(|r| r);

                    match write_res {
                        Ok(()) => {
                            let up_secs = up_start.elapsed().as_secs_f64();
                            if bytes_uploaded > 0 && up_secs > 1e-6 {
                                upload_mbps =
                                    Some((bytes_uploaded as f64 * 8.0) / up_secs / 1_000_000.0);
                            }
                        }
                        Err(e) => upload_err = Some(e),
                    }
                }
                Err(e) => upload_err = Some(e),
            },
            Err(e) => upload_err = Some(e),
        }
    }

    InternetSpeedProbeResult {
        enabled: true,
        is_running: false,
        endpoint: Some(download_url.to_string()),
        download_mbps,
        upload_mbps,
        latency_ms: Some(latency_ms),
        bytes_downloaded: body_bytes,
        bytes_uploaded,
        measured_at_ms: chrono::Utc::now().timestamp_millis(),
        error: upload_err,
    }
}
