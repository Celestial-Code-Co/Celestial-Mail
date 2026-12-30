//! User-configurable synchronization speed modes, batch sizes, bounded
//! concurrency, retry/backoff policies, and per-account overrides.
//!
//! Persisted in `MailDatabase` (`.cst`-backed) and mirrored as non-secret JSON
//! under `Configuration/Synchronization/sync_performance.json`.

use crate::storage::db::MailDatabase;
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub const MIN_BATCH_SIZE: u32 = 50;
pub const MAX_BATCH_SIZE: u32 = 2000;
pub const DEFAULT_INITIAL_BATCH_SIZE: u32 = 400;
pub const DEFAULT_BACKGROUND_BATCH_SIZE: u32 = 150;
pub const DEFAULT_ATTACHMENT_BATCH_SIZE: u32 = 25;
pub const MIN_ATTACHMENT_BATCH_SIZE: u32 = 1;
pub const MAX_ATTACHMENT_BATCH_SIZE: u32 = 200;
pub const MIN_CONCURRENCY: u32 = 1;
pub const MAX_CONCURRENCY: u32 = 6;
pub const MIN_RETRY_DELAY_MS: u64 = 250;
pub const MAX_RETRY_DELAY_MS: u64 = 60_000;

const GLOBAL_SETTING_KEY: &str = "sync_perf_config";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SyncSpeedMode {
    Economy,
    #[default]
    Balanced,
    Fast,
    Maximum,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AttachmentPriority {
    Low,
    #[default]
    Normal,
    High,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncPerformanceConfig {
    pub speed_mode: SyncSpeedMode,
    pub initial_batch_size: u32,
    pub background_batch_size: u32,
    pub attachment_batch_size: u32,
    pub max_concurrency: u32,
    /// Polling interval in minutes (`0` = Manual only; IMAP IDLE still operates when supported).
    pub sync_interval_minutes: u32,
    pub auto_retry: bool,
    pub retry_delay_ms: u64,
    pub exponential_backoff: bool,
    pub pause_sync: bool,
    pub background_sync_enabled: bool,
    pub attachment_priority: AttachmentPriority,
    /// When false, IMAP/POP3 keep attachment downloading decoupled from blocking header/body sync.
    pub fetch_attachments_inline: bool,
    pub adaptive_batching: bool,
}

impl Default for SyncPerformanceConfig {
    fn default() -> Self {
        Self::for_mode(SyncSpeedMode::Balanced)
    }
}

impl SyncPerformanceConfig {
    pub fn for_mode(mode: SyncSpeedMode) -> Self {
        match mode {
            SyncSpeedMode::Economy => Self {
                speed_mode: mode,
                initial_batch_size: 150,
                background_batch_size: 50,
                attachment_batch_size: 10,
                max_concurrency: 1,
                sync_interval_minutes: 15,
                auto_retry: true,
                retry_delay_ms: 3000,
                exponential_backoff: true,
                pause_sync: false,
                background_sync_enabled: true,
                attachment_priority: AttachmentPriority::Low,
                fetch_attachments_inline: false,
                adaptive_batching: false,
            },
            SyncSpeedMode::Balanced => Self {
                speed_mode: mode,
                initial_batch_size: DEFAULT_INITIAL_BATCH_SIZE,
                background_batch_size: DEFAULT_BACKGROUND_BATCH_SIZE,
                attachment_batch_size: DEFAULT_ATTACHMENT_BATCH_SIZE,
                max_concurrency: 2,
                sync_interval_minutes: 5,
                auto_retry: true,
                retry_delay_ms: 2000,
                exponential_backoff: true,
                pause_sync: false,
                background_sync_enabled: true,
                attachment_priority: AttachmentPriority::Normal,
                fetch_attachments_inline: false,
                adaptive_batching: false,
            },
            SyncSpeedMode::Fast => Self {
                speed_mode: mode,
                initial_batch_size: 800,
                background_batch_size: 300,
                attachment_batch_size: 50,
                max_concurrency: 3,
                sync_interval_minutes: 1,
                auto_retry: true,
                retry_delay_ms: 1000,
                exponential_backoff: true,
                pause_sync: false,
                background_sync_enabled: true,
                attachment_priority: AttachmentPriority::Normal,
                fetch_attachments_inline: false,
                adaptive_batching: true,
            },
            SyncSpeedMode::Maximum => Self {
                speed_mode: mode,
                initial_batch_size: 1500,
                background_batch_size: 500,
                attachment_batch_size: 100,
                max_concurrency: 4,
                sync_interval_minutes: 1,
                auto_retry: true,
                retry_delay_ms: 500,
                exponential_backoff: true,
                pause_sync: false,
                background_sync_enabled: true,
                attachment_priority: AttachmentPriority::High,
                fetch_attachments_inline: true,
                adaptive_batching: true,
            },
            SyncSpeedMode::Custom => Self {
                speed_mode: SyncSpeedMode::Custom,
                ..Self::for_mode(SyncSpeedMode::Balanced)
            },
        }
    }

    /// Clamps every parameter strictly within safe operational limits.
    pub fn sanitize(mut self) -> Self {
        if self.speed_mode != SyncSpeedMode::Custom {
            let preset = Self::for_mode(self.speed_mode);
            self.initial_batch_size = preset.initial_batch_size;
            self.background_batch_size = preset.background_batch_size;
            self.attachment_batch_size = preset.attachment_batch_size;
            self.max_concurrency = preset.max_concurrency;
            self.attachment_priority = preset.attachment_priority;
            self.adaptive_batching = preset.adaptive_batching;
            // Preserve user's explicit polling interval, retry, pause, background & inline toggles.
        }
        self.initial_batch_size = self
            .initial_batch_size
            .clamp(MIN_BATCH_SIZE, MAX_BATCH_SIZE);
        self.background_batch_size = self
            .background_batch_size
            .clamp(MIN_BATCH_SIZE, MAX_BATCH_SIZE);
        self.attachment_batch_size = self
            .attachment_batch_size
            .clamp(MIN_ATTACHMENT_BATCH_SIZE, MAX_ATTACHMENT_BATCH_SIZE);
        self.max_concurrency = self.max_concurrency.clamp(MIN_CONCURRENCY, MAX_CONCURRENCY);
        self.sync_interval_minutes = match self.sync_interval_minutes {
            0 | 1 | 5 | 10 | 15 | 30 | 60 => self.sync_interval_minutes,
            x if x < 3 => 1,
            x if x < 8 => 5,
            x if x < 13 => 10,
            x if x < 23 => 15,
            x if x < 45 => 30,
            _ => 60,
        };
        self.retry_delay_ms = self
            .retry_delay_ms
            .clamp(MIN_RETRY_DELAY_MS, MAX_RETRY_DELAY_MS);
        self
    }

    /// Wire-safe IMAP `UID FETCH` chunk size derived from the configured batch size.
    /// Keeps individual requests responsive and bounded while iterating through ALL
    /// batches automatically without silently truncating mailboxes.
    pub fn imap_fetch_chunk_size(&self, is_initial_sync: bool) -> usize {
        let target = if is_initial_sync {
            self.initial_batch_size
        } else {
            self.background_batch_size
        };
        // Server-safe wire window: 25..=200 UIDs per single FETCH command.
        (target as usize).clamp(25, 200)
    }

    /// POP3 DB/checkpoint batch count scaled from the user batch size.
    pub fn pop3_db_batch_count(&self, is_initial_sync: bool) -> usize {
        let target = if is_initial_sync {
            self.initial_batch_size
        } else {
            self.background_batch_size
        };
        ((target / 4) as usize).clamp(25, 250)
    }

    /// Bounded in-flight message queue depth scaled by configured concurrency.
    pub fn queue_depth(&self) -> usize {
        ((self.max_concurrency as usize) * 2).clamp(2, 12)
    }

    /// Computes retry delay using optional exponential backoff (capped at 60 s).
    pub fn retry_delay(&self, attempt: u32) -> Duration {
        if !self.exponential_backoff {
            return Duration::from_millis(self.retry_delay_ms);
        }
        let mult = 1u64.checked_shl(attempt.min(6)).unwrap_or(64);
        Duration::from_millis(
            self.retry_delay_ms
                .saturating_mul(mult)
                .min(MAX_RETRY_DELAY_MS),
        )
    }
}

pub struct SyncPerformanceStore;

impl SyncPerformanceStore {
    fn account_key(account_id: &str) -> String {
        format!("account_sync_perf.{account_id}")
    }

    pub fn load_global(db: &MailDatabase) -> SyncPerformanceConfig {
        db.get_setting(GLOBAL_SETTING_KEY)
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str::<SyncPerformanceConfig>(&raw).ok())
            .map(SyncPerformanceConfig::sanitize)
            .unwrap_or_default()
    }

    pub fn save_global(
        db: &MailDatabase,
        cfg: SyncPerformanceConfig,
    ) -> Result<SyncPerformanceConfig, String> {
        let clean = cfg.sanitize();
        let json = serde_json::to_string_pretty(&clean)
            .map_err(|e| format!("Failed to serialize sync performance config: {e}"))?;
        db.set_setting(GLOBAL_SETTING_KEY, &json)
            .map_err(|e| format!("Failed to persist sync performance config: {e}"))?;

        // Keep legacy scalar settings synchronized so existing timers & views stay consistent.
        let _ = db.set_setting(
            "sync_paused",
            if clean.pause_sync { "true" } else { "false" },
        );
        let _ = db.set_setting(
            "auto_sync_enabled",
            if clean.background_sync_enabled {
                "true"
            } else {
                "false"
            },
        );
        let _ = db.set_setting(
            "retry_failed_downloads",
            if clean.auto_retry { "true" } else { "false" },
        );
        let interval_label = match clean.sync_interval_minutes {
            0 => "Manual only",
            1 => "Every 1 minute",
            5 => "Every 5 minutes",
            10 => "Every 10 minutes",
            15 => "Every 15 minutes",
            30 => "Every 30 minutes",
            60 => "Every 60 minutes",
            _ => "Every 5 minutes",
        };
        let _ = db.set_setting("sync_interval", interval_label);
        // Persisted inside the single `.cst` container settings table (no extra directories).
        Ok(clean)
    }

    pub fn load_account_override(
        db: &MailDatabase,
        account_id: &str,
    ) -> Option<SyncPerformanceConfig> {
        db.get_setting(&Self::account_key(account_id))
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str::<SyncPerformanceConfig>(&raw).ok())
            .map(SyncPerformanceConfig::sanitize)
    }

    pub fn save_account_override(
        db: &MailDatabase,
        account_id: &str,
        cfg: Option<SyncPerformanceConfig>,
    ) -> Result<Option<SyncPerformanceConfig>, String> {
        match cfg {
            Some(c) => {
                let clean = c.sanitize();
                let json = serde_json::to_string_pretty(&clean)
                    .map_err(|e| format!("Failed to serialize account sync override: {e}"))?;
                db.set_setting(&Self::account_key(account_id), &json)
                    .map_err(|e| format!("Failed to save account sync override: {e}"))?;
                Ok(Some(clean))
            }
            None => {
                db.set_setting(&Self::account_key(account_id), "")
                    .map_err(|e| format!("Failed to clear account sync override: {e}"))?;
                Ok(None)
            }
        }
    }

    pub fn resolve_for_account(db: &MailDatabase, account_id: &str) -> SyncPerformanceConfig {
        Self::load_account_override(db, account_id).unwrap_or_else(|| Self::load_global(db))
    }
}
