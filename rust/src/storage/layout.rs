//! Structured filesystem layout, cloud-sync detection (OneDrive, Dropbox, etc.),
//! storage inventory, safe migration with verified backup + SHA-256 verification,
//! and secret-redacted local diagnostic logging.
//!
//! Preserves existing `Data/celestial_mail.cst` and `Data/.cst_active_path`
//! locations without creating duplicate email databases.

use crate::security::redact_sensitive_text;
use crate::storage::cst_format::sha256_hex;
use crate::storage::db::MailDatabase;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct StorageLayout {
    pub root: PathBuf,
}

impl StorageLayout {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn attachments_root(&self) -> PathBuf {
        self.root.join("Attachments")
    }

    pub fn account_attachments_dir(&self, account_id: &str, outgoing: bool) -> PathBuf {
        let safe_acc = sanitize_segment(account_id);
        self.attachments_root()
            .join(safe_acc)
            .join(if outgoing { "Outgoing" } else { "Incoming" })
    }

    pub fn backups_automatic(&self) -> PathBuf {
        self.root.join("Backups").join("Automatic")
    }

    pub fn backups_manual(&self) -> PathBuf {
        self.root.join("Backups").join("Manual")
    }

    pub fn data_root(&self) -> PathBuf {
        self.root.join("Data")
    }

    pub fn data_accounts(&self) -> PathBuf {
        self.data_root().join("Accounts")
    }

    pub fn data_mailboxes(&self) -> PathBuf {
        self.data_root().join("Mailboxes")
    }

    pub fn data_messages(&self) -> PathBuf {
        self.data_root().join("Messages")
    }

    pub fn data_metadata(&self) -> PathBuf {
        self.data_root().join("Metadata")
    }

    pub fn data_indexes(&self) -> PathBuf {
        self.data_root().join("Indexes")
    }

    pub fn data_cst_storage(&self) -> PathBuf {
        self.data_root().join("CST_Storage")
    }

    pub fn cache_avatars(&self) -> PathBuf {
        self.root.join("Cache").join("Avatars")
    }

    pub fn cache_remote_images(&self) -> PathBuf {
        self.root.join("Cache").join("Remote_Images")
    }

    pub fn cache_thumbnails(&self) -> PathBuf {
        self.root.join("Cache").join("Thumbnails")
    }

    pub fn cache_temporary(&self) -> PathBuf {
        self.root.join("Cache").join("Temporary")
    }

    pub fn downloads_attachments(&self) -> PathBuf {
        self.root.join("Downloads").join("Attachments")
    }

    pub fn downloads_other(&self) -> PathBuf {
        self.root.join("Downloads").join("Other")
    }

    pub fn exports_mail(&self) -> PathBuf {
        self.root.join("Exports").join("Mail")
    }

    pub fn exports_accounts(&self) -> PathBuf {
        self.root.join("Exports").join("Accounts")
    }

    pub fn exports_settings(&self) -> PathBuf {
        self.root.join("Exports").join("Settings")
    }

    pub fn imports_mail(&self) -> PathBuf {
        self.root.join("Imports").join("Mail")
    }

    pub fn imports_accounts(&self) -> PathBuf {
        self.root.join("Imports").join("Accounts")
    }

    pub fn imports_attachments(&self) -> PathBuf {
        self.root.join("Imports").join("Attachments")
    }

    pub fn logs_application(&self) -> PathBuf {
        self.root.join("Logs").join("Application")
    }

    pub fn logs_synchronization(&self) -> PathBuf {
        self.root.join("Logs").join("Synchronization")
    }

    pub fn logs_errors(&self) -> PathBuf {
        self.root.join("Logs").join("Errors")
    }

    pub fn temp_downloads(&self) -> PathBuf {
        self.root.join("Temporary").join("Downloads")
    }

    pub fn temp_processing(&self) -> PathBuf {
        self.root.join("Temporary").join("Processing")
    }

    pub fn temp_transfers(&self) -> PathBuf {
        self.root.join("Temporary").join("Transfers")
    }

    pub fn config_application(&self) -> PathBuf {
        self.root.join("Configuration").join("Application")
    }

    pub fn config_accounts(&self) -> PathBuf {
        self.root.join("Configuration").join("Accounts")
    }

    pub fn config_synchronization(&self) -> PathBuf {
        self.root.join("Configuration").join("Synchronization")
    }

    pub fn all_canonical_dirs(&self) -> Vec<PathBuf> {
        vec![
            self.attachments_root(),
            self.backups_automatic(),
            self.backups_manual(),
            self.data_accounts(),
            self.data_mailboxes(),
            self.data_messages(),
            self.data_metadata(),
            self.data_indexes(),
            self.data_cst_storage(),
            self.cache_avatars(),
            self.cache_remote_images(),
            self.cache_thumbnails(),
            self.cache_temporary(),
            self.downloads_attachments(),
            self.downloads_other(),
            self.exports_mail(),
            self.exports_accounts(),
            self.exports_settings(),
            self.imports_mail(),
            self.imports_accounts(),
            self.imports_attachments(),
            self.logs_application(),
            self.logs_synchronization(),
            self.logs_errors(),
            self.temp_downloads(),
            self.temp_processing(),
            self.temp_transfers(),
            self.config_application(),
            self.config_accounts(),
            self.config_synchronization(),
        ]
    }

    /// Creates all canonical directories non-destructively (never moves or removes files).
    pub fn ensure_directories(&self) -> Result<usize, String> {
        let mut created = 0usize;
        for dir in self.all_canonical_dirs() {
            if !dir.exists() {
                fs::create_dir_all(&dir)
                    .map_err(|e| format!("Failed to create directory {}: {e}", dir.display()))?;
                created += 1;
            }
        }
        Ok(created)
    }

    /// Writes a secret-redacted JSONL line into `Logs/<category>/<file_name>`.
    pub fn append_log(&self, category: &str, file_name: &str, event: &serde_json::Value) {
        let dir = match category {
            "sync" | "synchronization" => self.logs_synchronization(),
            "error" | "errors" => self.logs_errors(),
            _ => self.logs_application(),
        };
        if fs::create_dir_all(&dir).is_err() {
            return;
        }
        let path = dir.join(sanitize_segment(file_name));
        let mut line = event.to_string();
        line = redact_sensitive_text(&line);
        line.push('\n');
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
            let _ = f.write_all(line.as_bytes());
        }
    }

    /// Safely deletes stale scratch files inside `Temporary/*` and `Cache/Temporary/`
    /// older than `max_age_secs`. Never touches `Data/`, `Attachments/`, or `Backups/`.
    pub fn cleanup_temporary_files(&self, max_age_secs: u64) -> usize {
        let cutoff = std::time::SystemTime::now()
            .checked_sub(std::time::Duration::from_secs(max_age_secs))
            .unwrap_or(std::time::UNIX_EPOCH);
        let mut removed = 0usize;
        for dir in [
            self.temp_downloads(),
            self.temp_processing(),
            self.temp_transfers(),
            self.cache_temporary(),
        ] {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let p = entry.path();
                if let Ok(meta) = entry.metadata() {
                    if meta.is_file() {
                        let is_old = meta.modified().map(|m| m < cutoff).unwrap_or(false);
                        if is_old && fs::remove_file(&p).is_ok() {
                            removed += 1;
                        }
                    }
                }
            }
        }
        removed
    }
}

pub fn sanitize_segment(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches(|c| c == '.' || c == ' ');
    if trimmed.is_empty() {
        "default".to_string()
    } else if trimmed.len() > 80 {
        trimmed.chars().take(80).collect()
    } else {
        trimmed.to_string()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloudSyncStatus {
    pub is_cloud_synced: bool,
    pub provider: Option<String>,
    pub storage_path: String,
    pub warning: Option<String>,
    pub recommendation: Option<String>,
}

/// Detects whether a storage directory resides inside a cloud-synced folder
/// (OneDrive, Dropbox, Google Drive, iCloud Drive, Box, Nextcloud, pCloud).
pub fn detect_cloud_sync(path: &Path) -> CloudSyncStatus {
    let path_str = path.to_string_lossy().to_string();
    let lower = path_str.to_ascii_lowercase();

    let mut matched_provider: Option<&'static str> = None;

    for (env_key, provider) in [
        ("OneDrive", "OneDrive"),
        ("OneDriveCommercial", "OneDrive for Business"),
        ("OneDriveConsumer", "OneDrive"),
    ] {
        if let Ok(env_val) = std::env::var(env_key) {
            let norm_env = env_val
                .trim()
                .trim_end_matches(['\\', '/'])
                .to_ascii_lowercase();
            if !norm_env.is_empty()
                && (lower == norm_env
                    || lower.starts_with(&format!("{norm_env}\\"))
                    || lower.starts_with(&format!("{norm_env}/")))
            {
                matched_provider = Some(provider);
                break;
            }
        }
    }

    if matched_provider.is_none() {
        for segment in path.components() {
            let seg = segment.as_os_str().to_string_lossy().to_ascii_lowercase();
            if seg == "onedrive" || seg.starts_with("onedrive -") || seg.starts_with("onedrive_") {
                matched_provider = Some("OneDrive");
                break;
            }
            if seg == "dropbox" {
                matched_provider = Some("Dropbox");
                break;
            }
            if seg == "google drive" || seg == "googledrive" || seg == "my drive" {
                matched_provider = Some("Google Drive");
                break;
            }
            if seg == "iclouddrive" || seg == "icloud drive" {
                matched_provider = Some("iCloud Drive");
                break;
            }
            if seg == "nextcloud" {
                matched_provider = Some("Nextcloud");
                break;
            }
            if seg == "pcloud" {
                matched_provider = Some("pCloud");
                break;
            }
            if seg == "box sync" || seg == "box" {
                matched_provider = Some("Box");
                break;
            }
        }
    }

    if let Some(provider) = matched_provider {
        let suggested = if cfg!(windows) {
            r"C:\CelestialMailData"
        } else {
            "~/CelestialMailData"
        };
        CloudSyncStatus {
            is_cloud_synced: true,
            provider: Some(provider.to_string()),
            storage_path: path_str,
            warning: Some(format!(
                "Active mail storage is inside {provider}. Cloud file sync can lock or slow down active .cst writes and create conflicting copies."
            )),
            recommendation: Some(format!(
                "Keep active storage on a local non-synced folder such as {suggested}. You can still export backups to {provider}."
            )),
        }
    } else {
        CloudSyncStatus {
            is_cloud_synced: false,
            provider: None,
            storage_path: path_str,
            warning: None,
            recommendation: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageInventoryItem {
    pub category: String,
    pub path: String,
    pub file_count: usize,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageInventoryReport {
    pub root: String,
    pub cloud_sync: CloudSyncStatus,
    pub directories_present: usize,
    pub directories_expected: usize,
    pub categories: Vec<StorageInventoryItem>,
    pub legacy_attachment_files: usize,
    pub duplicate_file_groups: usize,
    pub duplicate_reclaimable_bytes: u64,
    pub broken_attachment_refs: usize,
    pub cst_store_path: Option<String>,
    pub cst_store_bytes: u64,
}

fn dir_stats(dir: &Path) -> (usize, u64) {
    if !dir.exists() {
        return (0, 0);
    }
    let mut count = 0usize;
    let mut bytes = 0u64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(curr) = stack.pop() {
        let Ok(entries) = fs::read_dir(&curr) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if let Ok(meta) = entry.metadata() {
                if meta.is_dir() {
                    stack.push(p);
                } else {
                    count += 1;
                    bytes = bytes.saturating_add(meta.len());
                }
            }
        }
    }
    (count, bytes)
}

fn collect_files(dir: &Path, out: &mut Vec<(PathBuf, u64)>) {
    if !dir.exists() {
        return;
    }
    let mut stack = vec![dir.to_path_buf()];
    while let Some(curr) = stack.pop() {
        let Ok(entries) = fs::read_dir(&curr) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if let Ok(meta) = entry.metadata() {
                if meta.is_dir() {
                    stack.push(p);
                } else {
                    out.push((p, meta.len()));
                }
            }
        }
    }
}

/// Inspects the active storage root without modifying any existing file.
pub fn inventory_storage(db: &MailDatabase) -> StorageInventoryReport {
    let root = db.effective_storage_dir();
    let layout = StorageLayout::new(&root);
    let cloud_sync = detect_cloud_sync(&root);

    let all_dirs = layout.all_canonical_dirs();
    let directories_present = all_dirs.iter().filter(|d| d.exists()).count();

    let top_names = [
        "Attachments",
        "Backups",
        "Data",
        "Cache",
        "Downloads",
        "Exports",
        "Imports",
        "Logs",
        "Temporary",
        "Configuration",
    ];
    let categories = top_names
        .iter()
        .map(|name| {
            let p = root.join(name);
            let (file_count, total_bytes) = dir_stats(&p);
            StorageInventoryItem {
                category: (*name).to_string(),
                path: p.to_string_lossy().to_string(),
                file_count,
                total_bytes,
            }
        })
        .collect();

    // Detect legacy loose attachments and duplicate loose files by SHA-256
    // (skip files > 16 MB and cap total hashed bytes at 32 MB for responsive Settings checks).
    const MAX_HASH_FILE_BYTES: u64 = 16 * 1024 * 1024;
    const MAX_TOTAL_HASH_BYTES: u64 = 32 * 1024 * 1024;
    let mut att_files = Vec::new();
    collect_files(&layout.attachments_root(), &mut att_files);
    let mut legacy_attachment_files = 0usize;
    let mut size_buckets: HashMap<u64, Vec<PathBuf>> = HashMap::new();
    for (path, len) in &att_files {
        let is_structured = path.components().any(|c| {
            let s = c.as_os_str().to_string_lossy();
            s == "Incoming" || s == "Outgoing"
        });
        if !is_structured {
            legacy_attachment_files += 1;
        }
        if *len > 0 && *len <= MAX_HASH_FILE_BYTES {
            size_buckets.entry(*len).or_default().push(path.clone());
        }
    }

    let mut duplicate_file_groups = 0usize;
    let mut duplicate_reclaimable_bytes = 0u64;
    let mut hashed_bytes = 0u64;
    for (len, candidates) in size_buckets {
        if candidates.len() < 2 || hashed_bytes >= MAX_TOTAL_HASH_BYTES {
            continue;
        }
        let mut by_hash: HashMap<String, usize> = HashMap::new();
        for p in candidates {
            if hashed_bytes.saturating_add(len) > MAX_TOTAL_HASH_BYTES {
                break;
            }
            if let Ok(bytes) = fs::read(&p) {
                hashed_bytes = hashed_bytes.saturating_add(len);
                *by_hash.entry(sha256_hex(&bytes)).or_insert(0) += 1;
            }
        }
        for count in by_hash.into_values() {
            if count > 1 {
                duplicate_file_groups += 1;
                duplicate_reclaimable_bytes =
                    duplicate_reclaimable_bytes.saturating_add(len * (count as u64 - 1));
            }
        }
    }

    // Check attachment DB references using only blob SHA keys (zero base64 payload cloning).
    let cached_blob_keys = db.cached_blob_keys();
    let broken_attachment_refs = db
        .get_attachment_migration_refs()
        .unwrap_or_default()
        .into_iter()
        .filter(|r| {
            let in_cst = r
                .sha256
                .as_deref()
                .is_some_and(|h| cached_blob_keys.contains(h));
            let on_disk = r
                .local_path
                .as_deref()
                .is_some_and(|p| Path::new(p).is_file());
            r.local_path.is_some() && !on_disk && !in_cst
        })
        .count();

    let cst_path = db.active_cst_path();
    let cst_store_bytes = cst_path
        .as_ref()
        .and_then(|p| fs::metadata(p).ok())
        .map(|m| m.len())
        .unwrap_or(0);

    StorageInventoryReport {
        root: root.to_string_lossy().to_string(),
        cloud_sync,
        directories_present,
        directories_expected: all_dirs.len(),
        categories,
        legacy_attachment_files,
        duplicate_file_groups,
        duplicate_reclaimable_bytes,
        broken_attachment_refs,
        cst_store_path: cst_path.map(|p| p.to_string_lossy().to_string()),
        cst_store_bytes,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlannedMove {
    pub attachment_id: String,
    pub account_id: String,
    pub from_path: String,
    pub to_path: String,
    pub status: String, // "planned" | "migrated" | "skipped" | "failed"
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MigrationReport {
    pub dry_run: bool,
    pub root: String,
    pub directories_created: usize,
    pub backup_path: Option<String>,
    pub planned_count: usize,
    pub migrated_count: usize,
    pub skipped_count: usize,
    pub failed_count: usize,
    pub log_path: String,
    pub items: Vec<PlannedMove>,
}

/// Safely creates the structured directory tree and migrates legacy loose
/// attachments (`Attachments/<msg_id>/...`) into
/// `Attachments/<Account_ID>/<Incoming|Outgoing>/...` with:
/// 1. Pre-migration verified `.cst` backup (when active and not dry-run).
/// 2. Copy → SHA-256 verification → DB path update → remove original ONLY after verify.
/// 3. Secret-redacted JSONL migration journal in `Logs/Application/migration.jsonl`.
///
/// Active `.cst` containers stay in place so existing `.cst_active_path` pointers
/// and third-party recovery workflows remain 100% compatible.
pub fn migrate_storage_layout(db: &MailDatabase, dry_run: bool) -> Result<MigrationReport, String> {
    let root = db.effective_storage_dir();
    let layout = StorageLayout::new(&root);
    let directories_created = if dry_run {
        layout
            .all_canonical_dirs()
            .iter()
            .filter(|d| !d.exists())
            .count()
    } else {
        layout.ensure_directories()?
    };

    let mut backup_path = None;
    if !dry_run && db.is_cst_active() {
        let stamp = chrono::Utc::now().format("%Y%m%d_%H%M%S");
        let dest = layout
            .backups_automatic()
            .join(format!("pre_layout_migration_{stamp}.cst"));
        match db.create_cst_backup_to(&dest) {
            Ok(_) => backup_path = Some(dest.to_string_lossy().to_string()),
            Err(e) => {
                return Err(format!(
                    "Aborted layout migration because pre-migration backup failed: {e}"
                ));
            }
        }
    }

    let refs = db
        .get_attachment_migration_refs()
        .map_err(|e| format!("Failed to load attachment references: {e}"))?;

    let mut items = Vec::new();
    let mut migrated_count = 0usize;
    let mut skipped_count = 0usize;
    let mut failed_count = 0usize;
    let log_path = layout.logs_application().join("migration.jsonl");

    for r in refs {
        let Some(ref src_str) = r.local_path else {
            skipped_count += 1;
            continue;
        };
        let src = PathBuf::from(src_str);
        if !src.is_file() {
            skipped_count += 1;
            continue;
        }
        let target_dir = layout.account_attachments_dir(&r.account_id, r.is_outgoing);
        if src.starts_with(&target_dir) {
            skipped_count += 1;
            continue;
        }
        let file_name = src
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| format!("{}.bin", sanitize_segment(&r.attachment_id)));
        let dest = target_dir.join(file_name);

        if dry_run {
            items.push(PlannedMove {
                attachment_id: r.attachment_id,
                account_id: r.account_id,
                from_path: src.to_string_lossy().to_string(),
                to_path: dest.to_string_lossy().to_string(),
                status: "planned".to_string(),
                error: None,
            });
            continue;
        }

        let move_res = (|| -> Result<(), String> {
            fs::create_dir_all(&target_dir).map_err(|e| e.to_string())?;
            let src_bytes = fs::read(&src).map_err(|e| format!("Read source failed: {e}"))?;
            let expected_hash = sha256_hex(&src_bytes);

            // Copy via temp file in destination directory and verify SHA-256 before deleting source.
            let tmp = target_dir.join(format!(
                ".mig-{}-{}",
                sanitize_segment(&r.attachment_id),
                uuid::Uuid::new_v4().simple()
            ));
            fs::write(&tmp, &src_bytes).map_err(|e| format!("Write temp failed: {e}"))?;
            let written_bytes = fs::read(&tmp).map_err(|e| format!("Verify read failed: {e}"))?;
            if sha256_hex(&written_bytes) != expected_hash {
                let _ = fs::remove_file(&tmp);
                return Err("SHA-256 verification mismatch after copy".to_string());
            }
            if dest.exists() {
                let existing = fs::read(&dest).unwrap_or_default();
                if sha256_hex(&existing) != expected_hash {
                    let _ = fs::remove_file(&tmp);
                    return Err("Destination already exists with different content".to_string());
                }
                let _ = fs::remove_file(&tmp);
            } else {
                fs::rename(&tmp, &dest).map_err(|e| {
                    let _ = fs::remove_file(&tmp);
                    format!("Promote temp file failed: {e}")
                })?;
            }

            let dest_str = dest.to_string_lossy().to_string();
            db.update_attachment_migrated_path(&r.attachment_id, &dest_str, Some(&expected_hash))
                .map_err(|e| format!("DB path update failed: {e}"))?;

            // Delete legacy source only after copy verification + DB path update succeeded.
            let _ = fs::remove_file(&src);
            if let Some(parent) = src.parent() {
                if parent != layout.attachments_root() {
                    let _ = fs::remove_dir(parent); // succeeds only if empty
                }
            }
            Ok(())
        })();

        match move_res {
            Ok(()) => {
                migrated_count += 1;
                let entry = PlannedMove {
                    attachment_id: r.attachment_id,
                    account_id: r.account_id,
                    from_path: src.to_string_lossy().to_string(),
                    to_path: dest.to_string_lossy().to_string(),
                    status: "migrated".to_string(),
                    error: None,
                };
                layout.append_log(
                    "application",
                    "migration.jsonl",
                    &serde_json::json!({
                        "ts": chrono::Utc::now().to_rfc3339(),
                        "event": "attachment_migrated",
                        "attachment_id": entry.attachment_id,
                        "status": "migrated"
                    }),
                );
                items.push(entry);
            }
            Err(err) => {
                failed_count += 1;
                let entry = PlannedMove {
                    attachment_id: r.attachment_id,
                    account_id: r.account_id,
                    from_path: src.to_string_lossy().to_string(),
                    to_path: dest.to_string_lossy().to_string(),
                    status: "failed".to_string(),
                    error: Some(err.clone()),
                };
                layout.append_log(
                    "errors",
                    "migration_errors.jsonl",
                    &serde_json::json!({
                        "ts": chrono::Utc::now().to_rfc3339(),
                        "event": "attachment_migration_failed",
                        "attachment_id": entry.attachment_id,
                        "error": err
                    }),
                );
                items.push(entry);
            }
        }
    }

    Ok(MigrationReport {
        dry_run,
        root: root.to_string_lossy().to_string(),
        directories_created,
        backup_path,
        planned_count: items.len(),
        migrated_count,
        skipped_count,
        failed_count,
        log_path: log_path.to_string_lossy().to_string(),
        items,
    })
}
