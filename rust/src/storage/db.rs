use crate::storage::models::*;
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use rusqlite::{backup::Progress, params, Connection, DatabaseName, Result};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CleanupPolicy {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_retention_months")]
    pub retention_months: u32,
    #[serde(default = "default_cleanup_folders")]
    pub folders: Vec<String>,
    #[serde(default = "default_true")]
    pub exclude_starred: bool,
    #[serde(default = "default_true")]
    pub exclude_important: bool,
    #[serde(default = "default_trash_spam_days")]
    pub trash_retention_days: u32,
    #[serde(default = "default_trash_spam_days")]
    pub spam_retention_days: u32,
}

fn default_retention_months() -> u32 {
    24
}

fn default_cleanup_folders() -> Vec<String> {
    vec![
        "inbox".to_string(),
        "sent".to_string(),
        "archive".to_string(),
    ]
}

fn default_true() -> bool {
    true
}

fn default_trash_spam_days() -> u32 {
    30
}

impl Default for CleanupPolicy {
    fn default() -> Self {
        Self {
            enabled: false,
            retention_months: default_retention_months(),
            folders: default_cleanup_folders(),
            exclude_starred: true,
            exclude_important: true,
            trash_retention_days: 30,
            spam_retention_days: 30,
        }
    }
}

impl CleanupPolicy {
    pub fn sanitize(mut self) -> Self {
        self.retention_months = self.retention_months.clamp(1, 240);
        self.trash_retention_days = self.trash_retention_days.min(3650);
        self.spam_retention_days = self.spam_retention_days.min(3650);
        self.folders = self
            .folders
            .into_iter()
            .map(|f| f.trim().to_ascii_lowercase())
            .filter(|f| !f.is_empty() && f != "trash" && f != "spam")
            .collect();
        self.folders.sort();
        self.folders.dedup();
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CleanupPreview {
    pub regular_eligible: usize,
    pub trash_eligible: usize,
    pub spam_eligible: usize,
    pub total_eligible: usize,
    pub regular_cutoff_ms: i64,
    pub trash_cutoff_ms: Option<i64>,
    pub spam_cutoff_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CleanupResult {
    pub regular_deleted: usize,
    pub trash_deleted: usize,
    pub spam_deleted: usize,
    pub total_deleted: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CstMessageExtendedRow {
    pub message_id: String,
    pub category: String,
    pub category_overridden: bool,
    pub is_pinned: bool,
    pub snoozed_until: Option<i64>,
    pub thread_id: Option<String>,
    pub message_id_hdr: Option<String>,
    pub in_reply_to: Option<String>,
    pub list_id: Option<String>,
    pub spam_status: String,
    pub raw_headers: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttachmentMigrationRef {
    pub attachment_id: String,
    pub account_id: String,
    pub local_path: Option<String>,
    pub sha256: Option<String>,
    pub is_outgoing: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CstAttachmentExtendedRow {
    pub attachment_id: String,
    pub content_id: Option<String>,
    pub is_inline: bool,
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CstRuleExecutionRef {
    pub message_id: String,
    pub rule_id: String,
    pub applied_at: i64,
}

#[derive(Debug, Clone)]
pub struct CstRuntimeState {
    pub path: PathBuf,
    pub master_key: [u8; 32],
    pub key_id: String,
    pub blobs: HashMap<String, crate::storage::cst_format::CstBlobRecord>,
    pub batch_depth: usize,
    pub pending_commit: bool,
    pub last_error: Option<String>,
    pub last_commit_utc: Option<String>,
    pub last_payload_sha256: Option<String>,
    pub last_file_size_bytes: u64,
    pub deduplicated_bytes_saved: u64,
    pub format_version: u32,
    pub inline_cid_count: usize,
    pub pending_delta: crate::storage::cst_format::CstDeltaFrame,
    pub full_rewrite_needed: bool,
    pub delta_frame_count: usize,
    pub delta_bytes: u64,
}

const CST_DEBOUNCE_MS: u64 = 500;
const CST_MAX_STALE_MS: u64 = 2000;

struct CstFlusherInner {
    dirty: bool,
    immediate: bool,
    shutdown: bool,
    dirty_since: Option<Instant>,
}

struct CstFlusherState {
    inner: Mutex<CstFlusherInner>,
    cv: Condvar,
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl CstFlusherState {
    fn new() -> Self {
        Self {
            inner: Mutex::new(CstFlusherInner {
                dirty: false,
                immediate: false,
                shutdown: false,
                dirty_since: None,
            }),
            cv: Condvar::new(),
            worker: Mutex::new(None),
        }
    }

    fn signal(&self, immediate: bool) {
        let mut st = self.inner.lock().unwrap();
        st.dirty = true;
        if immediate {
            st.immediate = true;
        }
        if st.dirty_since.is_none() {
            st.dirty_since = Some(Instant::now());
        }
        self.cv.notify_all();
    }
}

/// Ensures the background coalescing `.cst` writer flushes any pending mutations and exits
/// cleanly when the final `MailDatabase` clone is dropped (no reference cycle).
struct CstFlusherGuard {
    flusher: Arc<CstFlusherState>,
}

impl Drop for CstFlusherGuard {
    fn drop(&mut self) {
        {
            let mut st = self.flusher.inner.lock().unwrap();
            st.shutdown = true;
            st.immediate = true;
            self.flusher.cv.notify_all();
        }
        let handle = self.flusher.worker.lock().unwrap().take();
        if let Some(h) = handle {
            let _ = h.join();
        }
    }
}

pub struct CstBatchGuard<'a> {
    db: &'a MailDatabase,
}

impl Drop for CstBatchGuard<'_> {
    fn drop(&mut self) {
        let should_flush = {
            let mut guard = self.db.cst_state.lock().unwrap();
            if let Some(ref mut st) = *guard {
                if st.batch_depth > 0 {
                    st.batch_depth -= 1;
                }
                st.batch_depth == 0 && st.pending_commit
            } else {
                false
            }
        };
        if should_flush {
            self.db.schedule_cst_flush(true);
        }
    }
}

#[derive(Clone)]
pub struct MailDatabase {
    conn: Arc<Mutex<Connection>>,
    storage_dir: PathBuf,
    effective_storage_dir: Arc<Mutex<Option<PathBuf>>>,
    cst_state: Arc<Mutex<Option<CstRuntimeState>>>,
    cst_commit_lock: Arc<Mutex<()>>,
    cst_flusher: Arc<CstFlusherState>,
    _flusher_guard: Option<Arc<CstFlusherGuard>>,
}

impl MailDatabase {
    pub fn new<P: AsRef<Path>>(path: P) -> Result<Self> {
        let path_ref = path.as_ref();
        let database_dir = path_ref
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let storage_dir = if database_dir
            .file_name()
            .map(|name| name == "Data")
            .unwrap_or(false)
        {
            database_dir
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or(database_dir)
        } else {
            database_dir
        };
        let conn = Connection::open(path_ref)?;

        // Performance tuning for massive mail volume & OneDrive/concurrent safety
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;
             PRAGMA mmap_size = 268435456;
             PRAGMA foreign_keys = ON;
             PRAGMA cache_size = -64000;
             PRAGMA temp_store = MEMORY;",
        )?;

        let flusher = Arc::new(CstFlusherState::new());
        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
            storage_dir,
            effective_storage_dir: Arc::new(Mutex::new(None)),
            cst_state: Arc::new(Mutex::new(None)),
            cst_commit_lock: Arc::new(Mutex::new(())),
            cst_flusher: flusher.clone(),
            _flusher_guard: Some(Arc::new(CstFlusherGuard { flusher })),
        };
        db.run_migrations()?;
        Ok(db)
    }

    /// Creates a pure in-memory relational/FTS5 query index anchored to `storage_dir`.
    /// Used as the runtime working index when encrypted `.cst` is the persistent store.
    pub fn new_in_memory<P: AsRef<Path>>(storage_dir: P) -> Result<Self> {
        let root = storage_dir.as_ref().to_path_buf();
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA cache_size = -64000;
             PRAGMA temp_store = MEMORY;",
        )?;
        let flusher = Arc::new(CstFlusherState::new());
        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
            storage_dir: root,
            effective_storage_dir: Arc::new(Mutex::new(None)),
            cst_state: Arc::new(Mutex::new(None)),
            cst_commit_lock: Arc::new(Mutex::new(())),
            cst_flusher: flusher.clone(),
            _flusher_guard: Some(Arc::new(CstFlusherGuard { flusher })),
        };
        db.run_migrations()?;
        Ok(db)
    }

    pub fn open_cst_store<P: AsRef<Path>, Q: AsRef<Path>>(
        storage_dir: P,
        cst_path: Q,
        master_key: [u8; 32],
        key_id: &str,
    ) -> std::result::Result<Self, String> {
        let db = Self::new_in_memory(storage_dir.as_ref()).map_err(|e| e.to_string())?;
        db.switch_active_cst_store(None, cst_path.as_ref(), master_key, key_id, false)?;
        Ok(db)
    }

    pub fn storage_dir(&self) -> &Path {
        &self.storage_dir
    }

    pub fn effective_storage_dir(&self) -> PathBuf {
        self.effective_storage_dir
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| self.storage_dir.clone())
    }

    pub fn set_effective_storage_dir(&self, new_dir: PathBuf) {
        *self.effective_storage_dir.lock().unwrap() = Some(new_dir);
    }

    pub fn begin_cst_batch(&self) -> CstBatchGuard<'_> {
        {
            let mut guard = self.cst_state.lock().unwrap();
            if let Some(ref mut st) = *guard {
                st.batch_depth += 1;
            }
        }
        CstBatchGuard { db: self }
    }

    pub fn is_cst_active(&self) -> bool {
        self.cst_state.lock().unwrap().is_some()
    }

    pub fn active_cst_path(&self) -> Option<PathBuf> {
        self.cst_state
            .lock()
            .unwrap()
            .as_ref()
            .map(|st| st.path.clone())
    }

    pub fn cached_blobs_snapshot(
        &self,
    ) -> HashMap<String, crate::storage::cst_format::CstBlobRecord> {
        self.cst_state
            .lock()
            .unwrap()
            .as_ref()
            .map(|st| st.blobs.clone())
            .unwrap_or_default()
    }

    /// Returns only the SHA-256 hex keys of cached `.cst` blobs without cloning attachment payloads.
    pub fn cached_blob_keys(&self) -> HashSet<String> {
        self.cst_state
            .lock()
            .unwrap()
            .as_ref()
            .map(|st| st.blobs.keys().cloned().collect())
            .unwrap_or_default()
    }

    pub fn update_cst_commit_metadata(
        &self,
        blobs: HashMap<String, crate::storage::cst_format::CstBlobRecord>,
        summary: &crate::storage::cst_format::CstExportSummary,
        inline_cid_count: usize,
    ) {
        let mut guard = self.cst_state.lock().unwrap();
        if let Some(ref mut st) = *guard {
            st.blobs = blobs;
            st.pending_commit = false;
            st.last_error = None;
            st.last_commit_utc = Some(summary.created_at_utc.clone());
            st.last_payload_sha256 = Some(summary.payload_sha256.clone());
            st.last_file_size_bytes = summary.file_size_bytes;
            st.deduplicated_bytes_saved = summary.deduplicated_bytes_saved;
            st.format_version = summary.format_version;
            st.inline_cid_count = inline_cid_count;
            st.pending_delta = crate::storage::cst_format::CstDeltaFrame::default();
            st.full_rewrite_needed = false;
            st.delta_frame_count = 0;
            st.delta_bytes = 0;
        }
    }

    pub fn set_cst_error(&self, err: Option<String>) {
        let mut guard = self.cst_state.lock().unwrap();
        if let Some(ref mut st) = *guard {
            st.last_error = err;
        }
    }

    fn ensure_flusher_started(&self) {
        let mut worker = self.cst_flusher.worker.lock().unwrap();
        if worker.is_some() {
            return;
        }
        // Build a weak-free worker clone holding NO `_flusher_guard` so dropping the last
        // external `MailDatabase` clone reliably triggers shutdown + final synchronous flush.
        let worker_db = Self {
            conn: self.conn.clone(),
            storage_dir: self.storage_dir.clone(),
            effective_storage_dir: self.effective_storage_dir.clone(),
            cst_state: self.cst_state.clone(),
            cst_commit_lock: self.cst_commit_lock.clone(),
            cst_flusher: self.cst_flusher.clone(),
            _flusher_guard: None,
        };
        let flusher = self.cst_flusher.clone();
        let spawned = std::thread::Builder::new()
            .name("celestial-cst-flusher".to_string())
            .spawn(move || loop {
                let should_commit;
                let mut is_shutdown = false;
                {
                    let mut st = flusher.inner.lock().unwrap();
                    loop {
                        if st.shutdown {
                            should_commit = st.dirty;
                            st.dirty = false;
                            st.immediate = false;
                            st.dirty_since = None;
                            is_shutdown = true;
                            break;
                        }
                        if !st.dirty {
                            st = flusher.cv.wait(st).unwrap();
                            continue;
                        }
                        if st.immediate {
                            should_commit = true;
                            st.dirty = false;
                            st.immediate = false;
                            st.dirty_since = None;
                            break;
                        }
                        let age = st
                            .dirty_since
                            .map(|t| t.elapsed())
                            .unwrap_or(Duration::ZERO);
                        let max_wait = Duration::from_millis(CST_MAX_STALE_MS);
                        if age >= max_wait {
                            should_commit = true;
                            st.dirty = false;
                            st.dirty_since = None;
                            break;
                        }
                        let wait_for = Duration::from_millis(CST_DEBOUNCE_MS)
                            .min(max_wait.saturating_sub(age));
                        let (next, res) = flusher.cv.wait_timeout(st, wait_for).unwrap();
                        st = next;
                        if res.timed_out() && st.dirty {
                            should_commit = true;
                            st.dirty = false;
                            st.immediate = false;
                            st.dirty_since = None;
                            break;
                        }
                    }
                }
                if should_commit && worker_db.has_pending_cst_commit() {
                    if let Err(err) = worker_db.commit_cst_now() {
                        let st = flusher.inner.lock().unwrap();
                        if !st.shutdown {
                            // Keep dirty error visible without busy-looping.
                            worker_db.set_cst_error(Some(err));
                        }
                    }
                }
                if is_shutdown {
                    // Double-check `pending_commit` directly in case a mutation raced shutdown.
                    if worker_db.has_pending_cst_commit() {
                        let _ = worker_db.commit_cst_now();
                    }
                    break;
                }
            });
        if let Ok(handle) = spawned {
            *worker = Some(handle);
        }
    }

    fn has_pending_cst_commit(&self) -> bool {
        self.cst_state
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|st| st.pending_commit)
    }

    fn in_cst_batch(&self) -> bool {
        self.cst_state
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|st| st.batch_depth > 0)
    }

    fn schedule_cst_flush(&self, immediate: bool) {
        self.ensure_flusher_started();
        self.cst_flusher.signal(immediate);
    }

    fn queue_cst_delta(&self, delta: crate::storage::cst_format::CstDeltaFrame) -> Result<()> {
        let should_schedule = {
            let mut guard = self.cst_state.lock().unwrap();
            let Some(ref mut st) = *guard else {
                return Ok(());
            };
            st.pending_delta.merge_from(delta);
            st.pending_commit = true;
            st.batch_depth == 0
        };
        if should_schedule {
            self.schedule_cst_flush(false);
        }
        Ok(())
    }

    pub fn mark_cst_mutated(&self) -> Result<()> {
        let should_schedule = {
            let mut guard = self.cst_state.lock().unwrap();
            let Some(ref mut st) = *guard else {
                return Ok(());
            };
            st.full_rewrite_needed = true;
            st.pending_commit = true;
            st.batch_depth == 0
        };
        if should_schedule {
            self.schedule_cst_flush(false);
        }
        Ok(())
    }

    pub fn commit_cst_now(&self) -> std::result::Result<(), String> {
        let _commit_guard = self.cst_commit_lock.lock().unwrap();
        let (path, master_key, key_id, delta_opt, can_append, create_bak) = {
            let mut guard = self.cst_state.lock().unwrap();
            let Some(ref mut st) = *guard else {
                return Ok(());
            };
            let file_size = std::fs::metadata(&st.path)
                .map(|m| m.len())
                .unwrap_or(st.last_file_size_bytes);
            let max_delta = (file_size / 3).max(4 * 1024 * 1024);
            let can_append = !st.full_rewrite_needed
                && !st.pending_delta.is_empty()
                && st.path.is_file()
                && st.delta_frame_count < 200
                && st.delta_bytes < max_delta;
            let delta = if can_append {
                Some(std::mem::take(&mut st.pending_delta))
            } else {
                None
            };
            let create_bak = can_append && st.delta_frame_count == 0;
            (
                st.path.clone(),
                st.master_key,
                st.key_id.clone(),
                delta,
                can_append,
                create_bak,
            )
        };

        if can_append {
            if let Some(delta) = delta_opt {
                match crate::storage::cst_format::append_cst_delta_frame(
                    &path,
                    &delta,
                    &master_key,
                    create_bak,
                ) {
                    Ok(written) => {
                        let mut guard = self.cst_state.lock().unwrap();
                        if let Some(ref mut st) = *guard {
                            st.pending_commit = false;
                            st.last_error = None;
                            st.delta_frame_count += 1;
                            st.delta_bytes = st.delta_bytes.saturating_add(written);
                            st.last_file_size_bytes =
                                std::fs::metadata(&st.path).map(|m| m.len()).unwrap_or(0);
                            st.last_commit_utc = Some(
                                chrono::Utc::now()
                                    .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                            );
                        }
                        return Ok(());
                    }
                    Err(_) => {
                        // Fall through to full atomic snapshot rewrite if delta append fails.
                    }
                }
            }
        }

        match crate::storage::cst_format::commit_runtime_cst(self, &path, &master_key, &key_id) {
            Ok(_) => Ok(()),
            Err(err) => {
                self.set_cst_error(Some(err.clone()));
                Err(err)
            }
        }
    }

    pub fn flush_cst(&self) -> std::result::Result<(), String> {
        {
            let mut st = self.cst_flusher.inner.lock().unwrap();
            st.dirty = false;
            st.immediate = false;
            st.dirty_since = None;
        }
        if self.has_pending_cst_commit() {
            self.commit_cst_now()?;
        }
        Ok(())
    }

    /// Updates `attachments.sha256` without triggering recursive `.cst` commits.
    pub fn backfill_attachment_sha256(&self, updates: &[(String, String)]) -> Result<()> {
        if updates.is_empty() {
            return Ok(());
        }
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "UPDATE attachments SET sha256 = ?1 WHERE id = ?2 AND (sha256 IS NULL OR sha256 != ?1)",
            )?;
            for (att_id, sha) in updates {
                let _ = stmt.execute(params![sha, att_id]);
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn get_attachment_migration_refs(&self) -> Result<Vec<AttachmentMigrationRef>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT a.id, m.account_id, a.local_path, a.sha256,
                    CASE WHEN m.is_draft = 1 OR COALESCE(f.folder_type, '') = 'sent' THEN 1 ELSE 0 END AS is_outgoing
             FROM attachments a
             INNER JOIN messages m ON m.id = a.message_id
             LEFT JOIN folders f ON f.id = m.folder_id",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(AttachmentMigrationRef {
                attachment_id: row.get(0)?,
                account_id: row.get(1)?,
                local_path: row.get(2)?,
                sha256: row.get(3)?,
                is_outgoing: row.get::<_, i32>(4)? != 0,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn update_attachment_migrated_path(
        &self,
        attachment_id: &str,
        local_path: &str,
        sha256: Option<&str>,
    ) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "UPDATE attachments SET local_path = ?1, sha256 = COALESCE(?2, sha256), is_downloaded = 1 WHERE id = ?3",
                params![local_path, sha256, attachment_id],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    /// Creates a verified encrypted `.cst` backup at `dest` without touching the active store.
    pub fn create_cst_backup_to(
        &self,
        dest: &Path,
    ) -> std::result::Result<crate::storage::cst_format::CstExportSummary, String> {
        let _ = self.flush_cst();
        let _commit_guard = self.cst_commit_lock.lock().unwrap();
        let (master_key, key_id) = {
            let guard = self.cst_state.lock().unwrap();
            let Some(ref st) = *guard else {
                return Err("No active .cst store to back up.".to_string());
            };
            (st.master_key, st.key_id.clone())
        };
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create backup directory: {e}"))?;
        }
        let (payload, inline_cids) = crate::storage::cst_format::build_cst_payload_from_db(self)?;
        let summary = crate::storage::cst_format::write_cst_file(
            dest,
            &payload,
            inline_cids,
            &master_key,
            &key_id,
        )?;
        Ok(summary)
    }

    pub fn switch_active_cst_store(
        &self,
        new_storage_dir: Option<&Path>,
        cst_path: &Path,
        master_key: [u8; 32],
        key_id: &str,
        create_new: bool,
    ) -> std::result::Result<crate::storage::cst_format::CstRuntimeInfo, String> {
        let _ = self.flush_cst();
        let _commit_guard = self.cst_commit_lock.lock().unwrap();
        if let Some(dir) = new_storage_dir {
            std::fs::create_dir_all(dir).map_err(|e| {
                format!("Could not create storage directory {}: {e}", dir.display())
            })?;
        }

        if create_new {
            if !crate::storage::cst_format::is_cst_path(cst_path) {
                return Err("Celestial Storage files must use the .cst extension.".to_string());
            }
            if cst_path.exists() {
                return Err(format!(
                    "A .cst storage file already exists at {}. Choose a new filename or open the existing store.",
                    cst_path.display()
                ));
            }
            let empty_payload = crate::storage::cst_format::create_empty_cst_payload();
            let summary = crate::storage::cst_format::write_cst_file(
                cst_path,
                &empty_payload,
                0,
                &master_key,
                key_id,
            )?;
            self.clear_all_tables_for_hydration()
                .map_err(|e| e.to_string())?;
            if let Some(dir) = new_storage_dir {
                self.set_effective_storage_dir(dir.to_path_buf());
            }
            *self.cst_state.lock().unwrap() = Some(CstRuntimeState {
                path: cst_path.to_path_buf(),
                master_key,
                key_id: key_id.to_string(),
                blobs: HashMap::new(),
                batch_depth: 0,
                pending_commit: false,
                last_error: None,
                last_commit_utc: Some(summary.created_at_utc.clone()),
                last_payload_sha256: Some(summary.payload_sha256.clone()),
                last_file_size_bytes: summary.file_size_bytes,
                deduplicated_bytes_saved: 0,
                format_version: summary.format_version,
                inline_cid_count: 0,
                pending_delta: crate::storage::cst_format::CstDeltaFrame::default(),
                full_rewrite_needed: false,
                delta_frame_count: 0,
                delta_bytes: 0,
            });
            return Ok(self.cst_runtime_info());
        }

        // Recover only stale tmp files or missing-primary .cst.bak (never mask existing corrupt .cst)
        let _ = crate::storage::cst_format::recover_interrupted_cst_writes(cst_path, &master_key);

        if cst_path.exists() {
            // Single-pass read + decrypt + JSON parse + delta replay + blob SHA-256 verification.
            let (header, payload, validation, delta_frame_count, delta_bytes) =
                crate::storage::cst_format::read_and_validate_cst_file_with_stats(
                    cst_path,
                    &master_key,
                )?;
            if !validation.valid {
                return Err(format!(
                    "Corrupt .cst store at {}: {} corrupted blob(s), {} missing blob(s).",
                    cst_path.display(),
                    validation.corrupted_blobs.len(),
                    validation.missing_blobs.len()
                ));
            }
            if let Some(dir) = new_storage_dir {
                self.set_effective_storage_dir(dir.to_path_buf());
            }
            self.apply_cst_payload(&payload, true)?;
            // Auto-heal any out-of-sync FTS rows on open so diagnostics stay exact.
            {
                let conn = self.conn.lock().unwrap();
                let _ = conn.execute(
                    "INSERT INTO messages_fts (id, subject, snippet, body_text, sender_name, sender_address)
                     SELECT m.id, m.subject, m.snippet, m.body_text, m.sender_name, m.sender_address
                     FROM messages m
                     WHERE NOT EXISTS (SELECT 1 FROM messages_fts f WHERE f.id = m.id)",
                    [],
                );
            }
            let inline_cid_count: usize =
                payload.messages.iter().map(|m| m.inline_cids.len()).sum();
            let file_size_bytes = std::fs::metadata(cst_path).map(|m| m.len()).unwrap_or(0);
            *self.cst_state.lock().unwrap() = Some(CstRuntimeState {
                path: cst_path.to_path_buf(),
                master_key,
                key_id: key_id.to_string(),
                blobs: payload.blobs,
                batch_depth: 0,
                pending_commit: false,
                last_error: None,
                last_commit_utc: Some(header.created_at_utc),
                last_payload_sha256: Some(header.payload_sha256),
                last_file_size_bytes: file_size_bytes,
                deduplicated_bytes_saved: header.deduplicated_bytes_saved,
                format_version: header.format_version,
                inline_cid_count,
                pending_delta: crate::storage::cst_format::CstDeltaFrame::default(),
                full_rewrite_needed: false,
                delta_frame_count,
                delta_bytes,
            });
            self.ensure_flusher_started();
            let _ = self.materialize_missing_attachments();
            Ok(self.cst_runtime_info())
        } else {
            let empty_payload = crate::storage::cst_format::create_empty_cst_payload();
            let summary = crate::storage::cst_format::write_cst_file(
                cst_path,
                &empty_payload,
                0,
                &master_key,
                key_id,
            )?;
            self.clear_all_tables_for_hydration()
                .map_err(|e| e.to_string())?;
            if let Some(dir) = new_storage_dir {
                self.set_effective_storage_dir(dir.to_path_buf());
            }
            *self.cst_state.lock().unwrap() = Some(CstRuntimeState {
                path: cst_path.to_path_buf(),
                master_key,
                key_id: key_id.to_string(),
                blobs: HashMap::new(),
                batch_depth: 0,
                pending_commit: false,
                last_error: None,
                last_commit_utc: Some(summary.created_at_utc),
                last_payload_sha256: Some(summary.payload_sha256),
                last_file_size_bytes: summary.file_size_bytes,
                deduplicated_bytes_saved: 0,
                format_version: summary.format_version,
                inline_cid_count: 0,
                pending_delta: crate::storage::cst_format::CstDeltaFrame::default(),
                full_rewrite_needed: false,
                delta_frame_count: 0,
                delta_bytes: 0,
            });
            Ok(self.cst_runtime_info())
        }
    }

    pub fn cst_runtime_info(&self) -> crate::storage::cst_format::CstRuntimeInfo {
        let storage_root = self.effective_storage_dir();
        let manifest_path = storage_root
            .join("Data")
            .join(".cst_migration_manifest.json");
        let (legacy_preserved, legacy_path, backup_path) = if manifest_path.is_file() {
            if let Ok(raw) = std::fs::read_to_string(&manifest_path) {
                if let Ok(m) =
                    serde_json::from_str::<crate::storage::cst_format::CstMigrationManifest>(&raw)
                {
                    (
                        m.source_preserved,
                        Some(m.legacy_sqlite_path),
                        Some(m.backup_sqlite_path),
                    )
                } else {
                    (false, None, None)
                }
            } else {
                (false, None, None)
            }
        } else {
            let legacy_db = storage_root.join("Data").join("celestial_mail.db");
            if legacy_db.is_file() {
                (true, Some(legacy_db.to_string_lossy().to_string()), None)
            } else {
                (false, None, None)
            }
        };

        let (
            stored_messages,
            all_mail_messages,
            fts_indexed_messages,
            attachment_count,
            downloaded_attachment_count,
        ) = {
            let conn = self.conn.lock().unwrap();
            let stored: usize = conn
                .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get::<_, i64>(0))
                .unwrap_or(0) as usize;
            let all_mail: usize = conn
                .query_row(
                    "SELECT COUNT(*) FROM messages m LEFT JOIN folders f ON f.id = m.folder_id
                     WHERE COALESCE(f.folder_type, '') NOT IN ('trash', 'spam')",
                    [],
                    |r| r.get::<_, i64>(0),
                )
                .unwrap_or(0) as usize;
            let fts: usize = conn
                .query_row("SELECT COUNT(*) FROM messages_fts", [], |r| {
                    r.get::<_, i64>(0)
                })
                .unwrap_or(0) as usize;
            let att_total: usize = conn
                .query_row("SELECT COUNT(*) FROM attachments", [], |r| {
                    r.get::<_, i64>(0)
                })
                .unwrap_or(0) as usize;
            let att_dl: usize = conn
                .query_row(
                    "SELECT COUNT(*) FROM attachments WHERE is_downloaded = 1",
                    [],
                    |r| r.get::<_, i64>(0),
                )
                .unwrap_or(0) as usize;
            (stored, all_mail, fts, att_total, att_dl)
        };
        let pending_index_messages = stored_messages.saturating_sub(fts_indexed_messages);
        let index_in_sync = stored_messages == fts_indexed_messages;
        let guard = self.cst_state.lock().unwrap();
        if let Some(ref st) = *guard {
            let file_size = std::fs::metadata(&st.path)
                .map(|m| m.len())
                .unwrap_or(st.last_file_size_bytes);
            let attachment_storage_bytes: u64 = st
                .blobs
                .values()
                .fold(0u64, |acc, b| acc.saturating_add(b.size_bytes));
            crate::storage::cst_format::CstRuntimeInfo {
                cst_active: true,
                active_cst_path: Some(st.path.to_string_lossy().to_string()),
                storage_dir: storage_root.to_string_lossy().to_string(),
                format_version: st.format_version,
                cipher: "ChaCha20-Poly1305".to_string(),
                key_id: st.key_id.clone(),
                verified: st.last_error.is_none() && st.path.is_file() && index_in_sync,
                last_commit_utc: st.last_commit_utc.clone(),
                last_payload_sha256: st.last_payload_sha256.clone(),
                file_size_bytes: file_size,
                message_count: stored_messages,
                stored_messages,
                all_mail_messages,
                fts_indexed_messages,
                pending_index_messages,
                index_in_sync,
                attachment_count,
                downloaded_attachment_count,
                inline_cid_count: st.inline_cid_count,
                unique_blob_count: st.blobs.len(),
                attachment_storage_bytes,
                deduplicated_bytes_saved: st.deduplicated_bytes_saved,
                delta_frame_count: st.delta_frame_count,
                delta_bytes: st.delta_bytes,
                legacy_sqlite_preserved: legacy_preserved,
                legacy_sqlite_path: legacy_path,
                pre_migration_backup_path: backup_path,
                last_error: st.last_error.clone(),
            }
        } else {
            crate::storage::cst_format::CstRuntimeInfo {
                cst_active: false,
                active_cst_path: None,
                storage_dir: storage_root.to_string_lossy().to_string(),
                format_version: 0,
                cipher: "SQLite".to_string(),
                key_id: String::new(),
                verified: false,
                last_commit_utc: None,
                last_payload_sha256: None,
                file_size_bytes: 0,
                message_count: stored_messages,
                stored_messages,
                all_mail_messages,
                fts_indexed_messages,
                pending_index_messages,
                index_in_sync,
                attachment_count,
                downloaded_attachment_count,
                inline_cid_count: 0,
                unique_blob_count: 0,
                attachment_storage_bytes: 0,
                deduplicated_bytes_saved: 0,
                delta_frame_count: 0,
                delta_bytes: 0,
                legacy_sqlite_preserved: legacy_preserved,
                legacy_sqlite_path: legacy_path,
                pre_migration_backup_path: backup_path,
                last_error: None,
            }
        }
    }

    pub fn read_attachment_bytes(
        &self,
        attachment_id: &str,
    ) -> std::result::Result<(String, String, Vec<u8>), String> {
        let row: (String, String, Option<String>, Option<String>) = {
            let conn = self.conn.lock().unwrap();
            conn.query_row(
                "SELECT filename, content_type, local_path, sha256 FROM attachments WHERE id = ?1",
                params![attachment_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .map_err(|e| format!("Attachment '{attachment_id}' not found: {e}"))?
        };
        let (filename, content_type, local_path, sha_opt) = row;
        if let Some(ref sha) = sha_opt {
            if let Some(blob) = self.cached_blobs_snapshot().get(sha) {
                if let Ok(bytes) = BASE64.decode(&blob.data_base64) {
                    return Ok((filename, content_type, bytes));
                }
            }
        }
        if let Some(ref lp) = local_path {
            let p = Path::new(lp);
            if p.is_file() {
                let bytes = std::fs::read(p)
                    .map_err(|e| format!("Failed reading attachment '{lp}': {e}"))?;
                return Ok((filename, content_type, bytes));
            }
        }
        Err(format!(
            "Attachment '{filename}' payload is not available in .cst blobs or on disk."
        ))
    }

    pub fn materialize_missing_attachments(&self) -> std::result::Result<usize, String> {
        let blobs = self.cached_blobs_snapshot();
        if blobs.is_empty() {
            return Ok(0);
        }
        let rows: Vec<(String, String, String, Option<String>, bool, Option<String>)> = {
            let conn = self.conn.lock().unwrap();
            let mut stmt = conn
                .prepare(
                    "SELECT id, message_id, filename, local_path, is_downloaded, sha256 FROM attachments",
                )
                .map_err(|e| e.to_string())?;
            let iter = stmt
                .query_map([], |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get::<_, i32>(4)? == 1,
                        r.get(5)?,
                    ))
                })
                .map_err(|e| e.to_string())?;
            iter.collect::<std::result::Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?
        };

        let root = self.effective_storage_dir();
        let mut materialized = 0usize;
        for (att_id, msg_id, filename, local_path, is_downloaded, sha_opt) in rows {
            let already_on_disk = local_path
                .as_deref()
                .map(Path::new)
                .is_some_and(|p| p.is_file());
            if already_on_disk || !is_downloaded {
                continue;
            }
            if let Some(ref sha) = sha_opt {
                if let Some(blob) = blobs.get(sha) {
                    if let Ok(bytes) = BASE64.decode(&blob.data_base64) {
                        if let Ok(saved_path) =
                            crate::attachments::attachment_manager::AttachmentManager::save_attachment(
                                &root, &msg_id, &att_id, &filename, &bytes,
                            )
                        {
                            let conn = self.conn.lock().unwrap();
                            let _ = conn.execute(
                                "UPDATE attachments SET local_path = ?1, is_downloaded = 1 WHERE id = ?2",
                                params![saved_path, att_id],
                            );
                            materialized += 1;
                        }
                    }
                }
            }
        }
        Ok(materialized)
    }

    pub fn clear_all_tables_for_hydration(&self) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute_batch(
            "DELETE FROM message_tags;
             DELETE FROM attachments;
             DELETE FROM rule_executions;
             DELETE FROM rule_execution_logs;
             DELETE FROM workflow_executions;
             DELETE FROM workflows;
             DELETE FROM saved_searches;
             DELETE FROM email_templates;
             DELETE FROM email_signatures;
             DELETE FROM contact_groups;
             DELETE FROM account_identities;
             DELETE FROM outbox;
             DELETE FROM sync_state;
             DELETE FROM sync_diagnostics;
             DELETE FROM account_sync_status;
             DELETE FROM messages_fts;
             DELETE FROM messages;
             DELETE FROM folders;
             DELETE FROM tags;
             DELETE FROM mail_rules;
             DELETE FROM contacts;
             DELETE FROM calendar_events;
             DELETE FROM calendars;
             DELETE FROM tasks;
             DELETE FROM settings;
             DELETE FROM accounts;
             INSERT OR IGNORE INTO calendars (id, account_id, name, color, is_visible)
             VALUES ('cal_default_personal', NULL, 'Personal', '#38BDF8', 1);",
        )?;
        Ok(())
    }

    pub fn apply_cst_payload(
        &self,
        payload: &crate::storage::cst_format::CstStorePayload,
        replace_existing: bool,
    ) -> std::result::Result<(), String> {
        let _batch = self.begin_cst_batch();
        if replace_existing {
            self.clear_all_tables_for_hydration()
                .map_err(|e| e.to_string())?;
        }

        // Insert accounts carefully without INSERT OR REPLACE cascade wipes on merge
        {
            let conn = self.conn.lock().unwrap();
            for acc in &payload.accounts {
                let exists: bool = conn
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM accounts WHERE id = ?1)",
                        params![acc.id],
                        |r| r.get(0),
                    )
                    .unwrap_or(false);
                if !exists {
                    conn.execute(
                        "INSERT INTO accounts (
                            id, email, display_name, provider_type, incoming_protocol, auth_mode,
                            imap_host, imap_port, imap_ssl, smtp_host, smtp_port, smtp_ssl,
                            is_active, created_at,
                            incoming_username, incoming_security, smtp_username, smtp_security,
                            smtp_auth_mode, leave_on_server, oauth_config_json
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)",
                        params![
                            acc.id,
                            acc.email,
                            acc.display_name,
                            acc.provider_type,
                            acc.incoming_protocol,
                            acc.auth_mode,
                            acc.imap_host,
                            acc.imap_port,
                            acc.imap_ssl as i32,
                            acc.smtp_host,
                            acc.smtp_port,
                            acc.smtp_ssl as i32,
                            acc.is_active as i32,
                            acc.created_at,
                            acc.incoming_username,
                            acc.incoming_security,
                            acc.smtp_username,
                            acc.smtp_security,
                            acc.smtp_auth_mode,
                            acc.leave_on_server as i32,
                            acc.oauth_config_json,
                        ],
                    )
                    .map_err(|e| e.to_string())?;
                    let _ = conn.execute(
                        "INSERT OR IGNORE INTO account_sync_status (account_id, last_sync_time, sync_status)
                         VALUES (?1, 0, 'not_connected')",
                        params![acc.id],
                    );
                }
            }
            for st in &payload.account_sync_status {
                let _ = conn.execute(
                    "INSERT OR REPLACE INTO account_sync_status
                     (account_id, last_sync_time, sync_status, last_error, messages_retrieved, messages_updated, last_successful_sync_time)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        st.account_id,
                        st.last_sync_time,
                        st.sync_status,
                        st.last_error,
                        st.messages_retrieved,
                        st.messages_updated,
                        st.last_sync_time
                    ],
                );
            }
            for folder in &payload.folders {
                let _ = conn.execute(
                    "INSERT OR IGNORE INTO folders
                     (id, account_id, name, server_path, folder_type, total_count, unread_count, parent_id, is_favorite, is_local_only, sort_order)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                    params![
                        folder.id,
                        folder.account_id,
                        folder.name,
                        folder.server_path,
                        folder.folder_type,
                        folder.total_count,
                        folder.unread_count,
                        folder.parent_id,
                        folder.is_favorite as i32,
                        folder.is_local_only as i32,
                        folder.sort_order
                    ],
                );
            }
            for ss in &payload.sync_state {
                let _ = conn.execute(
                    "INSERT OR REPLACE INTO sync_state
                     (account_id, folder_id, highest_uid, uid_validity, last_sync_time, backfill_cursor_uid)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        ss.account_id,
                        ss.folder_id,
                        ss.highest_uid,
                        ss.uid_validity,
                        ss.last_sync_time,
                        ss.backfill_cursor_uid
                    ],
                );
            }
            for tag in &payload.tags {
                conn.execute(
                    "INSERT OR REPLACE INTO tags (id, name, color, is_system) VALUES (?1, ?2, ?3, ?4)",
                    params![tag.id, tag.name, tag.color, tag.is_system as i32],
                )
                .map_err(|e| e.to_string())?;
            }
        }

        let mut seen_ids: HashSet<String> = HashSet::new();
        let mut seen_imap_uids: HashSet<(String, String, u32)> = HashSet::new();
        let mut seen_pop_uidls: HashSet<(String, String)> = HashSet::new();
        let mut restored_messages = Vec::with_capacity(payload.messages.len());
        let mut att_extras: Vec<(String, Option<String>, bool, Option<String>)> = Vec::new();
        let mut msg_tags: Vec<(String, String)> = Vec::new();
        let root_dir = self.effective_storage_dir();

        for entry in &payload.messages {
            let mut msg = entry.message.clone();
            if !seen_ids.insert(msg.id.clone()) {
                continue;
            }
            if !replace_existing {
                if let Some(ref uidl) = msg.server_uidl {
                    if !uidl.is_empty()
                        && !seen_pop_uidls.insert((msg.account_id.clone(), uidl.clone()))
                    {
                        continue;
                    }
                } else if msg.server_uid > 0
                    && !seen_imap_uids.insert((
                        msg.account_id.clone(),
                        msg.folder_id.clone(),
                        msg.server_uid,
                    ))
                {
                    continue;
                }
                if self
                    .message_conflict_exists(&msg)
                    .map_err(|e| e.to_string())?
                {
                    continue;
                }
            }

            let mut updated_atts = Vec::with_capacity(msg.attachments.len());
            for att in &msg.attachments {
                let mut att_copy = att.clone();
                if let Some(meta) = entry.attachment_refs.iter().find(|r| r.id == att.id) {
                    if let Some(ref sha) = meta.blob_sha256 {
                        if let Some(blob) = payload.blobs.get(sha) {
                            if let Ok(bytes) = BASE64.decode(&blob.data_base64) {
                                if let Ok(saved_path) =
                                    crate::attachments::attachment_manager::AttachmentManager::save_attachment(
                                        &root_dir,
                                        &msg.id,
                                        &att.id,
                                        &att.filename,
                                        &bytes,
                                    )
                                {
                                    att_copy.local_path = Some(saved_path);
                                    att_copy.is_downloaded = true;
                                }
                            }
                        }
                    }
                    att_extras.push((
                        att.id.clone(),
                        meta.content_id.clone(),
                        meta.is_inline,
                        meta.blob_sha256.clone(),
                    ));
                }
                updated_atts.push(att_copy);
            }
            for tid in &msg.tag_ids {
                msg_tags.push((msg.id.clone(), tid.clone()));
            }
            msg.attachments = updated_atts;
            restored_messages.push(msg);
        }

        if !restored_messages.is_empty() {
            let conn = self.conn.lock().unwrap();
            let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
            {
                let mut upsert_stmt = tx
                    .prepare_cached(
                        "INSERT INTO messages (
                            id, account_id, folder_id, server_uid, server_uidl, sender_name, sender_address,
                            to_recipients, cc_recipients, bcc_recipients, subject, snippet,
                            body_text, body_html, timestamp, is_read, is_starred, is_important,
                            is_draft, has_attachments, size_bytes
                        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)
                        ON CONFLICT(id) DO UPDATE SET
                            folder_id = excluded.folder_id,
                            sender_name = excluded.sender_name,
                            sender_address = excluded.sender_address,
                            to_recipients = excluded.to_recipients,
                            cc_recipients = excluded.cc_recipients,
                            bcc_recipients = excluded.bcc_recipients,
                            subject = excluded.subject,
                            snippet = excluded.snippet,
                            body_text = excluded.body_text,
                            body_html = excluded.body_html,
                            timestamp = excluded.timestamp,
                            is_read = excluded.is_read,
                            is_starred = excluded.is_starred,
                            is_important = excluded.is_important,
                            is_draft = excluded.is_draft,
                            has_attachments = excluded.has_attachments,
                            size_bytes = excluded.size_bytes",
                    )
                    .map_err(|e| e.to_string())?;
                let mut att_stmt = tx
                    .prepare_cached(
                        "INSERT OR IGNORE INTO attachments (id, message_id, filename, content_type, size_bytes, local_path, is_downloaded)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    )
                    .map_err(|e| e.to_string())?;
                let mut fts_del = tx
                    .prepare_cached("DELETE FROM messages_fts WHERE id = ?1")
                    .map_err(|e| e.to_string())?;
                let mut fts_ins = tx
                    .prepare_cached(
                        "INSERT INTO messages_fts (id, subject, snippet, body_text, sender_name, sender_address)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    )
                    .map_err(|e| e.to_string())?;

                for msg in &restored_messages {
                    let to_json = serde_json::to_string(&msg.to_recipients).unwrap_or_default();
                    let cc_json = serde_json::to_string(&msg.cc_recipients).unwrap_or_default();
                    let bcc_json = serde_json::to_string(&msg.bcc_recipients).unwrap_or_default();
                    upsert_stmt
                        .execute(params![
                            msg.id,
                            msg.account_id,
                            msg.folder_id,
                            msg.server_uid,
                            msg.server_uidl,
                            msg.sender_name,
                            msg.sender_address,
                            to_json,
                            cc_json,
                            bcc_json,
                            msg.subject,
                            msg.snippet,
                            msg.body_text,
                            msg.body_html,
                            msg.timestamp,
                            msg.is_read as i32,
                            msg.is_starred as i32,
                            msg.is_important as i32,
                            msg.is_draft as i32,
                            msg.has_attachments as i32,
                            msg.size_bytes as i64
                        ])
                        .map_err(|e| e.to_string())?;
                    for att in &msg.attachments {
                        att_stmt
                            .execute(params![
                                att.id,
                                att.message_id,
                                att.filename,
                                att.content_type,
                                att.size_bytes as i64,
                                att.local_path,
                                att.is_downloaded as i32
                            ])
                            .map_err(|e| e.to_string())?;
                    }
                    let _ = fts_del.execute(params![msg.id]);
                    let _ = fts_ins.execute(params![
                        msg.id,
                        msg.subject,
                        msg.snippet,
                        msg.body_text,
                        msg.sender_name,
                        msg.sender_address
                    ]);
                }
            }
            tx.commit().map_err(|e| e.to_string())?;
        }

        {
            let conn = self.conn.lock().unwrap();
            for (att_id, content_id, is_inline, sha256) in att_extras {
                let _ = conn.execute(
                    "UPDATE attachments SET content_id = ?1, is_inline = ?2, sha256 = ?3 WHERE id = ?4",
                    params![content_id, is_inline as i32, sha256, att_id],
                );
            }
            for (mid, tid) in msg_tags {
                let _ = conn.execute(
                    "INSERT OR IGNORE INTO message_tags (message_id, tag_id) VALUES (?1, ?2)",
                    params![mid, tid],
                );
            }
            for meta in &payload.message_meta {
                let _ = conn.execute(
                    "UPDATE messages SET
                        category = ?1,
                        category_overridden = ?2,
                        is_pinned = ?3,
                        snoozed_until = ?4,
                        thread_id = ?5,
                        message_id_hdr = ?6,
                        in_reply_to = ?7,
                        list_id = ?8,
                        spam_status = ?9,
                        raw_headers = ?10
                     WHERE id = ?11",
                    params![
                        meta.category,
                        meta.category_overridden as i32,
                        meta.is_pinned as i32,
                        meta.snoozed_until,
                        meta.thread_id,
                        meta.message_id_hdr,
                        meta.in_reply_to,
                        meta.list_id,
                        meta.spam_status,
                        meta.raw_headers,
                        meta.message_id
                    ],
                );
            }
            for ob in &payload.outbox {
                let to_j = serde_json::to_string(&ob.to_recipients).unwrap_or_default();
                let cc_j = serde_json::to_string(&ob.cc_recipients).unwrap_or_default();
                let bcc_j = serde_json::to_string(&ob.bcc_recipients).unwrap_or_default();
                let _ = conn.execute(
                    "INSERT OR REPLACE INTO outbox
                     (id, account_id, to_recipients, cc_recipients, bcc_recipients, subject, body_text, body_html, attachments_json, status, error_message, created_at, scheduled_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                    params![
                        ob.id, ob.account_id, to_j, cc_j, bcc_j, ob.subject, ob.body_text, ob.body_html,
                        ob.attachments_json, ob.status, ob.error_message, ob.created_at, ob.scheduled_at
                    ],
                );
            }
            for rule in &payload.rules {
                let cond_j =
                    serde_json::to_string(&rule.conditions).unwrap_or_else(|_| "[]".to_string());
                let grp_j = serde_json::to_string(&rule.condition_groups)
                    .unwrap_or_else(|_| "[]".to_string());
                let act_j =
                    serde_json::to_string(&rule.actions).unwrap_or_else(|_| "[]".to_string());
                let _ = conn.execute(
                    "INSERT OR REPLACE INTO mail_rules
                     (id, name, enabled, priority, match_mode, conditions_json, condition_groups_json, actions_json, stop_processing, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                    params![
                        rule.id, rule.name, rule.enabled as i32, rule.priority, rule.match_mode,
                        cond_j, grp_j, act_j, rule.stop_processing as i32, rule.created_at, rule.updated_at
                    ],
                );
            }
            for re in &payload.rule_executions {
                let _ = conn.execute(
                    "INSERT OR IGNORE INTO rule_executions (message_id, rule_id, applied_at) VALUES (?1, ?2, ?3)",
                    params![re.message_id, re.rule_id, re.applied_at],
                );
            }
            for log in &payload.rule_execution_logs {
                let act_j =
                    serde_json::to_string(&log.actions_taken).unwrap_or_else(|_| "[]".to_string());
                let _ = conn.execute(
                    "INSERT INTO rule_execution_logs (rule_id, rule_name, message_id, matched, actions_taken_json, explanation, executed_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![log.rule_id, log.rule_name, log.message_id, log.matched as i32, act_j, log.explanation, log.executed_at],
                );
            }
            for wf in &payload.workflows {
                let steps_j = serde_json::to_string(&wf.steps).unwrap_or_else(|_| "[]".to_string());
                let _ = conn.execute(
                    "INSERT OR REPLACE INTO workflows (id, name, description, enabled, trigger_type, trigger_config_json, steps_json, retry_max, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                    params![
                        wf.id, wf.name, wf.description, wf.enabled as i32, wf.trigger_type,
                        wf.trigger_config_json, steps_j, wf.retry_max as i64, wf.created_at, wf.updated_at
                    ],
                );
            }
            for wfe in &payload.workflow_executions {
                let logs_j = serde_json::to_string(&wfe.logs).unwrap_or_else(|_| "[]".to_string());
                let _ = conn.execute(
                    "INSERT OR REPLACE INTO workflow_executions
                     (id, workflow_id, workflow_name, message_id, status, current_step, logs_json, retry_count, pending_approval_step, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                    params![
                        wfe.id, wfe.workflow_id, wfe.workflow_name, wfe.message_id, wfe.status,
                        wfe.current_step as i64, logs_j, wfe.retry_count as i64, wfe.pending_approval_step,
                        wfe.created_at, wfe.updated_at
                    ],
                );
            }
            for c in &payload.contacts {
                let _ = conn.execute(
                    "INSERT OR REPLACE INTO contacts
                     (id, account_id, remote_id, etag, display_name, email, phone, company, notes, photo_path, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                    params![
                        c.id, c.account_id, c.remote_id, c.etag, c.display_name, c.email,
                        c.phone, c.company, c.notes, c.photo_path, c.created_at, c.updated_at
                    ],
                );
            }
            for cg in &payload.contact_groups {
                let members_j =
                    serde_json::to_string(&cg.member_ids).unwrap_or_else(|_| "[]".to_string());
                let _ = conn.execute(
                    "INSERT OR REPLACE INTO contact_groups (id, name, description, member_ids_json, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![cg.id, cg.name, cg.description, members_j, cg.created_at],
                );
            }
            for cal in &payload.calendars {
                let _ = conn.execute(
                    "INSERT OR REPLACE INTO calendars (id, account_id, name, color, is_visible) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![cal.id, cal.account_id, cal.name, cal.color, cal.is_visible as i32],
                );
            }
            for ev in &payload.events {
                let _ = conn.execute(
                    "INSERT OR REPLACE INTO calendar_events
                     (id, calendar_id, title, description, location, start_time, end_time, is_all_day, color, recurrence_rule, reminders, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                    params![
                        ev.id, ev.calendar_id, ev.title, ev.description, ev.location, ev.start_time,
                        ev.end_time, ev.is_all_day as i32, ev.color, ev.recurrence_rule, ev.reminders,
                        ev.created_at, ev.updated_at
                    ],
                );
            }
            for t in &payload.tasks {
                let _ = conn.execute(
                    "INSERT OR REPLACE INTO tasks
                     (id, list_name, title, notes, due_date, priority, reminder, is_completed, subtasks_json, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                    params![
                        t.id, t.list_name, t.title, t.notes, t.due_date, t.priority,
                        t.reminder, t.is_completed as i32, t.subtasks_json, t.created_at, t.updated_at
                    ],
                );
            }
            for id_rec in &payload.account_identities {
                let _ = conn.execute(
                    "INSERT OR REPLACE INTO account_identities
                     (id, account_id, display_name, email, reply_to, signature, is_default, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![
                        id_rec.id, id_rec.account_id, id_rec.display_name, id_rec.email,
                        id_rec.reply_to, id_rec.signature, id_rec.is_default as i32, id_rec.created_at
                    ],
                );
            }
            for ss in &payload.saved_searches {
                let _ = conn.execute(
                    "INSERT OR REPLACE INTO saved_searches (id, name, query_json, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![ss.id, ss.name, ss.query_json, ss.created_at, ss.updated_at],
                );
            }
            for tpl in &payload.email_templates {
                let _ = conn.execute(
                    "INSERT OR REPLACE INTO email_templates (id, name, subject, body_text, body_html, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![tpl.id, tpl.name, tpl.subject, tpl.body_text, tpl.body_html, tpl.created_at, tpl.updated_at],
                );
            }
            for sig in &payload.email_signatures {
                let _ = conn.execute(
                    "INSERT OR REPLACE INTO email_signatures (id, account_id, name, content_text, content_html, is_default, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![sig.id, sig.account_id, sig.name, sig.content_text, sig.content_html, sig.is_default as i32, sig.created_at],
                );
            }
            for diag in &payload.sync_diagnostics {
                let errors_json =
                    serde_json::to_string(&diag.errors).unwrap_or_else(|_| "[]".to_string());
                let _ = conn.execute(
                    "INSERT INTO sync_diagnostics (
                        account_id, account_name, account_email, started_at_ms, completed_at_ms,
                        status, messages_discovered, messages_downloaded, messages_skipped,
                        messages_failed, failed_operation, errors_json
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                    params![
                        diag.account_id,
                        diag.account_name,
                        diag.account_email,
                        diag.started_at_ms,
                        diag.completed_at_ms,
                        diag.status,
                        diag.messages_discovered,
                        diag.messages_downloaded,
                        diag.messages_skipped,
                        diag.messages_failed,
                        diag.failed_operation,
                        errors_json
                    ],
                );
            }
            for (k, v) in &payload.settings {
                let _ = conn.execute(
                    "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
                    params![k, v],
                );
            }
        }
        Ok(())
    }

    pub fn get_all_account_sync_statuses(&self) -> Result<Vec<AccountSyncStatusRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT account_id, last_sync_time, sync_status, last_error, messages_retrieved, messages_updated
             FROM account_sync_status",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(AccountSyncStatusRecord {
                account_id: r.get(0)?,
                last_sync_time: r.get(1)?,
                sync_status: r.get(2)?,
                last_error: r.get(3)?,
                messages_retrieved: r.get::<_, i64>(4)? as u32,
                messages_updated: r.get::<_, i64>(5)? as u32,
            })
        })?;
        rows.collect()
    }

    pub fn get_all_sync_states(&self) -> Result<Vec<SyncStateRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT account_id, folder_id, highest_uid, uid_validity, last_sync_time, COALESCE(backfill_cursor_uid, 0)
             FROM sync_state",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(SyncStateRecord {
                account_id: r.get(0)?,
                folder_id: r.get(1)?,
                highest_uid: r.get(2)?,
                uid_validity: r.get(3)?,
                last_sync_time: r.get(4)?,
                backfill_cursor_uid: r.get(5)?,
            })
        })?;
        rows.collect()
    }

    pub fn get_all_outbox(&self) -> Result<Vec<OutboxMessageRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, account_id, to_recipients, cc_recipients, bcc_recipients, subject, body_text, body_html, attachments_json, status, error_message, created_at, scheduled_at
             FROM outbox",
        )?;
        let rows = stmt.query_map([], |row| {
            let to_json: String = row.get(2)?;
            let cc_json: String = row.get(3)?;
            let bcc_json: String = row.get(4)?;
            Ok(OutboxMessageRecord {
                id: row.get(0)?,
                account_id: row.get(1)?,
                to_recipients: serde_json::from_str(&to_json).unwrap_or_default(),
                cc_recipients: serde_json::from_str(&cc_json).unwrap_or_default(),
                bcc_recipients: serde_json::from_str(&bcc_json).unwrap_or_default(),
                subject: row.get(5)?,
                body_text: row.get(6)?,
                body_html: row.get(7)?,
                attachments_json: row.get(8)?,
                status: row.get(9)?,
                error_message: row.get(10)?,
                created_at: row.get(11)?,
                scheduled_at: row.get(12)?,
            })
        })?;
        rows.collect()
    }

    pub fn get_all_account_identities(&self) -> Result<Vec<AccountIdentityRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, account_id, display_name, email, reply_to, signature, is_default, created_at FROM account_identities",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(AccountIdentityRecord {
                id: r.get(0)?,
                account_id: r.get(1)?,
                display_name: r.get(2)?,
                email: r.get(3)?,
                reply_to: r.get(4)?,
                signature: r.get(5)?,
                is_default: r.get::<_, i32>(6)? != 0,
                created_at: r.get(7)?,
            })
        })?;
        rows.collect()
    }

    pub fn get_all_rule_executions(&self) -> Result<Vec<CstRuleExecutionRef>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT message_id, rule_id, applied_at FROM rule_executions")?;
        let rows = stmt.query_map([], |r| {
            Ok(CstRuleExecutionRef {
                message_id: r.get(0)?,
                rule_id: r.get(1)?,
                applied_at: r.get(2)?,
            })
        })?;
        rows.collect()
    }

    pub fn get_all_message_extended_rows(&self) -> Result<Vec<CstMessageExtendedRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, COALESCE(category, 'primary'), COALESCE(category_overridden, 0),
                    COALESCE(is_pinned, 0), snoozed_until, thread_id, message_id_hdr,
                    in_reply_to, list_id, COALESCE(spam_status, 'clean'), raw_headers
             FROM messages",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(CstMessageExtendedRow {
                message_id: r.get(0)?,
                category: r.get(1)?,
                category_overridden: r.get::<_, i32>(2)? != 0,
                is_pinned: r.get::<_, i32>(3)? != 0,
                snoozed_until: r.get(4)?,
                thread_id: r.get(5)?,
                message_id_hdr: r.get(6)?,
                in_reply_to: r.get(7)?,
                list_id: r.get(8)?,
                spam_status: r.get(9)?,
                raw_headers: r.get(10)?,
            })
        })?;
        rows.collect()
    }

    pub fn get_all_attachment_extended_rows(&self) -> Result<Vec<CstAttachmentExtendedRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT id, content_id, COALESCE(is_inline, 0), sha256 FROM attachments")?;
        let rows = stmt.query_map([], |r| {
            Ok(CstAttachmentExtendedRow {
                attachment_id: r.get(0)?,
                content_id: r.get(1)?,
                is_inline: r.get::<_, i32>(2)? != 0,
                sha256: r.get(3)?,
            })
        })?;
        rows.collect()
    }

    pub fn close_for_testing(&self) -> Result<()> {
        let mut connection = self
            .conn
            .lock()
            .map_err(|_| rusqlite::Error::InvalidQuery)?;
        let replacement = Connection::open_in_memory()?;
        let current = std::mem::replace(&mut *connection, replacement);
        current.close().map_err(|(_, error)| error)
    }

    pub fn backup_to<P: AsRef<Path>>(&self, destination: P) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.backup(DatabaseName::Main, destination, None)
    }

    pub fn restore_from<P: AsRef<Path>>(&self, source: P) -> Result<()> {
        {
            let mut conn = self.conn.lock().unwrap();
            conn.restore(DatabaseName::Main, source, None::<fn(Progress)>)?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn integrity_check(&self) -> Result<String> {
        let conn = self.conn.lock().unwrap();
        conn.query_row("PRAGMA integrity_check", [], |row| row.get(0))
    }

    pub fn message_count(&self) -> Result<u64> {
        let conn = self.conn.lock().unwrap();
        conn.query_row("SELECT COUNT(*) FROM messages", [], |row| row.get(0))
    }

    pub fn folder_message_count(&self, account_id: &str, folder_id: &str) -> Result<u32> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT COUNT(*) FROM messages WHERE account_id = ?1 AND folder_id = ?2",
            params![account_id, folder_id],
            |row| row.get::<_, i64>(0),
        )
        .map(|n| n.max(0) as u32)
    }

    pub fn get_cleanup_policy(&self) -> CleanupPolicy {
        self.get_setting("auto_cleanup_policy_json")
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str::<CleanupPolicy>(&raw).ok())
            .map(CleanupPolicy::sanitize)
            .unwrap_or_default()
    }

    pub fn set_cleanup_policy(
        &self,
        policy: CleanupPolicy,
    ) -> std::result::Result<CleanupPolicy, String> {
        let clean = policy.sanitize();
        let json = serde_json::to_string(&clean)
            .map_err(|e| format!("Failed to serialize cleanup policy: {e}"))?;
        self.set_setting("auto_cleanup_policy_json", &json)
            .map_err(|e| format!("Failed to save cleanup policy: {e}"))?;
        Ok(clean)
    }

    fn collect_cleanup_ids(
        conn: &Connection,
        policy: &CleanupPolicy,
    ) -> Result<(
        Vec<String>,
        Vec<String>,
        Vec<String>,
        i64,
        Option<i64>,
        Option<i64>,
    )> {
        let now_ms = chrono::Utc::now().timestamp_millis();
        // Use 30.4375 days/month average for custom month retention.
        let month_ms = (30.4375 * 86_400_000.0) as i64;
        let regular_cutoff_ms =
            now_ms.saturating_sub((policy.retention_months as i64).saturating_mul(month_ms));
        let trash_cutoff_ms = (policy.trash_retention_days > 0).then(|| {
            now_ms.saturating_sub((policy.trash_retention_days as i64).saturating_mul(86_400_000))
        });
        let spam_cutoff_ms = (policy.spam_retention_days > 0).then(|| {
            now_ms.saturating_sub((policy.spam_retention_days as i64).saturating_mul(86_400_000))
        });

        let mut regular_ids = Vec::new();
        if !policy.folders.is_empty() {
            let mut sql = String::from(
                "SELECT m.id FROM messages m LEFT JOIN folders f ON f.id = m.folder_id
                 WHERE m.timestamp < ?1 AND COALESCE(f.folder_type, '') IN (",
            );
            for (i, _) in policy.folders.iter().enumerate() {
                if i > 0 {
                    sql.push_str(", ");
                }
                sql.push_str(&format!("?{}", i + 2));
            }
            sql.push(')');
            if policy.exclude_starred {
                sql.push_str(" AND m.is_starred = 0");
            }
            if policy.exclude_important {
                sql.push_str(" AND m.is_important = 0");
            }
            let mut values: Vec<rusqlite::types::Value> = vec![regular_cutoff_ms.into()];
            for ft in &policy.folders {
                values.push(ft.clone().into());
            }
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(values), |r| {
                r.get::<_, String>(0)
            })?;
            for r in rows {
                regular_ids.push(r?);
            }
        }

        let mut trash_ids = Vec::new();
        if let Some(cutoff) = trash_cutoff_ms {
            let mut stmt = conn.prepare(
                "SELECT m.id FROM messages m LEFT JOIN folders f ON f.id = m.folder_id
                 WHERE COALESCE(f.folder_type, '') = 'trash' AND m.timestamp < ?1",
            )?;
            let rows = stmt.query_map(params![cutoff], |r| r.get::<_, String>(0))?;
            for r in rows {
                trash_ids.push(r?);
            }
        }

        let mut spam_ids = Vec::new();
        if let Some(cutoff) = spam_cutoff_ms {
            let mut stmt = conn.prepare(
                "SELECT m.id FROM messages m LEFT JOIN folders f ON f.id = m.folder_id
                 WHERE COALESCE(f.folder_type, '') = 'spam' AND m.timestamp < ?1",
            )?;
            let rows = stmt.query_map(params![cutoff], |r| r.get::<_, String>(0))?;
            for r in rows {
                spam_ids.push(r?);
            }
        }

        Ok((
            regular_ids,
            trash_ids,
            spam_ids,
            regular_cutoff_ms,
            trash_cutoff_ms,
            spam_cutoff_ms,
        ))
    }

    pub fn preview_cleanup_policy(&self, policy: &CleanupPolicy) -> Result<CleanupPreview> {
        let clean = policy.clone().sanitize();
        let conn = self.conn.lock().unwrap();
        let (reg, trash, spam, reg_cut, tr_cut, sp_cut) = Self::collect_cleanup_ids(&conn, &clean)?;
        let total = reg.len() + trash.len() + spam.len();
        Ok(CleanupPreview {
            regular_eligible: reg.len(),
            trash_eligible: trash.len(),
            spam_eligible: spam.len(),
            total_eligible: total,
            regular_cutoff_ms: reg_cut,
            trash_cutoff_ms: tr_cut,
            spam_cutoff_ms: sp_cut,
        })
    }

    pub fn execute_cleanup_policy(&self, policy: &CleanupPolicy) -> Result<CleanupResult> {
        let clean = policy.clone().sanitize();
        let (regular_deleted, trash_deleted, spam_deleted, all_ids) = {
            let mut conn = self.conn.lock().unwrap();
            let (reg, trash, spam, _, _, _) = Self::collect_cleanup_ids(&conn, &clean)?;
            let mut all_ids = Vec::with_capacity(reg.len() + trash.len() + spam.len());
            all_ids.extend_from_slice(&reg);
            all_ids.extend_from_slice(&trash);
            all_ids.extend_from_slice(&spam);
            if !all_ids.is_empty() {
                let tx = conn.transaction()?;
                {
                    let mut del_msg = tx.prepare_cached("DELETE FROM messages WHERE id = ?1")?;
                    let mut del_fts =
                        tx.prepare_cached("DELETE FROM messages_fts WHERE id = ?1")?;
                    for id in &all_ids {
                        del_msg.execute(params![id])?;
                        let _ = del_fts.execute(params![id]);
                    }
                }
                tx.commit()?;
            }
            (reg.len(), trash.len(), spam.len(), all_ids)
        };
        if !all_ids.is_empty() {
            self.queue_cst_delta(crate::storage::cst_format::CstDeltaFrame {
                deleted_message_ids: all_ids,
                ..Default::default()
            })?;
        }
        Ok(CleanupResult {
            regular_deleted,
            trash_deleted,
            spam_deleted,
            total_deleted: regular_deleted + trash_deleted + spam_deleted,
        })
    }

    pub fn message_exists(&self, message_id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM messages WHERE id = ?1)",
            params![message_id],
            |row| row.get(0),
        )
    }

    pub fn message_conflict_exists(&self, msg: &MessageRecord) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let by_id: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM messages WHERE id = ?1)",
            params![msg.id],
            |row| row.get(0),
        )?;
        if by_id {
            return Ok(true);
        }
        if let Some(ref uidl) = msg.server_uidl {
            if !uidl.is_empty() {
                let by_uidl: bool = conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM messages WHERE account_id = ?1 AND server_uidl = ?2)",
                    params![msg.account_id, uidl],
                    |row| row.get(0),
                )?;
                if by_uidl {
                    return Ok(true);
                }
            }
        }
        if msg.server_uid > 0 && msg.server_uidl.as_deref().unwrap_or("").is_empty() {
            let by_uid: bool = conn.query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM messages
                    WHERE account_id = ?1 AND folder_id = ?2 AND server_uid = ?3
                      AND (server_uidl IS NULL OR server_uidl = '')
                )",
                params![msg.account_id, msg.folder_id, msg.server_uid],
                |row| row.get(0),
            )?;
            if by_uid {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn remap_attachment_paths(&self, old_root: &Path, new_root: &Path) -> Result<()> {
        self.remap_attachment_paths_to(old_root, &new_root.join("Attachments"))
    }

    pub fn remap_attachment_paths_to(
        &self,
        old_root: &Path,
        new_attachments_root: &Path,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT id, local_path FROM attachments WHERE local_path IS NOT NULL")?;
        let paths = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>>>()?;
        drop(stmt);

        let tx = conn.unchecked_transaction()?;
        for (id, local_path) in paths {
            let path = PathBuf::from(&local_path);
            let relative = path
                .strip_prefix(old_root)
                .map(Path::to_path_buf)
                .ok()
                .or_else(|| {
                    let resolved_path = std::fs::canonicalize(&path).ok()?;
                    let resolved_root = std::fs::canonicalize(old_root).ok()?;
                    resolved_path
                        .strip_prefix(resolved_root)
                        .ok()
                        .map(Path::to_path_buf)
                });
            let Some(relative) = relative else {
                continue;
            };
            let mut components = relative.components();
            let Some(first) = components.next() else {
                continue;
            };
            if !first
                .as_os_str()
                .to_string_lossy()
                .eq_ignore_ascii_case("attachments")
            {
                continue;
            }
            let mut new_path = new_attachments_root.to_path_buf();
            for component in components {
                new_path.push(component.as_os_str());
            }
            tx.execute(
                "UPDATE attachments SET local_path = ?1 WHERE id = ?2",
                params![new_path.to_string_lossy().to_string(), id],
            )?;
        }
        tx.commit()
    }

    /// Rewrites saved attachment paths in an archive snapshot to portable
    /// paths rooted at `Attachments/`. The source database is never changed;
    /// callers should invoke this on a staged copy.
    pub fn make_attachment_paths_relative_for_archive(
        &self,
        source_storage_root: &Path,
    ) -> std::result::Result<(), String> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT id, local_path FROM attachments
                 WHERE local_path IS NOT NULL AND TRIM(local_path) != ''",
            )
            .map_err(|error| format!("Could not inspect attachment paths: {error}"))?;
        let paths = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|error| format!("Could not inspect attachment paths: {error}"))?
            .collect::<Result<Vec<_>>>()
            .map_err(|error| format!("Could not inspect attachment paths: {error}"))?;
        drop(stmt);
        if paths.is_empty() {
            return Ok(());
        }

        let source_storage_root = std::fs::canonicalize(source_storage_root)
            .map_err(|error| format!("Could not resolve mail storage for archive: {error}"))?;
        let source_attachments_root =
            std::fs::canonicalize(source_storage_root.join("Attachments")).map_err(|error| {
                format!("Could not resolve attachment storage for archive: {error}")
            })?;

        let tx = conn
            .unchecked_transaction()
            .map_err(|error| format!("Could not prepare archive attachment paths: {error}"))?;
        for (id, stored_path) in paths {
            let path = PathBuf::from(&stored_path);
            let path = if path.is_absolute() {
                path
            } else {
                source_storage_root.join(path)
            };
            let resolved_path = std::fs::canonicalize(&path).map_err(|error| {
                format!("Could not resolve attachment {id} for archive: {error}")
            })?;
            let relative = resolved_path
                .strip_prefix(&source_attachments_root)
                .map_err(|_| {
                    format!(
                        "Attachment {id} is outside the archive attachment folder and cannot be exported safely."
                    )
                })?;
            if relative.as_os_str().is_empty()
                || relative
                    .components()
                    .any(|component| !matches!(component, std::path::Component::Normal(_)))
            {
                return Err(format!("Attachment {id} has an unsafe archive path."));
            }
            let relative = relative
                .to_str()
                .ok_or_else(|| format!("Attachment {id} has a non-Unicode archive path."))?
                .replace('\\', "/");
            let archive_path = format!("Attachments/{relative}");
            tx.execute(
                "UPDATE attachments SET local_path = ?1 WHERE id = ?2",
                rusqlite::params![archive_path, id],
            )
            .map_err(|error| {
                format!("Could not store archive path for attachment {id}: {error}")
            })?;
        }
        tx.commit()
            .map_err(|error| format!("Could not save portable archive attachment paths: {error}"))
    }

    pub fn verify_downloaded_attachments(&self) -> std::result::Result<(), String> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT id, local_path FROM attachments
                 WHERE is_downloaded != 0",
            )
            .map_err(|e| format!("Could not inspect downloaded attachments: {}", e))?;
        let paths = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
            })
            .map_err(|e| format!("Could not inspect downloaded attachments: {}", e))?
            .collect::<Result<Vec<_>>>()
            .map_err(|e| format!("Could not inspect downloaded attachments: {}", e))?;
        for (id, path) in paths {
            let Some(path) = path.filter(|path| !path.trim().is_empty()) else {
                return Err(format!(
                    "Downloaded attachment {} has no stored file path",
                    id
                ));
            };
            if !Path::new(&path).is_file() {
                return Err(format!(
                    "Downloaded attachment {} is missing at {}",
                    id, path
                ));
            }
        }
        Ok(())
    }

    fn has_column(conn: &Connection, table: &str, column: &str) -> Result<bool> {
        let mut stmt = conn.prepare(&format!("PRAGMA table_info({})", table))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let name: String = row.get(1)?;
            if name == column {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn run_migrations(&self) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();

        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS accounts (
                id TEXT PRIMARY KEY,
                email TEXT NOT NULL UNIQUE,
                display_name TEXT NOT NULL,
                provider_type TEXT NOT NULL,
                incoming_protocol TEXT NOT NULL DEFAULT 'imap',
                auth_mode TEXT NOT NULL DEFAULT 'password',
                imap_host TEXT NOT NULL,
                imap_port INTEGER NOT NULL,
                imap_ssl INTEGER NOT NULL,
                smtp_host TEXT NOT NULL,
                smtp_port INTEGER NOT NULL,
                smtp_ssl INTEGER NOT NULL,
                is_active INTEGER NOT NULL DEFAULT 1,
                created_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS account_sync_status (
                account_id TEXT PRIMARY KEY,
                last_sync_time INTEGER NOT NULL DEFAULT 0,
                sync_status TEXT NOT NULL DEFAULT 'not_connected',
                last_error TEXT,
                messages_retrieved INTEGER NOT NULL DEFAULT 0,
                messages_updated INTEGER NOT NULL DEFAULT 0,
                last_successful_sync_time INTEGER NOT NULL DEFAULT 0,
                FOREIGN KEY (account_id) REFERENCES accounts(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS sync_diagnostics (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                account_id TEXT NOT NULL,
                account_name TEXT NOT NULL,
                account_email TEXT NOT NULL,
                started_at_ms INTEGER NOT NULL,
                completed_at_ms INTEGER NOT NULL,
                status TEXT NOT NULL,
                messages_discovered INTEGER NOT NULL DEFAULT 0,
                messages_downloaded INTEGER NOT NULL DEFAULT 0,
                messages_skipped INTEGER NOT NULL DEFAULT 0,
                messages_failed INTEGER NOT NULL DEFAULT 0,
                failed_operation TEXT,
                errors_json TEXT NOT NULL DEFAULT '[]',
                FOREIGN KEY (account_id) REFERENCES accounts(id) ON DELETE CASCADE
            );
            CREATE INDEX IF NOT EXISTS idx_sync_diagnostics_account_time
                ON sync_diagnostics(account_id, completed_at_ms DESC);

            CREATE TABLE IF NOT EXISTS folders (
                id TEXT PRIMARY KEY,
                account_id TEXT NOT NULL,
                name TEXT NOT NULL,
                server_path TEXT NOT NULL,
                folder_type TEXT NOT NULL,
                total_count INTEGER NOT NULL DEFAULT 0,
                unread_count INTEGER NOT NULL DEFAULT 0,
                FOREIGN KEY (account_id) REFERENCES accounts(id) ON DELETE CASCADE,
                UNIQUE(account_id, server_path)
            );

            CREATE TABLE IF NOT EXISTS messages (
                id TEXT PRIMARY KEY,
                account_id TEXT NOT NULL,
                folder_id TEXT NOT NULL,
                server_uid INTEGER NOT NULL,
                server_uidl TEXT,
                sender_name TEXT NOT NULL,
                sender_address TEXT NOT NULL,
                to_recipients TEXT NOT NULL,
                cc_recipients TEXT NOT NULL,
                bcc_recipients TEXT NOT NULL,
                subject TEXT NOT NULL,
                snippet TEXT NOT NULL,
                body_text TEXT NOT NULL,
                body_html TEXT,
                timestamp INTEGER NOT NULL,
                is_read INTEGER NOT NULL DEFAULT 0,
                is_starred INTEGER NOT NULL DEFAULT 0,
                is_important INTEGER NOT NULL DEFAULT 0,
                is_draft INTEGER NOT NULL DEFAULT 0,
                has_attachments INTEGER NOT NULL DEFAULT 0,
                size_bytes INTEGER NOT NULL DEFAULT 0,
                FOREIGN KEY (account_id) REFERENCES accounts(id) ON DELETE CASCADE,
                FOREIGN KEY (folder_id) REFERENCES folders(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS attachments (
                id TEXT PRIMARY KEY,
                message_id TEXT NOT NULL,
                filename TEXT NOT NULL,
                content_type TEXT NOT NULL,
                size_bytes INTEGER NOT NULL,
                local_path TEXT,
                is_downloaded INTEGER NOT NULL DEFAULT 0,
                FOREIGN KEY (message_id) REFERENCES messages(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS tags (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL UNIQUE,
                color TEXT NOT NULL,
                is_system INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS message_tags (
                message_id TEXT NOT NULL,
                tag_id TEXT NOT NULL,
                PRIMARY KEY (message_id, tag_id),
                FOREIGN KEY (message_id) REFERENCES messages(id) ON DELETE CASCADE,
                FOREIGN KEY (tag_id) REFERENCES tags(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS outbox (
                id TEXT PRIMARY KEY,
                account_id TEXT NOT NULL,
                to_recipients TEXT NOT NULL,
                cc_recipients TEXT NOT NULL,
                bcc_recipients TEXT NOT NULL,
                subject TEXT NOT NULL,
                body_text TEXT NOT NULL,
                body_html TEXT,
                attachments_json TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'pending',
                error_message TEXT,
                created_at INTEGER NOT NULL,
                scheduled_at INTEGER,
                FOREIGN KEY (account_id) REFERENCES accounts(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS sync_state (
                account_id TEXT NOT NULL,
                folder_id TEXT NOT NULL,
                highest_uid INTEGER NOT NULL DEFAULT 0,
                uid_validity INTEGER NOT NULL DEFAULT 0,
                last_sync_time INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (account_id, folder_id)
            );

            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS tasks (
                id TEXT PRIMARY KEY,
                list_name TEXT NOT NULL DEFAULT 'General',
                title TEXT NOT NULL,
                notes TEXT NOT NULL DEFAULT '',
                due_date INTEGER,
                priority TEXT NOT NULL DEFAULT 'Medium',
                reminder TEXT NOT NULL DEFAULT 'None',
                is_completed INTEGER NOT NULL DEFAULT 0,
                subtasks_json TEXT NOT NULL DEFAULT '[]',
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS contacts (
                id TEXT PRIMARY KEY,
                account_id TEXT,
                remote_id TEXT,
                etag TEXT,
                display_name TEXT NOT NULL,
                email TEXT NOT NULL,
                phone TEXT,
                company TEXT,
                notes TEXT,
                photo_path TEXT,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS calendars (
                id TEXT PRIMARY KEY,
                account_id TEXT,
                name TEXT NOT NULL,
                color TEXT NOT NULL,
                is_visible INTEGER NOT NULL DEFAULT 1
            );

            CREATE TABLE IF NOT EXISTS calendar_events (
                id TEXT PRIMARY KEY,
                calendar_id TEXT NOT NULL,
                title TEXT NOT NULL,
                description TEXT NOT NULL DEFAULT '',
                location TEXT NOT NULL DEFAULT '',
                start_time INTEGER NOT NULL,
                end_time INTEGER NOT NULL,
                is_all_day INTEGER NOT NULL DEFAULT 0,
                color TEXT NOT NULL,
                recurrence_rule TEXT,
                reminders TEXT,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                FOREIGN KEY (calendar_id) REFERENCES calendars(id) ON DELETE CASCADE
            );

            CREATE INDEX IF NOT EXISTS idx_calendar_events_time ON calendar_events(start_time, end_time);

            -- Default Calendars
            INSERT OR IGNORE INTO calendars (id, account_id, name, color, is_visible)
            VALUES ('cal_default_personal', NULL, 'Personal', '#38BDF8', 1);

            INSERT OR IGNORE INTO calendars (id, account_id, name, color, is_visible)
            VALUES ('cal_default_work', NULL, 'Work', '#818CF8', 1);"
        )?;

        // Backwards-compatible column migration for accounts
        if !Self::has_column(&conn, "accounts", "incoming_protocol")? {
            conn.execute(
                "ALTER TABLE accounts ADD COLUMN incoming_protocol TEXT NOT NULL DEFAULT 'imap'",
                [],
            )?;
            conn.execute(
                "UPDATE accounts SET incoming_protocol = 'pop3' WHERE LOWER(provider_type) LIKE '%pop%'",
                [],
            )?;
        }
        if !Self::has_column(&conn, "accounts", "auth_mode")? {
            conn.execute(
                "ALTER TABLE accounts ADD COLUMN auth_mode TEXT NOT NULL DEFAULT 'password'",
                [],
            )?;
        }
        if !Self::has_column(&conn, "accounts", "incoming_username")? {
            conn.execute("ALTER TABLE accounts ADD COLUMN incoming_username TEXT", [])?;
        }
        if !Self::has_column(&conn, "accounts", "incoming_security")? {
            conn.execute(
                "ALTER TABLE accounts ADD COLUMN incoming_security TEXT NOT NULL DEFAULT 'ssl_tls'",
                [],
            )?;
            conn.execute(
                "UPDATE accounts SET incoming_security = CASE WHEN imap_ssl = 1 THEN 'ssl_tls' ELSE 'starttls' END",
                [],
            )?;
        }
        if !Self::has_column(&conn, "accounts", "smtp_username")? {
            conn.execute("ALTER TABLE accounts ADD COLUMN smtp_username TEXT", [])?;
        }
        if !Self::has_column(&conn, "accounts", "smtp_security")? {
            conn.execute(
                "ALTER TABLE accounts ADD COLUMN smtp_security TEXT NOT NULL DEFAULT 'ssl_tls'",
                [],
            )?;
            conn.execute(
                "UPDATE accounts SET smtp_security = CASE WHEN smtp_ssl = 1 THEN 'ssl_tls' ELSE 'starttls' END",
                [],
            )?;
        }
        if !Self::has_column(&conn, "accounts", "smtp_auth_mode")? {
            conn.execute(
                "ALTER TABLE accounts ADD COLUMN smtp_auth_mode TEXT NOT NULL DEFAULT 'password'",
                [],
            )?;
            conn.execute("UPDATE accounts SET smtp_auth_mode = auth_mode", [])?;
        }
        if !Self::has_column(&conn, "accounts", "leave_on_server")? {
            conn.execute(
                "ALTER TABLE accounts ADD COLUMN leave_on_server INTEGER NOT NULL DEFAULT 1",
                [],
            )?;
        }
        if !Self::has_column(&conn, "accounts", "oauth_config_json")? {
            conn.execute("ALTER TABLE accounts ADD COLUMN oauth_config_json TEXT", [])?;
        }
        if !Self::has_column(&conn, "account_sync_status", "last_successful_sync_time")? {
            conn.execute(
                "ALTER TABLE account_sync_status ADD COLUMN last_successful_sync_time INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
            conn.execute(
                "UPDATE account_sync_status
                 SET last_successful_sync_time = last_sync_time
                 WHERE sync_status = 'up_to_date' AND last_sync_time > 0",
                [],
            )?;
        }

        // Repair misconfigured host for Gmail IMAP accounts
        conn.execute(
            "UPDATE accounts
             SET imap_host = 'imap.gmail.com'
             WHERE imap_host = 'pop.gmail.com' AND (provider_type = 'gmail' OR email LIKE '%@gmail.com')",
            [],
        )?;

        // Migrate legacy messages table if it has the broken UNIQUE(account_id, folder_id, server_uid) constraint
        let needs_messages_rebuild: bool = {
            let mut stmt = conn
                .prepare("SELECT sql FROM sqlite_master WHERE type='table' AND name='messages'")?;
            let sql: String = stmt.query_row([], |r| r.get(0)).unwrap_or_default();
            sql.contains("UNIQUE(account_id, folder_id, server_uid)")
        };

        if needs_messages_rebuild {
            let tx = conn.transaction()?;
            tx.execute_batch(
                "PRAGMA foreign_keys = OFF;
                 CREATE TABLE messages_v2 (
                    id TEXT PRIMARY KEY,
                    account_id TEXT NOT NULL,
                    folder_id TEXT NOT NULL,
                    server_uid INTEGER NOT NULL,
                    server_uidl TEXT,
                    sender_name TEXT NOT NULL,
                    sender_address TEXT NOT NULL,
                    to_recipients TEXT NOT NULL,
                    cc_recipients TEXT NOT NULL,
                    bcc_recipients TEXT NOT NULL,
                    subject TEXT NOT NULL,
                    snippet TEXT NOT NULL,
                    body_text TEXT NOT NULL,
                    body_html TEXT,
                    timestamp INTEGER NOT NULL,
                    is_read INTEGER NOT NULL DEFAULT 0,
                    is_starred INTEGER NOT NULL DEFAULT 0,
                    is_important INTEGER NOT NULL DEFAULT 0,
                    is_draft INTEGER NOT NULL DEFAULT 0,
                    has_attachments INTEGER NOT NULL DEFAULT 0,
                    size_bytes INTEGER NOT NULL DEFAULT 0,
                    FOREIGN KEY (account_id) REFERENCES accounts(id) ON DELETE CASCADE,
                    FOREIGN KEY (folder_id) REFERENCES folders(id) ON DELETE CASCADE
                 );
                 INSERT INTO messages_v2 (
                    id, account_id, folder_id, server_uid, server_uidl, sender_name, sender_address,
                    to_recipients, cc_recipients, bcc_recipients, subject, snippet,
                    body_text, body_html, timestamp, is_read, is_starred, is_important,
                    is_draft, has_attachments, size_bytes
                 )
                 SELECT id, account_id, folder_id, server_uid, NULL, sender_name, sender_address,
                    to_recipients, cc_recipients, bcc_recipients, subject, snippet,
                    body_text, body_html, timestamp, is_read, is_starred, is_important,
                    is_draft, has_attachments, size_bytes
                 FROM messages;
                 DROP TABLE messages;
                 ALTER TABLE messages_v2 RENAME TO messages;
                 PRAGMA foreign_keys = ON;",
            )?;
            tx.commit()?;
        } else if !Self::has_column(&conn, "messages", "server_uidl")? {
            conn.execute("ALTER TABLE messages ADD COLUMN server_uidl TEXT", [])?;
        }

        if !Self::has_column(&conn, "sync_state", "backfill_cursor_uid")? {
            conn.execute(
                "ALTER TABLE sync_state ADD COLUMN backfill_cursor_uid INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }

        // Backwards-compatible column migration for contacts (provider sync + profile photos)
        if !Self::has_column(&conn, "contacts", "account_id")? {
            conn.execute("ALTER TABLE contacts ADD COLUMN account_id TEXT", [])?;
        }
        if !Self::has_column(&conn, "contacts", "remote_id")? {
            conn.execute("ALTER TABLE contacts ADD COLUMN remote_id TEXT", [])?;
        }
        if !Self::has_column(&conn, "contacts", "etag")? {
            conn.execute("ALTER TABLE contacts ADD COLUMN etag TEXT", [])?;
        }
        if !Self::has_column(&conn, "contacts", "photo_path")? {
            conn.execute("ALTER TABLE contacts ADD COLUMN photo_path TEXT", [])?;
        }
        if !Self::has_column(&conn, "contacts", "updated_at")? {
            conn.execute(
                "ALTER TABLE contacts ADD COLUMN updated_at INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_contacts_account_remote ON contacts(account_id, remote_id)",
            [],
        )?;

        // Indexes on messages, folders & attachments (safe after migration)
        conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_folders_type ON folders(folder_type);
             CREATE INDEX IF NOT EXISTS idx_messages_folder_time ON messages(folder_id, timestamp DESC);
             CREATE INDEX IF NOT EXISTS idx_messages_account_folder_time ON messages(account_id, folder_id, timestamp DESC);
             CREATE INDEX IF NOT EXISTS idx_messages_account_time ON messages(account_id, timestamp DESC);
             CREATE INDEX IF NOT EXISTS idx_messages_account_uid ON messages(account_id, server_uid);
             CREATE INDEX IF NOT EXISTS idx_messages_unread ON messages(folder_id, is_read);
             CREATE INDEX IF NOT EXISTS idx_messages_starred ON messages(folder_id, is_starred);
             CREATE INDEX IF NOT EXISTS idx_messages_important ON messages(folder_id, is_important);
             CREATE INDEX IF NOT EXISTS idx_attachments_msg ON attachments(message_id);
             CREATE UNIQUE INDEX IF NOT EXISTS idx_messages_imap_uid
               ON messages(account_id, folder_id, server_uid)
               WHERE server_uid > 0 AND (server_uidl IS NULL OR server_uidl = '');
             CREATE UNIQUE INDEX IF NOT EXISTS idx_messages_pop3_uidl
               ON messages(account_id, server_uidl)
               WHERE server_uidl IS NOT NULL AND server_uidl != '';"
        )?;

        // Folder management columns (nested hierarchy, favorites, local-only indicator, sort order)
        let folder_cols: Vec<String> = {
            let mut stmt = conn.prepare("PRAGMA table_info(folders)")?;
            let cols = stmt
                .query_map([], |row| row.get::<_, String>(1))?
                .filter_map(|r| r.ok())
                .collect();
            cols
        };
        if !folder_cols.iter().any(|c| c == "parent_id") {
            conn.execute("ALTER TABLE folders ADD COLUMN parent_id TEXT", [])?;
        }
        if !folder_cols.iter().any(|c| c == "is_favorite") {
            conn.execute(
                "ALTER TABLE folders ADD COLUMN is_favorite INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        if !folder_cols.iter().any(|c| c == "is_local_only") {
            conn.execute(
                "ALTER TABLE folders ADD COLUMN is_local_only INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        if !folder_cols.iter().any(|c| c == "sort_order") {
            conn.execute(
                "ALTER TABLE folders ADD COLUMN sort_order INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_folders_account_parent ON folders(account_id, parent_id)",
            [],
        )?;

        // Mail rules & execution tracking tables
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS mail_rules (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 1,
                priority INTEGER NOT NULL DEFAULT 0,
                match_mode TEXT NOT NULL DEFAULT 'all',
                conditions_json TEXT NOT NULL,
                actions_json TEXT NOT NULL,
                stop_processing INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_mail_rules_priority ON mail_rules(priority ASC, created_at ASC);
            CREATE TABLE IF NOT EXISTS rule_executions (
                message_id TEXT NOT NULL,
                rule_id TEXT NOT NULL,
                applied_at INTEGER NOT NULL,
                PRIMARY KEY (message_id, rule_id),
                FOREIGN KEY (message_id) REFERENCES messages(id) ON DELETE CASCADE
            );"
        )?;

        // Full-Text Search 5 (FTS5) Table
        let _ = conn.execute_batch(
            "CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(
                id UNINDEXED,
                subject,
                snippet,
                body_text,
                sender_name,
                sender_address
            );",
        );
        let _ = conn.execute(
            "INSERT INTO messages_fts (id, subject, snippet, body_text, sender_name, sender_address) \
             SELECT m.id, m.subject, m.snippet, m.body_text, m.sender_name, m.sender_address \
             FROM messages m WHERE NOT EXISTS (SELECT 1 FROM messages_fts f WHERE f.id = m.id)",
            [],
        );

        // Record schema version without altering existing tables or user settings
        // Extended migrations v5: Inbox categories/pin/snooze/threads, CID attachments,
        // sending identities, saved searches, rule logs, workflows, templates, signatures, contact groups
        if !Self::has_column(&conn, "messages", "category")? {
            conn.execute(
                "ALTER TABLE messages ADD COLUMN category TEXT NOT NULL DEFAULT 'primary'",
                [],
            )?;
        }
        if !Self::has_column(&conn, "messages", "category_overridden")? {
            conn.execute(
                "ALTER TABLE messages ADD COLUMN category_overridden INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        if !Self::has_column(&conn, "messages", "is_pinned")? {
            conn.execute(
                "ALTER TABLE messages ADD COLUMN is_pinned INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        if !Self::has_column(&conn, "messages", "snoozed_until")? {
            conn.execute("ALTER TABLE messages ADD COLUMN snoozed_until INTEGER", [])?;
        }
        if !Self::has_column(&conn, "messages", "thread_id")? {
            conn.execute("ALTER TABLE messages ADD COLUMN thread_id TEXT", [])?;
        }
        if !Self::has_column(&conn, "messages", "message_id_hdr")? {
            conn.execute("ALTER TABLE messages ADD COLUMN message_id_hdr TEXT", [])?;
        }
        if !Self::has_column(&conn, "messages", "in_reply_to")? {
            conn.execute("ALTER TABLE messages ADD COLUMN in_reply_to TEXT", [])?;
        }
        if !Self::has_column(&conn, "messages", "list_id")? {
            conn.execute("ALTER TABLE messages ADD COLUMN list_id TEXT", [])?;
        }
        if !Self::has_column(&conn, "messages", "spam_status")? {
            conn.execute(
                "ALTER TABLE messages ADD COLUMN spam_status TEXT NOT NULL DEFAULT 'clean'",
                [],
            )?;
        }
        if !Self::has_column(&conn, "messages", "raw_headers")? {
            conn.execute("ALTER TABLE messages ADD COLUMN raw_headers TEXT", [])?;
        }

        if !Self::has_column(&conn, "attachments", "content_id")? {
            conn.execute("ALTER TABLE attachments ADD COLUMN content_id TEXT", [])?;
        }
        if !Self::has_column(&conn, "attachments", "is_inline")? {
            conn.execute(
                "ALTER TABLE attachments ADD COLUMN is_inline INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        if !Self::has_column(&conn, "attachments", "sha256")? {
            conn.execute("ALTER TABLE attachments ADD COLUMN sha256 TEXT", [])?;
        }

        if !Self::has_column(&conn, "accounts", "reply_to")? {
            conn.execute("ALTER TABLE accounts ADD COLUMN reply_to TEXT", [])?;
        }
        if !Self::has_column(&conn, "accounts", "sync_interval_secs")? {
            conn.execute(
                "ALTER TABLE accounts ADD COLUMN sync_interval_secs INTEGER NOT NULL DEFAULT 300",
                [],
            )?;
        }
        if !Self::has_column(&conn, "tasks", "linked_message_id")? {
            conn.execute("ALTER TABLE tasks ADD COLUMN linked_message_id TEXT", [])?;
        }
        if !Self::has_column(&conn, "tasks", "linked_subject")? {
            conn.execute("ALTER TABLE tasks ADD COLUMN linked_subject TEXT", [])?;
        }
        if !Self::has_column(&conn, "mail_rules", "condition_groups_json")? {
            conn.execute(
                "ALTER TABLE mail_rules ADD COLUMN condition_groups_json TEXT NOT NULL DEFAULT '[]'",
                [],
            )?;
        }

        conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_messages_category ON messages(category);
             CREATE INDEX IF NOT EXISTS idx_messages_pinned ON messages(is_pinned, timestamp DESC);
             CREATE INDEX IF NOT EXISTS idx_messages_snoozed ON messages(snoozed_until);
             CREATE INDEX IF NOT EXISTS idx_messages_thread ON messages(thread_id);

             CREATE TABLE IF NOT EXISTS account_identities (
                id TEXT PRIMARY KEY,
                account_id TEXT NOT NULL,
                display_name TEXT NOT NULL,
                email TEXT NOT NULL,
                reply_to TEXT,
                signature TEXT,
                is_default INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL,
                FOREIGN KEY (account_id) REFERENCES accounts(id) ON DELETE CASCADE
             );

             CREATE TABLE IF NOT EXISTS saved_searches (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                query_json TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
             );

             CREATE TABLE IF NOT EXISTS rule_execution_logs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                rule_id TEXT NOT NULL,
                rule_name TEXT NOT NULL,
                message_id TEXT NOT NULL,
                matched INTEGER NOT NULL DEFAULT 1,
                actions_taken_json TEXT NOT NULL DEFAULT '[]',
                explanation TEXT NOT NULL DEFAULT '',
                executed_at INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_rule_logs_time ON rule_execution_logs(executed_at DESC);

             CREATE TABLE IF NOT EXISTS workflows (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                description TEXT NOT NULL DEFAULT '',
                enabled INTEGER NOT NULL DEFAULT 1,
                trigger_type TEXT NOT NULL,
                trigger_config_json TEXT NOT NULL DEFAULT '{}',
                steps_json TEXT NOT NULL DEFAULT '[]',
                retry_max INTEGER NOT NULL DEFAULT 2,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
             );

             CREATE TABLE IF NOT EXISTS workflow_executions (
                id TEXT PRIMARY KEY,
                workflow_id TEXT NOT NULL,
                workflow_name TEXT NOT NULL,
                message_id TEXT NOT NULL,
                status TEXT NOT NULL,
                current_step INTEGER NOT NULL DEFAULT 0,
                logs_json TEXT NOT NULL DEFAULT '[]',
                retry_count INTEGER NOT NULL DEFAULT 0,
                pending_approval_step TEXT,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_workflow_exec_time ON workflow_executions(updated_at DESC);

             CREATE TABLE IF NOT EXISTS email_templates (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                subject TEXT NOT NULL DEFAULT '',
                body_text TEXT NOT NULL DEFAULT '',
                body_html TEXT,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
             );

             CREATE TABLE IF NOT EXISTS email_signatures (
                id TEXT PRIMARY KEY,
                account_id TEXT,
                name TEXT NOT NULL,
                content_text TEXT NOT NULL DEFAULT '',
                content_html TEXT,
                is_default INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL
             );

             CREATE TABLE IF NOT EXISTS contact_groups (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                description TEXT NOT NULL DEFAULT '',
                member_ids_json TEXT NOT NULL DEFAULT '[]',
                created_at INTEGER NOT NULL
             );"
        )?;

        conn.execute_batch("PRAGMA user_version = 4;")?;

        Ok(())
    }

    pub fn insert_account(&self, acc: &AccountRecord) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "INSERT OR REPLACE INTO accounts (
                    id, email, display_name, provider_type, incoming_protocol, auth_mode,
                    imap_host, imap_port, imap_ssl, smtp_host, smtp_port, smtp_ssl,
                    is_active, created_at,
                    incoming_username, incoming_security, smtp_username, smtp_security,
                    smtp_auth_mode, leave_on_server, oauth_config_json
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)",
                params![
                    acc.id,
                    acc.email,
                    acc.display_name,
                    acc.provider_type,
                    acc.incoming_protocol,
                    acc.auth_mode,
                    acc.imap_host,
                    acc.imap_port,
                    acc.imap_ssl as i32,
                    acc.smtp_host,
                    acc.smtp_port,
                    acc.smtp_ssl as i32,
                    acc.is_active as i32,
                    acc.created_at,
                    acc.incoming_username,
                    acc.incoming_security,
                    acc.smtp_username,
                    acc.smtp_security,
                    acc.smtp_auth_mode,
                    acc.leave_on_server as i32,
                    acc.oauth_config_json,
                ],
            )?;
            conn.execute(
                "INSERT OR IGNORE INTO account_sync_status (account_id, last_sync_time, sync_status)
                 VALUES (?1, 0, 'not_connected')",
                params![acc.id],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn get_accounts(&self) -> Result<Vec<AccountRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, email, display_name, provider_type, incoming_protocol, auth_mode,
                    imap_host, imap_port, imap_ssl, smtp_host, smtp_port, smtp_ssl,
                    is_active, created_at,
                    incoming_username, COALESCE(incoming_security, CASE WHEN imap_ssl = 1 THEN 'ssl_tls' ELSE 'starttls' END),
                    smtp_username, COALESCE(smtp_security, CASE WHEN smtp_ssl = 1 THEN 'ssl_tls' ELSE 'starttls' END),
                    COALESCE(smtp_auth_mode, auth_mode), COALESCE(leave_on_server, 1), oauth_config_json
             FROM accounts ORDER BY created_at ASC",
        )?;

        let iter = stmt.query_map([], |row| {
            Ok(AccountRecord {
                id: row.get(0)?,
                email: row.get(1)?,
                display_name: row.get(2)?,
                provider_type: row.get(3)?,
                incoming_protocol: row.get(4)?,
                auth_mode: row.get(5)?,
                imap_host: row.get(6)?,
                imap_port: row.get(7)?,
                imap_ssl: row.get::<_, i32>(8)? == 1,
                smtp_host: row.get(9)?,
                smtp_port: row.get(10)?,
                smtp_ssl: row.get::<_, i32>(11)? == 1,
                is_active: row.get::<_, i32>(12)? == 1,
                created_at: row.get(13)?,
                incoming_username: row.get(14)?,
                incoming_security: row.get(15)?,
                smtp_username: row.get(16)?,
                smtp_security: row.get(17)?,
                smtp_auth_mode: row.get(18)?,
                leave_on_server: row.get::<_, i32>(19)? == 1,
                oauth_config_json: row.get(20)?,
            })
        })?;

        let mut list = Vec::new();
        for item in iter {
            list.push(item?);
        }
        Ok(list)
    }

    pub fn get_account(&self, account_id: &str) -> Result<Option<AccountRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, email, display_name, provider_type, incoming_protocol, auth_mode,
                    imap_host, imap_port, imap_ssl, smtp_host, smtp_port, smtp_ssl,
                    is_active, created_at,
                    incoming_username, COALESCE(incoming_security, CASE WHEN imap_ssl = 1 THEN 'ssl_tls' ELSE 'starttls' END),
                    smtp_username, COALESCE(smtp_security, CASE WHEN smtp_ssl = 1 THEN 'ssl_tls' ELSE 'starttls' END),
                    COALESCE(smtp_auth_mode, auth_mode), COALESCE(leave_on_server, 1), oauth_config_json
             FROM accounts WHERE id = ?1",
        )?;

        let mut iter = stmt.query_map([account_id], |row| {
            Ok(AccountRecord {
                id: row.get(0)?,
                email: row.get(1)?,
                display_name: row.get(2)?,
                provider_type: row.get(3)?,
                incoming_protocol: row.get(4)?,
                auth_mode: row.get(5)?,
                imap_host: row.get(6)?,
                imap_port: row.get(7)?,
                imap_ssl: row.get::<_, i32>(8)? == 1,
                smtp_host: row.get(9)?,
                smtp_port: row.get(10)?,
                smtp_ssl: row.get::<_, i32>(11)? == 1,
                is_active: row.get::<_, i32>(12)? == 1,
                created_at: row.get(13)?,
                incoming_username: row.get(14)?,
                incoming_security: row.get(15)?,
                smtp_username: row.get(16)?,
                smtp_security: row.get(17)?,
                smtp_auth_mode: row.get(18)?,
                leave_on_server: row.get::<_, i32>(19)? == 1,
                oauth_config_json: row.get(20)?,
            })
        })?;

        match iter.next() {
            Some(res) => Ok(Some(res?)),
            None => Ok(None),
        }
    }

    pub fn delete_account(&self, account_id: &str) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "DELETE FROM settings WHERE key = ?1",
                params![format!("account_auto_sync.{}", account_id)],
            )?;
            conn.execute("DELETE FROM accounts WHERE id = ?1", params![account_id])?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn update_account_sync_status(&self, status: &AccountSyncStatusRecord) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO account_sync_status (account_id, last_sync_time, sync_status, last_error, messages_retrieved, messages_updated)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(account_id) DO UPDATE SET
                   last_sync_time = CASE WHEN excluded.last_sync_time > 0 THEN excluded.last_sync_time ELSE account_sync_status.last_sync_time END,
                   last_successful_sync_time = CASE
                     WHEN excluded.sync_status = 'up_to_date' AND excluded.last_sync_time > 0
                     THEN excluded.last_sync_time
                     ELSE account_sync_status.last_successful_sync_time
                   END,
                   sync_status = excluded.sync_status,
                   last_error = excluded.last_error,
                   messages_retrieved = excluded.messages_retrieved,
                   messages_updated = excluded.messages_updated",
                params![
                    status.account_id,
                    status.last_sync_time,
                    status.sync_status,
                    status.last_error,
                    status.messages_retrieved,
                    status.messages_updated
                ],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn get_account_sync_status(
        &self,
        account_id: &str,
    ) -> Result<Option<AccountSyncStatusRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT account_id, last_successful_sync_time, sync_status, last_error, messages_retrieved, messages_updated
             FROM account_sync_status WHERE account_id = ?1"
        )?;
        let mut rows = stmt.query(params![account_id])?;
        if let Some(row) = rows.next()? {
            Ok(Some(AccountSyncStatusRecord {
                account_id: row.get(0)?,
                last_sync_time: row.get(1)?,
                sync_status: row.get(2)?,
                last_error: row.get(3)?,
                messages_retrieved: row.get::<_, i64>(4)? as u32,
                messages_updated: row.get::<_, i64>(5)? as u32,
            }))
        } else {
            Ok(None)
        }
    }

    pub fn insert_sync_diagnostic(&self, diagnostic: &SyncDiagnosticRecord) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            let errors_json = serde_json::to_string(&diagnostic.errors)
                .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
            conn.execute(
                "INSERT INTO sync_diagnostics (
                    account_id, account_name, account_email, started_at_ms, completed_at_ms,
                    status, messages_discovered, messages_downloaded, messages_skipped,
                    messages_failed, failed_operation, errors_json
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    diagnostic.account_id,
                    diagnostic.account_name,
                    diagnostic.account_email,
                    diagnostic.started_at_ms,
                    diagnostic.completed_at_ms,
                    diagnostic.status,
                    diagnostic.messages_discovered,
                    diagnostic.messages_downloaded,
                    diagnostic.messages_skipped,
                    diagnostic.messages_failed,
                    diagnostic.failed_operation,
                    errors_json,
                ],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn get_all_sync_diagnostics(&self, limit: u32) -> Result<Vec<SyncDiagnosticRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, account_id, account_name, account_email, started_at_ms,
                    completed_at_ms, status, messages_discovered, messages_downloaded,
                    messages_skipped, messages_failed, failed_operation, errors_json
             FROM sync_diagnostics
             ORDER BY completed_at_ms DESC, id DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit.max(1)], |row| {
            let errors_json: String = row.get(12)?;
            let errors = serde_json::from_str(&errors_json).unwrap_or_default();
            Ok(SyncDiagnosticRecord {
                id: row.get(0)?,
                account_id: row.get(1)?,
                account_name: row.get(2)?,
                account_email: row.get(3)?,
                started_at_ms: row.get(4)?,
                completed_at_ms: row.get(5)?,
                status: row.get(6)?,
                messages_discovered: row.get::<_, i64>(7)? as u32,
                messages_downloaded: row.get::<_, i64>(8)? as u32,
                messages_skipped: row.get::<_, i64>(9)? as u32,
                messages_failed: row.get::<_, i64>(10)? as u32,
                failed_operation: row.get(11)?,
                errors,
            })
        })?;
        rows.collect()
    }

    pub fn get_sync_diagnostics(
        &self,
        account_id: &str,
        limit: u32,
    ) -> Result<Vec<SyncDiagnosticRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, account_id, account_name, account_email, started_at_ms,
                    completed_at_ms, status, messages_discovered, messages_downloaded,
                    messages_skipped, messages_failed, failed_operation, errors_json
             FROM sync_diagnostics
             WHERE account_id = ?1
             ORDER BY completed_at_ms DESC, id DESC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![account_id, limit.max(1)], |row| {
            let errors_json: String = row.get(12)?;
            let errors = serde_json::from_str(&errors_json).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    12,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })?;
            Ok(SyncDiagnosticRecord {
                id: row.get(0)?,
                account_id: row.get(1)?,
                account_name: row.get(2)?,
                account_email: row.get(3)?,
                started_at_ms: row.get(4)?,
                completed_at_ms: row.get(5)?,
                status: row.get(6)?,
                messages_discovered: row.get::<_, i64>(7)? as u32,
                messages_downloaded: row.get::<_, i64>(8)? as u32,
                messages_skipped: row.get::<_, i64>(9)? as u32,
                messages_failed: row.get::<_, i64>(10)? as u32,
                failed_operation: row.get(11)?,
                errors,
            })
        })?;
        rows.collect()
    }

    pub fn insert_folder(&self, folder: &FolderRecord) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO folders (id, account_id, name, server_path, folder_type, total_count, unread_count, parent_id, is_favorite, is_local_only, sort_order)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT(id) DO UPDATE SET
                   name = excluded.name,
                   server_path = excluded.server_path,
                   folder_type = excluded.folder_type,
                   parent_id = excluded.parent_id,
                   is_favorite = excluded.is_favorite,
                   is_local_only = excluded.is_local_only,
                   sort_order = excluded.sort_order",
                params![
                    folder.id, folder.account_id, folder.name, folder.server_path,
                    folder.folder_type, folder.total_count, folder.unread_count,
                    folder.parent_id, folder.is_favorite as i32, folder.is_local_only as i32,
                    folder.sort_order
                ],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn ensure_account_folder(
        &self,
        account_id: &str,
        folder_type: &str,
        default_name: &str,
        default_server_path: &str,
    ) -> Result<String> {
        let (new_id, inserted) = {
            let conn = self.conn.lock().unwrap();
            let mut stmt = conn.prepare(
                "SELECT id FROM folders WHERE account_id = ?1 AND folder_type = ?2 LIMIT 1",
            )?;
            let existing: Option<String> = stmt
                .query_row(params![account_id, folder_type], |r| r.get(0))
                .ok();
            if let Some(id) = existing {
                return Ok(id);
            }

            let new_id = format!("fld_{}_{}", account_id, folder_type);
            let rows = conn.execute(
                "INSERT OR IGNORE INTO folders (id, account_id, name, server_path, folder_type, total_count, unread_count)
                 VALUES (?1, ?2, ?3, ?4, ?5, 0, 0)",
                params![new_id, account_id, default_name, default_server_path, folder_type],
            )?;
            (new_id, rows > 0)
        };
        if inserted {
            self.mark_cst_mutated()?;
        }
        Ok(new_id)
    }

    pub fn get_folders(&self, account_id: &str) -> Result<Vec<FolderRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT f.id, f.account_id, f.name, f.server_path, f.folder_type,
                    COALESCE(COUNT(m.id), 0) AS total_count,
                    COALESCE(SUM(CASE WHEN m.is_read = 0 THEN 1 ELSE 0 END), 0) AS unread_count,
                    f.parent_id,
                    COALESCE(f.is_favorite, 0) AS is_favorite,
                    COALESCE(f.is_local_only, 0) AS is_local_only,
                    COALESCE(f.sort_order, 0) AS sort_order
             FROM folders f
             LEFT JOIN messages m ON m.folder_id = f.id
             WHERE f.account_id = ?1
             GROUP BY f.id
             ORDER BY
               f.is_favorite DESC,
               CASE f.folder_type
                 WHEN 'inbox' THEN 1
                 WHEN 'sent' THEN 2
                 WHEN 'drafts' THEN 3
                 WHEN 'archive' THEN 4
                 WHEN 'trash' THEN 5
                 WHEN 'spam' THEN 6
                 ELSE 7
               END,
               f.sort_order ASC,
               f.name ASC",
        )?;

        let iter = stmt.query_map([account_id], |row| {
            Ok(FolderRecord {
                id: row.get(0)?,
                account_id: row.get(1)?,
                name: row.get(2)?,
                server_path: row.get(3)?,
                folder_type: row.get(4)?,
                total_count: row.get::<_, i64>(5)? as u32,
                unread_count: row.get::<_, i64>(6)? as u32,
                parent_id: row.get(7)?,
                is_favorite: row.get::<_, i32>(8)? != 0,
                is_local_only: row.get::<_, i32>(9)? != 0,
                sort_order: row.get::<_, i32>(10)?,
            })
        })?;

        let mut list = Vec::new();
        for item in iter {
            list.push(item?);
        }
        Ok(list)
    }

    /// Saves messages using upsert so existing attachments/tags are preserved (no CASCADE deletes)
    /// and returns `(inserted_count, updated_count)`.
    pub fn save_messages_batch(&self, messages: &[MessageRecord]) -> Result<(u32, u32)> {
        self.save_messages_batch_with_meta(messages, &[], &[])
    }

    /// Saves messages, inline attachment Content-IDs, and deterministic auto-categories in a
    /// single SQLite transaction to eliminate per-row autocommit overhead during bulk sync.
    pub fn save_messages_batch_with_meta(
        &self,
        messages: &[MessageRecord],
        inline_cids: &[(String, String)],
        auto_categories: &[(String, String)],
    ) -> Result<(u32, u32)> {
        if messages.is_empty() {
            return Ok((0, 0));
        }

        let cid_map: HashMap<&str, &str> = if inline_cids.is_empty() {
            HashMap::new()
        } else {
            inline_cids
                .iter()
                .map(|(att_id, cid)| (att_id.as_str(), cid.as_str()))
                .collect()
        };

        let (inserted, updated) = {
            let mut conn = self.conn.lock().unwrap();
            let tx = conn.transaction()?;

            let mut inserted: u32 = 0;
            let mut updated: u32 = 0;

            {
                let mut insert_stmt = tx.prepare_cached(
                    "INSERT INTO messages (
                        id, account_id, folder_id, server_uid, server_uidl, sender_name, sender_address,
                        to_recipients, cc_recipients, bcc_recipients, subject, snippet,
                        body_text, body_html, timestamp, is_read, is_starred, is_important,
                        is_draft, has_attachments, size_bytes
                    ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)
                    ON CONFLICT(id) DO NOTHING"
                )?;
                let mut update_stmt = tx.prepare_cached(
                    "UPDATE messages SET
                        folder_id = ?2,
                        server_uid = CASE WHEN ?3 > 0 THEN ?3 ELSE server_uid END,
                        server_uidl = COALESCE(?4, server_uidl),
                        sender_name = ?5,
                        sender_address = ?6,
                        to_recipients = ?7,
                        cc_recipients = ?8,
                        bcc_recipients = ?9,
                        subject = ?10,
                        snippet = ?11,
                        body_text = ?12,
                        body_html = ?13,
                        timestamp = ?14,
                        is_read = ?15,
                        is_starred = ?16,
                        is_important = ?17,
                        is_draft = ?18,
                        has_attachments = ?19,
                        size_bytes = ?20
                     WHERE id = ?1",
                )?;

                let mut att_stmt = tx.prepare_cached(
                    "INSERT INTO attachments (id, message_id, filename, content_type, size_bytes, local_path, is_downloaded, content_id, is_inline)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                     ON CONFLICT(id) DO UPDATE SET
                        filename = excluded.filename,
                        content_type = excluded.content_type,
                        size_bytes = CASE WHEN excluded.size_bytes > 0 THEN excluded.size_bytes ELSE attachments.size_bytes END,
                        local_path = COALESCE(excluded.local_path, attachments.local_path),
                        is_downloaded = MAX(attachments.is_downloaded, excluded.is_downloaded),
                        content_id = COALESCE(excluded.content_id, attachments.content_id),
                        is_inline = MAX(attachments.is_inline, excluded.is_inline)"
                )?;

                let mut cat_stmt = if auto_categories.is_empty() {
                    None
                } else {
                    Some(tx.prepare_cached(
                        "UPDATE messages SET category = ?1 WHERE id = ?2 AND COALESCE(category_overridden, 0) = 0",
                    )?)
                };

                let mut fts_del = tx.prepare_cached("DELETE FROM messages_fts WHERE id = ?1")?;
                let mut fts_ins = tx.prepare_cached(
                    "INSERT INTO messages_fts (id, subject, snippet, body_text, sender_name, sender_address)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)"
                )?;

                #[inline]
                fn encode_recipients(list: &[String]) -> std::borrow::Cow<'static, str> {
                    if list.is_empty() {
                        std::borrow::Cow::Borrowed("[]")
                    } else {
                        std::borrow::Cow::Owned(
                            serde_json::to_string(list).unwrap_or_else(|_| "[]".to_string()),
                        )
                    }
                }

                for msg in messages {
                    let to_json = encode_recipients(&msg.to_recipients);
                    let cc_json = encode_recipients(&msg.cc_recipients);
                    let bcc_json = encode_recipients(&msg.bcc_recipients);

                    let inserted_now = insert_stmt.execute(params![
                        msg.id,
                        msg.account_id,
                        msg.folder_id,
                        msg.server_uid,
                        msg.server_uidl,
                        msg.sender_name,
                        msg.sender_address,
                        to_json.as_ref(),
                        cc_json.as_ref(),
                        bcc_json.as_ref(),
                        msg.subject,
                        msg.snippet,
                        msg.body_text,
                        msg.body_html,
                        msg.timestamp,
                        msg.is_read as i32,
                        msg.is_starred as i32,
                        msg.is_important as i32,
                        msg.is_draft as i32,
                        msg.has_attachments as i32,
                        msg.size_bytes as i64
                    ])? == 1;

                    let already_exists = !inserted_now;
                    if already_exists {
                        update_stmt.execute(params![
                            msg.id,
                            msg.folder_id,
                            msg.server_uid,
                            msg.server_uidl,
                            msg.sender_name,
                            msg.sender_address,
                            to_json.as_ref(),
                            cc_json.as_ref(),
                            bcc_json.as_ref(),
                            msg.subject,
                            msg.snippet,
                            msg.body_text,
                            msg.body_html,
                            msg.timestamp,
                            msg.is_read as i32,
                            msg.is_starred as i32,
                            msg.is_important as i32,
                            msg.is_draft as i32,
                            msg.has_attachments as i32,
                            msg.size_bytes as i64
                        ])?;
                    }

                    for att in &msg.attachments {
                        let cid = cid_map.get(att.id.as_str()).copied();
                        let is_inline = cid.is_some() as i32;
                        att_stmt.execute(params![
                            att.id,
                            att.message_id,
                            att.filename,
                            att.content_type,
                            att.size_bytes as i64,
                            att.local_path,
                            att.is_downloaded as i32,
                            cid,
                            is_inline
                        ])?;
                    }

                    if already_exists {
                        let _ = fts_del.execute(params![msg.id]);
                        updated += 1;
                    } else {
                        inserted += 1;
                    }
                    let _ = fts_ins.execute(params![
                        msg.id,
                        msg.subject,
                        msg.snippet,
                        msg.body_text,
                        msg.sender_name,
                        msg.sender_address
                    ]);
                }

                if let Some(ref mut stmt) = cat_stmt {
                    for (msg_id, category) in auto_categories {
                        let _ = stmt.execute(params![category, msg_id]);
                    }
                }
            }

            tx.commit()?;
            (inserted, updated)
        };
        let has_new_local_attachments = messages
            .iter()
            .any(|m| m.attachments.iter().any(|a| a.local_path.is_some()));
        self.mark_cst_mutated()?;
        // If new local attachment files were added outside a sync batch, flush right away
        // so blobs are safely embedded in `.cst` even if the loose file is deleted afterwards.
        if has_new_local_attachments && !self.in_cst_batch() {
            let _ = self.flush_cst();
        }
        Ok((inserted, updated))
    }

    pub fn has_enabled_mail_rules(&self) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM mail_rules WHERE enabled = 1)",
                [],
                |r| r.get(0),
            )
            .unwrap_or(false);
        Ok(exists)
    }

    pub fn has_enabled_workflows(&self) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM workflows WHERE enabled = 1)",
                [],
                |r| r.get(0),
            )
            .unwrap_or(false);
        Ok(exists)
    }

    pub fn save_attachments_batch(&self, attachments: &[AttachmentRecord]) -> Result<()> {
        if attachments.is_empty() {
            return Ok(());
        }
        {
            let mut conn = self.conn.lock().unwrap();
            let tx = conn.transaction()?;
            {
                let mut stmt = tx.prepare_cached(
                    "INSERT OR IGNORE INTO attachments (id, message_id, filename, content_type, size_bytes, local_path, is_downloaded)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)"
                )?;
                for att in attachments {
                    stmt.execute(params![
                        att.id,
                        att.message_id,
                        att.filename,
                        att.content_type,
                        att.size_bytes as i64,
                        att.local_path,
                        att.is_downloaded as i32
                    ])?;
                }
            }
            tx.commit()?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn get_pop3_known_uidls(&self, account_id: &str) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT server_uidl FROM messages WHERE account_id = ?1 AND server_uidl IS NOT NULL AND server_uidl != ''"
        )?;
        let iter = stmt.query_map(params![account_id], |row| row.get::<_, String>(0))?;
        let mut uidls = Vec::new();
        for item in iter {
            uidls.push(item?);
        }
        Ok(uidls)
    }

    pub fn get_folder_imap_server_uids(
        &self,
        account_id: &str,
        folder_id: &str,
    ) -> Result<HashSet<u32>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT server_uid FROM messages
             WHERE account_id = ?1 AND folder_id = ?2 AND server_uid > 0
               AND (server_uidl IS NULL OR server_uidl = '')",
        )?;
        let iter = stmt.query_map(params![account_id, folder_id], |row| row.get::<_, u32>(0))?;
        iter.collect()
    }

    fn hydrate_attachments_and_tags(
        &self,
        conn: &Connection,
        messages: &mut [MessageRecord],
    ) -> Result<()> {
        if messages.is_empty() {
            return Ok(());
        }

        // Scoped IN-clause lookup per returned message slice avoids full-table scans on large stores
        let mut att_map: HashMap<String, Vec<AttachmentRecord>> = HashMap::new();
        let mut tag_map: HashMap<String, Vec<String>> = HashMap::new();

        for chunk in messages.chunks(200) {
            let placeholders = (1..=chunk.len())
                .map(|idx| format!("?{}", idx))
                .collect::<Vec<_>>()
                .join(", ");

            let att_sql = format!(
                "SELECT id, message_id, filename, content_type, size_bytes, local_path, is_downloaded
                 FROM attachments WHERE message_id IN ({})",
                placeholders
            );
            let mut att_stmt = conn.prepare(&att_sql)?;
            let att_iter = att_stmt.query_map(
                rusqlite::params_from_iter(chunk.iter().map(|m| m.id.as_str())),
                |row| {
                    Ok(AttachmentRecord {
                        id: row.get(0)?,
                        message_id: row.get(1)?,
                        filename: row.get(2)?,
                        content_type: row.get(3)?,
                        size_bytes: row.get::<_, i64>(4)? as u64,
                        local_path: row.get(5)?,
                        is_downloaded: row.get::<_, i32>(6)? == 1,
                    })
                },
            )?;
            for item in att_iter {
                let att = item?;
                att_map.entry(att.message_id.clone()).or_default().push(att);
            }

            let tag_sql = format!(
                "SELECT message_id, tag_id FROM message_tags WHERE message_id IN ({})",
                placeholders
            );
            let mut tag_stmt = conn.prepare(&tag_sql)?;
            let tag_iter = tag_stmt.query_map(
                rusqlite::params_from_iter(chunk.iter().map(|m| m.id.as_str())),
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )?;
            for item in tag_iter {
                let (mid, tid) = item?;
                tag_map.entry(mid).or_default().push(tid);
            }
        }

        for msg in messages.iter_mut() {
            if let Some(atts) = att_map.remove(&msg.id) {
                msg.attachments = atts;
            }
            if let Some(tags) = tag_map.remove(&msg.id) {
                msg.tag_ids = tags;
            }
        }

        Ok(())
    }

    fn parse_message_row(row: &rusqlite::Row) -> rusqlite::Result<MessageRecord> {
        let to_json: String = row.get(7)?;
        let cc_json: String = row.get(8)?;
        let bcc_json: String = row.get(9)?;

        Ok(MessageRecord {
            id: row.get(0)?,
            account_id: row.get(1)?,
            folder_id: row.get(2)?,
            server_uid: row.get(3)?,
            server_uidl: row.get(4)?,
            sender_name: row.get(5)?,
            sender_address: row.get(6)?,
            to_recipients: serde_json::from_str(&to_json).unwrap_or_default(),
            cc_recipients: serde_json::from_str(&cc_json).unwrap_or_default(),
            bcc_recipients: serde_json::from_str(&bcc_json).unwrap_or_default(),
            subject: row.get(10)?,
            snippet: row.get(11)?,
            body_text: row.get(12)?,
            body_html: row.get(13)?,
            timestamp: row.get(14)?,
            is_read: row.get::<_, i32>(15)? == 1,
            is_starred: row.get::<_, i32>(16)? == 1,
            is_important: row.get::<_, i32>(17)? == 1,
            is_draft: row.get::<_, i32>(18)? == 1,
            has_attachments: row.get::<_, i32>(19)? == 1,
            size_bytes: row.get::<_, i64>(20)? as u64,
            attachments: Vec::new(),
            tag_ids: Vec::new(),
        })
    }

    /// Fast list-view projection omitting `body_text` and `body_html` (often 90-95% smaller JSON).
    pub fn get_messages_summary(
        &self,
        filter_id: &str,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<MessageRecord>> {
        self.get_messages_inner(filter_id, limit, offset, false)
    }

    pub fn get_messages(
        &self,
        filter_id: &str,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<MessageRecord>> {
        self.get_messages_inner(filter_id, limit, offset, true)
    }

    fn get_messages_inner(
        &self,
        filter_id: &str,
        limit: u32,
        offset: u32,
        include_bodies: bool,
    ) -> Result<Vec<MessageRecord>> {
        let conn = self.conn.lock().unwrap();

        let body_cols = if include_bodies {
            "m.body_text, m.body_html"
        } else {
            "'' AS body_text, NULL AS body_html"
        };
        let base_select = format!(
            "SELECT m.id, m.account_id, m.folder_id, m.server_uid, m.server_uidl, m.sender_name, m.sender_address,
                    m.to_recipients, m.cc_recipients, m.bcc_recipients, m.subject, m.snippet,
                    {body_cols}, m.timestamp, m.is_read, m.is_starred, m.is_important,
                    m.is_draft, m.has_attachments, m.size_bytes
             FROM messages m
             LEFT JOIN folders f ON f.id = m.folder_id "
        );

        let mut list = Vec::new();
        if filter_id.is_empty() || filter_id == "ALL" {
            let sql = format!(
                "{} ORDER BY m.timestamp DESC LIMIT ?1 OFFSET ?2",
                base_select
            );
            let mut stmt = conn.prepare(&sql)?;
            let iter = stmt.query_map(params![limit, offset], Self::parse_message_row)?;
            for item in iter {
                list.push(item?);
            }
        } else if filter_id == "uf_all" {
            let sql = format!(
                "{} WHERE COALESCE(f.folder_type, '') NOT IN ('trash', 'spam') ORDER BY m.timestamp DESC LIMIT ?1 OFFSET ?2",
                base_select
            );
            let mut stmt = conn.prepare(&sql)?;
            let iter = stmt.query_map(params![limit, offset], Self::parse_message_row)?;
            for item in iter {
                list.push(item?);
            }
        } else if filter_id.starts_with("acc_") {
            let sql = format!(
                "{} WHERE m.account_id = ?1 ORDER BY m.timestamp DESC LIMIT ?2 OFFSET ?3",
                base_select
            );
            let mut stmt = conn.prepare(&sql)?;
            let iter =
                stmt.query_map(params![filter_id, limit, offset], Self::parse_message_row)?;
            for item in iter {
                list.push(item?);
            }
        } else if filter_id == "uf_inbox" {
            let sql = format!("{} WHERE f.folder_type = 'inbox' OR m.folder_id LIKE '%inbox%' ORDER BY m.timestamp DESC LIMIT ?1 OFFSET ?2", base_select);
            let mut stmt = conn.prepare(&sql)?;
            let iter = stmt.query_map(params![limit, offset], Self::parse_message_row)?;
            for item in iter {
                list.push(item?);
            }
        } else if filter_id == "uf_sent" {
            let sql = format!("{} WHERE f.folder_type = 'sent' OR m.folder_id LIKE '%sent%' ORDER BY m.timestamp DESC LIMIT ?1 OFFSET ?2", base_select);
            let mut stmt = conn.prepare(&sql)?;
            let iter = stmt.query_map(params![limit, offset], Self::parse_message_row)?;
            for item in iter {
                list.push(item?);
            }
        } else if filter_id == "uf_drafts" {
            let sql = format!("{} WHERE f.folder_type = 'drafts' OR m.is_draft = 1 OR m.folder_id LIKE '%draft%' ORDER BY m.timestamp DESC LIMIT ?1 OFFSET ?2", base_select);
            let mut stmt = conn.prepare(&sql)?;
            let iter = stmt.query_map(params![limit, offset], Self::parse_message_row)?;
            for item in iter {
                list.push(item?);
            }
        } else if filter_id == "uf_archive" {
            let sql = format!("{} WHERE f.folder_type = 'archive' OR m.folder_id LIKE '%archive%' ORDER BY m.timestamp DESC LIMIT ?1 OFFSET ?2", base_select);
            let mut stmt = conn.prepare(&sql)?;
            let iter = stmt.query_map(params![limit, offset], Self::parse_message_row)?;
            for item in iter {
                list.push(item?);
            }
        } else if filter_id == "uf_trash" {
            let sql = format!("{} WHERE f.folder_type = 'trash' OR m.folder_id LIKE '%trash%' OR m.folder_id LIKE '%bin%' ORDER BY m.timestamp DESC LIMIT ?1 OFFSET ?2", base_select);
            let mut stmt = conn.prepare(&sql)?;
            let iter = stmt.query_map(params![limit, offset], Self::parse_message_row)?;
            for item in iter {
                list.push(item?);
            }
        } else if filter_id == "uf_spam" {
            let sql = format!("{} WHERE f.folder_type = 'spam' OR m.folder_id LIKE '%spam%' OR m.folder_id LIKE '%junk%' ORDER BY m.timestamp DESC LIMIT ?1 OFFSET ?2", base_select);
            let mut stmt = conn.prepare(&sql)?;
            let iter = stmt.query_map(params![limit, offset], Self::parse_message_row)?;
            for item in iter {
                list.push(item?);
            }
        } else if filter_id == "uf_starred" {
            let sql = format!(
                "{} WHERE m.is_starred = 1 ORDER BY m.timestamp DESC LIMIT ?1 OFFSET ?2",
                base_select
            );
            let mut stmt = conn.prepare(&sql)?;
            let iter = stmt.query_map(params![limit, offset], Self::parse_message_row)?;
            for item in iter {
                list.push(item?);
            }
        } else if filter_id == "uf_important" {
            let sql = format!(
                "{} WHERE m.is_important = 1 ORDER BY m.timestamp DESC LIMIT ?1 OFFSET ?2",
                base_select
            );
            let mut stmt = conn.prepare(&sql)?;
            let iter = stmt.query_map(params![limit, offset], Self::parse_message_row)?;
            for item in iter {
                list.push(item?);
            }
        } else if filter_id == "uf_unread" {
            let sql = format!(
                "{} WHERE m.is_read = 0 AND COALESCE(f.folder_type, '') NOT IN ('trash', 'spam') ORDER BY m.timestamp DESC LIMIT ?1 OFFSET ?2",
                base_select
            );
            let mut stmt = conn.prepare(&sql)?;
            let iter = stmt.query_map(params![limit, offset], Self::parse_message_row)?;
            for item in iter {
                list.push(item?);
            }
        } else {
            let sql = format!(
                "{} WHERE m.folder_id = ?1 ORDER BY m.timestamp DESC LIMIT ?2 OFFSET ?3",
                base_select
            );
            let mut stmt = conn.prepare(&sql)?;
            let iter =
                stmt.query_map(params![filter_id, limit, offset], Self::parse_message_row)?;
            for item in iter {
                list.push(item?);
            }
        }

        self.hydrate_attachments_and_tags(&conn, &mut list)?;
        Ok(list)
    }

    pub fn search_messages(&self, q: &SearchQuery) -> Result<Vec<MessageRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut conditions = Vec::new();
        let mut sql_params: Vec<rusqlite::types::Value> = Vec::new();

        if let Some(ref acc) = q.account_id {
            if !acc.is_empty() && acc != "ALL" {
                conditions.push("m.account_id = ?".to_string());
                sql_params.push(acc.clone().into());
            }
        }
        if let Some(ref sender) = q.sender {
            let s = sender.trim();
            if !s.is_empty() {
                conditions.push(
                    "(LOWER(m.sender_name) LIKE ? OR LOWER(m.sender_address) LIKE ?)".to_string(),
                );
                let pat = format!("%{}%", s.to_lowercase());
                sql_params.push(pat.clone().into());
                sql_params.push(pat.into());
            }
        }
        if let Some(ref rec) = q.recipient {
            let r = rec.trim();
            if !r.is_empty() {
                conditions.push(
                    "(LOWER(m.to_recipients) LIKE ? OR LOWER(m.cc_recipients) LIKE ?)".to_string(),
                );
                let pat = format!("%{}%", r.to_lowercase());
                sql_params.push(pat.clone().into());
                sql_params.push(pat.into());
            }
        }
        if let Some(ref subj) = q.subject {
            let s = subj.trim();
            if !s.is_empty() {
                conditions.push("LOWER(m.subject) LIKE ?".to_string());
                sql_params.push(format!("%{}%", s.to_lowercase()).into());
            }
        }
        if let Some(ref body) = q.body {
            let b = body.trim();
            if !b.is_empty() {
                conditions
                    .push("(LOWER(m.body_text) LIKE ? OR LOWER(m.snippet) LIKE ?)".to_string());
                let pat = format!("%{}%", b.to_lowercase());
                sql_params.push(pat.clone().into());
                sql_params.push(pat.into());
            }
        }
        if let Some(ref quick) = q.quick_query {
            let qq = quick.trim();
            if !qq.is_empty() {
                if q.use_index.unwrap_or(false) {
                    let fts_query = qq
                        .split_whitespace()
                        .map(|term| format!("\"{}\"", term.replace('\"', "\"\"")))
                        .collect::<Vec<_>>()
                        .join(" AND ");
                    if !fts_query.is_empty() {
                        conditions.push(
                            "m.id IN (SELECT id FROM messages_fts WHERE messages_fts MATCH ?)"
                                .to_string(),
                        );
                        sql_params.push(fts_query.into());
                    }
                } else {
                    conditions.push("(LOWER(m.subject) LIKE ? OR LOWER(m.sender_name) LIKE ? OR LOWER(m.sender_address) LIKE ? OR LOWER(m.body_text) LIKE ?)".to_string());
                    let pat = format!("%{}%", qq.to_lowercase());
                    sql_params.push(pat.clone().into());
                    sql_params.push(pat.clone().into());
                    sql_params.push(pat.clone().into());
                    sql_params.push(pat.into());
                }
            }
        }
        if let Some(has_att) = q.has_attachments {
            conditions.push("m.has_attachments = ?".to_string());
            sql_params.push((if has_att { 1i64 } else { 0i64 }).into());
        }
        if let Some(is_read) = q.is_read {
            conditions.push("m.is_read = ?".to_string());
            sql_params.push((if is_read { 1i64 } else { 0i64 }).into());
        }
        if let Some(df) = q.date_from_ms {
            conditions.push("m.timestamp >= ?".to_string());
            sql_params.push(df.into());
        }
        if let Some(dt) = q.date_to_ms {
            conditions.push("m.timestamp <= ?".to_string());
            sql_params.push(dt.into());
        }
        if let Some(ref tag_id) = q.tag_id {
            if !tag_id.is_empty() {
                conditions.push("EXISTS (SELECT 1 FROM message_tags mt WHERE mt.message_id = m.id AND mt.tag_id = ?)".to_string());
                sql_params.push(tag_id.clone().into());
            }
        }

        let where_clause = if conditions.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", conditions.join(" AND "))
        };
        let limit = q.limit.unwrap_or(500);
        let sql = format!(
            "SELECT m.id, m.account_id, m.folder_id, m.server_uid, m.server_uidl, m.sender_name, m.sender_address,
                    m.to_recipients, m.cc_recipients, m.bcc_recipients, m.subject, m.snippet,
                    m.body_text, m.body_html, m.timestamp, m.is_read, m.is_starred, m.is_important,
                    m.is_draft, m.has_attachments, m.size_bytes
             FROM messages m
             {}
             ORDER BY m.timestamp DESC
             LIMIT {}",
            where_clause, limit
        );

        let mut stmt = conn.prepare(&sql)?;
        let iter = stmt.query_map(
            rusqlite::params_from_iter(sql_params.iter()),
            Self::parse_message_row,
        )?;
        let mut list = Vec::new();
        for item in iter {
            list.push(item?);
        }
        self.hydrate_attachments_and_tags(&conn, &mut list)?;
        Ok(list)
    }

    pub fn get_mailbox_counts(&self) -> Result<MailboxCountsRecord> {
        let conn = self.conn.lock().unwrap();

        let (
            unified_inbox_total, unified_inbox_unread,
            all_mail_total, all_mail_unread,
            unread_total,
            starred_total, starred_unread,
            important_total, important_unread,
            sent_total, drafts_total,
            archive_total, archive_unread,
            scheduled_total, trash_total,
            spam_total, spam_unread,
        ): (i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64) = conn.query_row(
            "SELECT
                COALESCE(SUM(CASE WHEN COALESCE(f.folder_type, '') = 'inbox' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN COALESCE(f.folder_type, '') = 'inbox' AND m.is_read = 0 THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN COALESCE(f.folder_type, '') NOT IN ('trash', 'spam') THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN COALESCE(f.folder_type, '') NOT IN ('trash', 'spam') AND m.is_read = 0 THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN COALESCE(f.folder_type, '') NOT IN ('trash', 'spam') AND m.is_read = 0 THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN m.is_starred = 1 THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN m.is_starred = 1 AND m.is_read = 0 THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN m.is_important = 1 THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN m.is_important = 1 AND m.is_read = 0 THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN COALESCE(f.folder_type, '') = 'sent' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN COALESCE(f.folder_type, '') = 'drafts' OR m.is_draft = 1 THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN COALESCE(f.folder_type, '') = 'archive' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN COALESCE(f.folder_type, '') = 'archive' AND m.is_read = 0 THEN 1 ELSE 0 END), 0),
                0,
                COALESCE(SUM(CASE WHEN COALESCE(f.folder_type, '') = 'trash' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN COALESCE(f.folder_type, '') = 'spam' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN COALESCE(f.folder_type, '') = 'spam' AND m.is_read = 0 THEN 1 ELSE 0 END), 0)
             FROM messages m
             LEFT JOIN folders f ON f.id = m.folder_id",
            [],
            |row| Ok((
                row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?,
                row.get(5)?, row.get(6)?, row.get(7)?, row.get(8)?, row.get(9)?,
                row.get(10)?, row.get(11)?, row.get(12)?, row.get(13)?, row.get(14)?,
                row.get(15)?, row.get(16)?
            )),
        )?;

        let scheduled_outbox: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM outbox WHERE status = 'pending' AND scheduled_at IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);

        let mut acc_stmt = conn.prepare(
            "SELECT a.id,
                    COALESCE(SUM(CASE WHEN m.id IS NOT NULL AND COALESCE(f.folder_type, '') NOT IN ('trash', 'spam') THEN 1 ELSE 0 END), 0) AS total_cnt,
                    COALESCE(SUM(CASE WHEN m.id IS NOT NULL AND m.is_read = 0 AND COALESCE(f.folder_type, '') NOT IN ('trash', 'spam') THEN 1 ELSE 0 END), 0) AS unread_cnt
             FROM accounts a
             LEFT JOIN messages m ON m.account_id = a.id
             LEFT JOIN folders f ON f.id = m.folder_id
             GROUP BY a.id"
        )?;

        let acc_iter = acc_stmt.query_map([], |row| {
            Ok(AccountCountRecord {
                account_id: row.get(0)?,
                total_count: row.get::<_, i64>(1)? as u32,
                unread_count: row.get::<_, i64>(2)? as u32,
            })
        })?;

        let mut account_counts = Vec::new();
        for item in acc_iter {
            account_counts.push(item?);
        }

        Ok(MailboxCountsRecord {
            unified_inbox_total: unified_inbox_total as u32,
            unified_inbox_unread: unified_inbox_unread as u32,
            all_mail_total: all_mail_total as u32,
            all_mail_unread: all_mail_unread as u32,
            unread_total: unread_total as u32,
            starred_total: starred_total as u32,
            starred_unread: starred_unread as u32,
            important_total: important_total as u32,
            important_unread: important_unread as u32,
            sent_total: sent_total as u32,
            drafts_total: drafts_total as u32,
            archive_total: archive_total as u32,
            archive_unread: archive_unread as u32,
            scheduled_total: (scheduled_total + scheduled_outbox) as u32,
            trash_total: trash_total as u32,
            spam_total: spam_total as u32,
            spam_unread: spam_unread as u32,
            account_counts,
        })
    }

    pub fn set_read(&self, message_id: &str, is_read: bool) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "UPDATE messages SET is_read = ?1 WHERE id = ?2",
                params![is_read as i32, message_id],
            )?;
        }
        self.queue_cst_delta(crate::storage::cst_format::CstDeltaFrame {
            flag_updates: vec![crate::storage::cst_format::CstFlagDelta {
                message_id: message_id.to_string(),
                is_read: Some(is_read),
                ..Default::default()
            }],
            ..Default::default()
        })
    }

    pub fn set_starred(&self, message_id: &str, is_starred: bool) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "UPDATE messages SET is_starred = ?1 WHERE id = ?2",
                params![is_starred as i32, message_id],
            )?;
        }
        self.queue_cst_delta(crate::storage::cst_format::CstDeltaFrame {
            flag_updates: vec![crate::storage::cst_format::CstFlagDelta {
                message_id: message_id.to_string(),
                is_starred: Some(is_starred),
                ..Default::default()
            }],
            ..Default::default()
        })
    }

    pub fn set_important(&self, message_id: &str, is_important: bool) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "UPDATE messages SET is_important = ?1 WHERE id = ?2",
                params![is_important as i32, message_id],
            )?;
        }
        self.queue_cst_delta(crate::storage::cst_format::CstDeltaFrame {
            flag_updates: vec![crate::storage::cst_format::CstFlagDelta {
                message_id: message_id.to_string(),
                is_important: Some(is_important),
                ..Default::default()
            }],
            ..Default::default()
        })
    }

    /// Moves a message to either an explicit folder ID or a unified folder token (e.g. `uf_trash`, `uf_archive`).
    pub fn move_message(&self, message_id: &str, target_folder_id: &str) -> Result<String> {
        let _batch = self.begin_cst_batch();
        let resolved_folder = if target_folder_id.starts_with("uf_") {
            let ftype = match target_folder_id {
                "uf_inbox" => "inbox",
                "uf_sent" => "sent",
                "uf_drafts" => "drafts",
                "uf_archive" => "archive",
                "uf_trash" => "trash",
                "uf_spam" => "spam",
                _ => "inbox",
            };
            let account_id: String = {
                let conn = self.conn.lock().unwrap();
                conn.query_row(
                    "SELECT account_id FROM messages WHERE id = ?1",
                    params![message_id],
                    |r| r.get(0),
                )?
            };
            let cap_name = format!("{}{}", &ftype[..1].to_uppercase(), &ftype[1..]);
            self.ensure_account_folder(&account_id, ftype, &cap_name, &cap_name)?
        } else {
            target_folder_id.to_string()
        };

        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "UPDATE messages SET folder_id = ?1 WHERE id = ?2",
                params![resolved_folder, message_id],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(resolved_folder)
    }

    pub fn delete_message(&self, message_id: &str) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute("DELETE FROM messages WHERE id = ?1", params![message_id])?;
            let _ = conn.execute(
                "DELETE FROM messages_fts WHERE id = ?1",
                params![message_id],
            );
        }
        self.queue_cst_delta(crate::storage::cst_format::CstDeltaFrame {
            deleted_message_ids: vec![message_id.to_string()],
            ..Default::default()
        })
    }

    pub fn delete_folder_messages(&self, account_id: &str, folder_id: &str) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            let _ = conn.execute(
                "DELETE FROM messages_fts WHERE id IN (SELECT id FROM messages WHERE account_id = ?1 AND folder_id = ?2)",
                params![account_id, folder_id],
            );
            conn.execute(
                "DELETE FROM messages WHERE account_id = ?1 AND folder_id = ?2",
                params![account_id, folder_id],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn reconcile_folder_flags(
        &self,
        account_id: &str,
        folder_id: &str,
        flags: &[(u32, bool, bool)],
    ) -> Result<u32> {
        if flags.is_empty() {
            return Ok(0);
        }
        let updated = {
            let mut conn = self.conn.lock().unwrap();
            let tx = conn.transaction()?;
            let mut updated: u32 = 0;
            {
                let mut stmt = tx.prepare_cached(
                    "UPDATE messages
                     SET is_read = ?1, is_starred = ?2
                     WHERE account_id = ?3 AND folder_id = ?4 AND server_uid = ?5
                       AND (is_read != ?1 OR is_starred != ?2)",
                )?;
                for &(uid, is_read, is_starred) in flags {
                    let rows = stmt.execute(params![
                        is_read as i32,
                        is_starred as i32,
                        account_id,
                        folder_id,
                        uid,
                    ])?;
                    updated += rows as u32;
                }
            }
            tx.commit()?;
            updated
        };
        if updated > 0 {
            self.mark_cst_mutated()?;
        }
        Ok(updated)
    }

    pub fn get_message_sync_meta(
        &self,
        message_id: &str,
    ) -> Result<Option<(String, String, u32, String, Option<String>)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT m.account_id, m.folder_id, m.server_uid, COALESCE(f.server_path, ''), m.server_uidl
             FROM messages m
             LEFT JOIN folders f ON m.folder_id = f.id
             WHERE m.id = ?1",
        )?;
        let mut rows = stmt.query(params![message_id])?;
        if let Some(row) = rows.next()? {
            Ok(Some((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            )))
        } else {
            Ok(None)
        }
    }

    // -----------------------------------------------------------------------
    // Tags
    // -----------------------------------------------------------------------
    pub fn get_tags(&self) -> Result<Vec<TagRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT id, name, color, is_system FROM tags ORDER BY name ASC")?;
        let iter = stmt.query_map([], |row| {
            Ok(TagRecord {
                id: row.get(0)?,
                name: row.get(1)?,
                color: row.get(2)?,
                is_system: row.get::<_, i32>(3)? == 1,
            })
        })?;
        let mut list = Vec::new();
        for item in iter {
            list.push(item?);
        }
        Ok(list)
    }

    pub fn save_tag(&self, tag: &TagRecord) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "INSERT OR REPLACE INTO tags (id, name, color, is_system) VALUES (?1, ?2, ?3, ?4)",
                params![tag.id, tag.name, tag.color, tag.is_system as i32],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn add_message_tag(&self, message_id: &str, tag_id: &str) -> Result<bool> {
        let inserted = {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "INSERT OR IGNORE INTO message_tags (message_id, tag_id) VALUES (?1, ?2)",
                params![message_id, tag_id],
            )?
        };
        if inserted > 0 {
            self.mark_cst_mutated()?;
        }
        Ok(inserted > 0)
    }

    pub fn remove_message_tag(&self, message_id: &str, tag_id: &str) -> Result<bool> {
        let deleted = {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "DELETE FROM message_tags WHERE message_id = ?1 AND tag_id = ?2",
                params![message_id, tag_id],
            )?
        };
        if deleted > 0 {
            self.mark_cst_mutated()?;
        }
        Ok(deleted > 0)
    }

    pub fn resolve_tag_id(&self, tag_id_or_name: &str) -> Result<Option<String>> {
        let trimmed = tag_id_or_name.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let conn = self.conn.lock().unwrap();
        let found: Option<String> = conn
            .query_row(
                "SELECT id FROM tags WHERE id = ?1 OR LOWER(name) = LOWER(?1) LIMIT 1",
                params![trimmed],
                |r| r.get(0),
            )
            .ok();
        Ok(found)
    }

    pub fn get_folder_info(&self, folder_id: &str) -> Result<Option<(String, String)>> {
        let conn = self.conn.lock().unwrap();
        let found = conn
            .query_row(
                "SELECT name, folder_type FROM folders WHERE id = ?1 LIMIT 1",
                params![folder_id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .ok();
        Ok(found)
    }

    pub fn toggle_message_tag(&self, message_id: &str, tag_id: &str) -> Result<bool> {
        let added = {
            let conn = self.conn.lock().unwrap();
            let exists: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM message_tags WHERE message_id = ?1 AND tag_id = ?2)",
                params![message_id, tag_id],
                |r| Ok(r.get::<_, i32>(0)? == 1),
            )?;
            if exists {
                conn.execute(
                    "DELETE FROM message_tags WHERE message_id = ?1 AND tag_id = ?2",
                    params![message_id, tag_id],
                )?;
                false
            } else {
                conn.execute(
                    "INSERT INTO message_tags (message_id, tag_id) VALUES (?1, ?2)",
                    params![message_id, tag_id],
                )?;
                true
            }
        };
        self.mark_cst_mutated()?;
        Ok(added)
    }

    // -----------------------------------------------------------------------
    // Sync State & Outbox
    // -----------------------------------------------------------------------
    pub fn get_sync_state(
        &self,
        account_id: &str,
        folder_id: &str,
    ) -> Result<Option<SyncStateRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT highest_uid, uid_validity, last_sync_time, COALESCE(backfill_cursor_uid, 0)
             FROM sync_state WHERE account_id = ?1 AND folder_id = ?2",
        )?;

        let mut rows = stmt.query(params![account_id, folder_id])?;
        if let Some(row) = rows.next()? {
            Ok(Some(SyncStateRecord {
                account_id: account_id.to_string(),
                folder_id: folder_id.to_string(),
                highest_uid: row.get(0)?,
                uid_validity: row.get(1)?,
                last_sync_time: row.get(2)?,
                backfill_cursor_uid: row.get(3)?,
            }))
        } else {
            Ok(None)
        }
    }

    pub fn update_sync_state(&self, state: &SyncStateRecord) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "INSERT OR REPLACE INTO sync_state
                 (account_id, folder_id, highest_uid, uid_validity, last_sync_time, backfill_cursor_uid)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    state.account_id,
                    state.folder_id,
                    state.highest_uid,
                    state.uid_validity,
                    state.last_sync_time,
                    state.backfill_cursor_uid
                ],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn enqueue_outbox(&self, msg: &OutboxMessageRecord) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            let to_json = serde_json::to_string(&msg.to_recipients).unwrap_or_default();
            let cc_json = serde_json::to_string(&msg.cc_recipients).unwrap_or_default();
            let bcc_json = serde_json::to_string(&msg.bcc_recipients).unwrap_or_default();

            conn.execute(
                "INSERT INTO outbox (id, account_id, to_recipients, cc_recipients, bcc_recipients, subject, body_text, body_html, attachments_json, status, created_at, scheduled_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    msg.id, msg.account_id, to_json, cc_json, bcc_json,
                    msg.subject, msg.body_text, msg.body_html, msg.attachments_json,
                    msg.status, msg.created_at, msg.scheduled_at
                ],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn get_pending_outbox(&self) -> Result<Vec<OutboxMessageRecord>> {
        let conn = self.conn.lock().unwrap();
        let now_ms = chrono::Utc::now().timestamp_millis();
        let mut stmt = conn.prepare(
            "SELECT id, account_id, to_recipients, cc_recipients, bcc_recipients, subject, body_text, body_html, attachments_json, status, error_message, created_at, scheduled_at
             FROM outbox
             WHERE status = 'pending' AND (scheduled_at IS NULL OR scheduled_at <= ?1)
             ORDER BY created_at ASC"
        )?;

        let iter = stmt.query_map(params![now_ms], |row| {
            let to_json: String = row.get(2)?;
            let cc_json: String = row.get(3)?;
            let bcc_json: String = row.get(4)?;

            Ok(OutboxMessageRecord {
                id: row.get(0)?,
                account_id: row.get(1)?,
                to_recipients: serde_json::from_str(&to_json).unwrap_or_default(),
                cc_recipients: serde_json::from_str(&cc_json).unwrap_or_default(),
                bcc_recipients: serde_json::from_str(&bcc_json).unwrap_or_default(),
                subject: row.get(5)?,
                body_text: row.get(6)?,
                body_html: row.get(7)?,
                attachments_json: row.get(8)?,
                status: row.get(9)?,
                error_message: row.get(10)?,
                created_at: row.get(11)?,
                scheduled_at: row.get(12)?,
            })
        })?;

        let mut list = Vec::new();
        for item in iter {
            list.push(item?);
        }
        Ok(list)
    }

    pub fn set_outbox_status(&self, id: &str, status: &str, error: Option<&str>) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "UPDATE outbox SET status = ?1, error_message = ?2 WHERE id = ?3",
                params![status, error, id],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Account Management
    // -----------------------------------------------------------------------
    pub fn update_account(&self, acc: &AccountRecord) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "UPDATE accounts SET display_name = ?1, provider_type = ?2, incoming_protocol = ?3,
                                    auth_mode = ?4, imap_host = ?5, imap_port = ?6, imap_ssl = ?7,
                                    smtp_host = ?8, smtp_port = ?9, smtp_ssl = ?10, is_active = ?11,
                                    incoming_username = ?12, incoming_security = ?13,
                                    smtp_username = ?14, smtp_security = ?15,
                                    smtp_auth_mode = ?16, leave_on_server = ?17,
                                    oauth_config_json = ?18
                 WHERE id = ?19",
                params![
                    acc.display_name,
                    acc.provider_type,
                    acc.incoming_protocol,
                    acc.auth_mode,
                    acc.imap_host,
                    acc.imap_port,
                    acc.imap_ssl as i32,
                    acc.smtp_host,
                    acc.smtp_port,
                    acc.smtp_ssl as i32,
                    acc.is_active as i32,
                    acc.incoming_username,
                    acc.incoming_security,
                    acc.smtp_username,
                    acc.smtp_security,
                    acc.smtp_auth_mode,
                    acc.leave_on_server as i32,
                    acc.oauth_config_json,
                    acc.id
                ],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Persistent Settings
    // -----------------------------------------------------------------------
    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT value FROM settings WHERE key = ?1")?;
        let mut rows = stmt.query(params![key])?;
        if let Some(row) = rows.next()? {
            Ok(Some(row.get(0)?))
        } else {
            Ok(None)
        }
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
                params![key, value],
            )?;
        }
        let mut settings_set = HashMap::new();
        settings_set.insert(key.to_string(), value.to_string());
        self.queue_cst_delta(crate::storage::cst_format::CstDeltaFrame {
            settings_set,
            ..Default::default()
        })
    }

    pub fn get_all_settings(&self) -> Result<HashMap<String, String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT key, value FROM settings")?;
        let iter = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;

        let mut map = HashMap::new();
        for item in iter {
            let (k, v) = item?;
            map.insert(k, v);
        }
        Ok(map)
    }

    // -----------------------------------------------------------------------
    // Persistent Tasks
    // -----------------------------------------------------------------------
    pub fn get_tasks(&self) -> Result<Vec<TaskRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, list_name, title, notes, due_date, priority, reminder, is_completed, subtasks_json, created_at, updated_at
             FROM tasks ORDER BY updated_at DESC"
        )?;
        let iter = stmt.query_map([], |row| {
            Ok(TaskRecord {
                id: row.get(0)?,
                list_name: row.get(1)?,
                title: row.get(2)?,
                notes: row.get(3)?,
                due_date: row.get(4)?,
                priority: row.get(5)?,
                reminder: row.get(6)?,
                is_completed: row.get::<_, i32>(7)? == 1,
                subtasks_json: row.get(8)?,
                created_at: row.get(9)?,
                updated_at: row.get(10)?,
            })
        })?;
        let mut list = Vec::new();
        for item in iter {
            list.push(item?);
        }
        Ok(list)
    }

    pub fn save_task(&self, task: &TaskRecord) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "INSERT OR REPLACE INTO tasks (id, list_name, title, notes, due_date, priority, reminder, is_completed, subtasks_json, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    task.id, task.list_name, task.title, task.notes, task.due_date,
                    task.priority, task.reminder, task.is_completed as i32,
                    task.subtasks_json, task.created_at, task.updated_at
                ],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn delete_task(&self, id: &str) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute("DELETE FROM tasks WHERE id = ?1", params![id])?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Dynamic Calendar & Events
    // -----------------------------------------------------------------------
    pub fn get_calendars(&self) -> Result<Vec<CalendarRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, account_id, name, color, is_visible FROM calendars ORDER BY name ASC",
        )?;

        let iter = stmt.query_map([], |row| {
            Ok(CalendarRecord {
                id: row.get(0)?,
                account_id: row.get(1)?,
                name: row.get(2)?,
                color: row.get(3)?,
                is_visible: row.get::<_, i32>(4)? == 1,
            })
        })?;

        let mut list = Vec::new();
        for item in iter {
            list.push(item?);
        }
        Ok(list)
    }

    pub fn save_calendar(&self, cal: &CalendarRecord) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "INSERT OR REPLACE INTO calendars (id, account_id, name, color, is_visible)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    cal.id,
                    cal.account_id,
                    cal.name,
                    cal.color,
                    cal.is_visible as i32
                ],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn delete_calendar(&self, id: &str) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute("DELETE FROM calendars WHERE id = ?1", params![id])?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn get_events(&self, start_ts: i64, end_ts: i64) -> Result<Vec<CalendarEventRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, calendar_id, title, description, location, start_time, end_time,
                    is_all_day, color, recurrence_rule, reminders, created_at, updated_at
             FROM calendar_events
             WHERE end_time >= ?1 AND start_time <= ?2
             ORDER BY start_time ASC",
        )?;

        let iter = stmt.query_map(params![start_ts, end_ts], |row| {
            Ok(CalendarEventRecord {
                id: row.get(0)?,
                calendar_id: row.get(1)?,
                title: row.get(2)?,
                description: row.get(3)?,
                location: row.get(4)?,
                start_time: row.get(5)?,
                end_time: row.get(6)?,
                is_all_day: row.get::<_, i32>(7)? == 1,
                color: row.get(8)?,
                recurrence_rule: row.get(9)?,
                reminders: row.get(10)?,
                created_at: row.get(11)?,
                updated_at: row.get(12)?,
            })
        })?;

        let mut list = Vec::new();
        for item in iter {
            list.push(item?);
        }
        Ok(list)
    }

    pub fn save_event(&self, event: &CalendarEventRecord) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "INSERT OR REPLACE INTO calendar_events (
                    id, calendar_id, title, description, location, start_time, end_time,
                    is_all_day, color, recurrence_rule, reminders, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                params![
                    event.id,
                    event.calendar_id,
                    event.title,
                    event.description,
                    event.location,
                    event.start_time,
                    event.end_time,
                    event.is_all_day as i32,
                    event.color,
                    event.recurrence_rule,
                    event.reminders,
                    event.created_at,
                    event.updated_at
                ],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn delete_event(&self, id: &str) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute("DELETE FROM calendar_events WHERE id = ?1", params![id])?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn save_contacts_batch(&self, contacts: &[ImportedContactRecord]) -> Result<u32> {
        let saved = {
            let mut conn = self.conn.lock().unwrap();
            let tx = conn.transaction()?;
            let mut saved = 0u32;
            for c in contacts {
                let updated_at = if c.updated_at > 0 {
                    c.updated_at
                } else {
                    c.created_at
                };
                tx.execute(
                    "INSERT OR REPLACE INTO contacts (
                        id, account_id, remote_id, etag, display_name, email, phone, company, notes, photo_path, created_at, updated_at
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                    params![
                        c.id,
                        c.account_id,
                        c.remote_id,
                        c.etag,
                        c.display_name,
                        c.email,
                        c.phone,
                        c.company,
                        c.notes,
                        c.photo_path,
                        c.created_at,
                        updated_at,
                    ],
                )?;
                saved += 1;
            }
            tx.commit()?;
            saved
        };
        if saved > 0 {
            self.mark_cst_mutated()?;
        }
        Ok(saved)
    }

    pub fn get_contacts(&self) -> Result<Vec<ImportedContactRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, account_id, remote_id, etag, display_name, email, phone, company, notes, photo_path, created_at, updated_at
             FROM contacts ORDER BY lower(display_name), lower(email), id",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(ImportedContactRecord {
                id: row.get(0)?,
                account_id: row.get(1)?,
                remote_id: row.get(2)?,
                etag: row.get(3)?,
                display_name: row.get(4)?,
                email: row.get(5)?,
                phone: row.get(6)?,
                company: row.get(7)?,
                notes: row.get(8)?,
                photo_path: row.get(9)?,
                created_at: row.get(10)?,
                updated_at: row.get(11)?,
            })
        })?;
        rows.collect()
    }

    pub fn save_contact(&self, contact: &ImportedContactRecord) -> Result<()> {
        self.save_contacts_batch(std::slice::from_ref(contact))?;
        Ok(())
    }

    pub fn delete_contact(&self, id: &str) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute("DELETE FROM contacts WHERE id = ?1", params![id])?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Folder Management (Phase 5)
    // -------------------------------------------------------------------------

    pub fn create_folder(
        &self,
        account_id: &str,
        name: &str,
        parent_id: Option<&str>,
        is_local_only: bool,
    ) -> Result<FolderRecord> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(rusqlite::Error::InvalidParameterName(
                "Folder name cannot be empty".to_string(),
            ));
        }
        let id = format!("fld_{}_{}", account_id, uuid::Uuid::new_v4());
        let (server_path, clean_parent) = {
            let conn = self.conn.lock().unwrap();
            let parent_path: Option<String> = if let Some(pid) = parent_id.filter(|s| !s.is_empty())
            {
                conn.query_row(
                    "SELECT server_path FROM folders WHERE id = ?1 AND account_id = ?2",
                    params![pid, account_id],
                    |r| r.get(0),
                )
                .ok()
            } else {
                None
            };
            let server_path = match parent_path {
                Some(p) if !p.is_empty() => format!("{p}/{trimmed}"),
                _ => trimmed.to_string(),
            };
            let clean_parent = parent_id.filter(|s| !s.is_empty()).map(|s| s.to_string());
            conn.execute(
                "INSERT INTO folders (id, account_id, name, server_path, folder_type, total_count, unread_count, parent_id, is_favorite, is_local_only, sort_order)
                 VALUES (?1, ?2, ?3, ?4, 'custom', 0, 0, ?5, 0, ?6, 0)",
                params![id, account_id, trimmed, server_path, clean_parent, is_local_only as i32],
            )?;
            (server_path, clean_parent)
        };
        self.mark_cst_mutated()?;
        Ok(FolderRecord {
            id,
            account_id: account_id.to_string(),
            name: trimmed.to_string(),
            server_path,
            folder_type: "custom".to_string(),
            total_count: 0,
            unread_count: 0,
            parent_id: clean_parent,
            is_favorite: false,
            is_local_only,
            sort_order: 0,
        })
    }

    pub fn rename_folder(&self, folder_id: &str, new_name: &str) -> Result<()> {
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            return Err(rusqlite::Error::InvalidParameterName(
                "Folder name cannot be empty".to_string(),
            ));
        }
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "UPDATE folders SET name = ?1 WHERE id = ?2",
                params![trimmed, folder_id],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn delete_folder(&self, folder_id: &str) -> Result<()> {
        let _batch = self.begin_cst_batch();
        let (account_id, ftype): (String, String) = {
            let conn = self.conn.lock().unwrap();
            conn.query_row(
                "SELECT account_id, folder_type FROM folders WHERE id = ?1",
                params![folder_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?
        };
        if matches!(
            ftype.as_str(),
            "inbox" | "sent" | "drafts" | "trash" | "spam" | "archive"
        ) {
            return Err(rusqlite::Error::InvalidParameterName(
                "System folders cannot be deleted".to_string(),
            ));
        }
        // Move messages to Trash before deleting the custom folder so no mail is lost.
        let trash_id = self.ensure_account_folder(&account_id, "trash", "Trash", "Trash")?;
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "UPDATE messages SET folder_id = ?1 WHERE folder_id = ?2",
                params![trash_id, folder_id],
            )?;
            // Re-parent any child folders to NULL (top-level)
            conn.execute(
                "UPDATE folders SET parent_id = NULL WHERE parent_id = ?1",
                params![folder_id],
            )?;
            conn.execute("DELETE FROM folders WHERE id = ?1", params![folder_id])?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn move_folder(&self, folder_id: &str, new_parent_id: Option<&str>) -> Result<()> {
        let clean_parent = new_parent_id.filter(|s| !s.is_empty());
        if clean_parent == Some(folder_id) {
            return Err(rusqlite::Error::InvalidParameterName(
                "A folder cannot be moved into itself".to_string(),
            ));
        }
        {
            let conn = self.conn.lock().unwrap();
            // Prevent circular hierarchy by walking ancestors of new_parent_id
            if let Some(mut cur) = clean_parent.map(|s| s.to_string()) {
                for _ in 0..32 {
                    if cur == folder_id {
                        return Err(rusqlite::Error::InvalidParameterName(
                            "Cannot move a folder into one of its descendants".to_string(),
                        ));
                    }
                    let next: Option<String> = conn
                        .query_row(
                            "SELECT parent_id FROM folders WHERE id = ?1",
                            params![cur],
                            |r| r.get(0),
                        )
                        .ok()
                        .flatten();
                    match next {
                        Some(n) if !n.is_empty() => cur = n,
                        _ => break,
                    }
                }
            }
            conn.execute(
                "UPDATE folders SET parent_id = ?1 WHERE id = ?2",
                params![clean_parent, folder_id],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn set_folder_favorite(&self, folder_id: &str, is_favorite: bool) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "UPDATE folders SET is_favorite = ?1 WHERE id = ?2",
                params![is_favorite as i32, folder_id],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn copy_message(&self, message_id: &str, target_folder_id: &str) -> Result<String> {
        let resolved_folder = if target_folder_id.starts_with("uf_") {
            let ftype = match target_folder_id {
                "uf_inbox" => "inbox",
                "uf_sent" => "sent",
                "uf_drafts" => "drafts",
                "uf_archive" => "archive",
                "uf_trash" => "trash",
                "uf_spam" => "spam",
                _ => "inbox",
            };
            let account_id: String = {
                let conn = self.conn.lock().unwrap();
                conn.query_row(
                    "SELECT account_id FROM messages WHERE id = ?1",
                    params![message_id],
                    |r| r.get(0),
                )?
            };
            let cap_name = format!("{}{}", &ftype[..1].to_uppercase(), &ftype[1..]);
            self.ensure_account_folder(&account_id, ftype, &cap_name, &cap_name)?
        } else {
            target_folder_id.to_string()
        };

        let new_id = format!("copy_{}", uuid::Uuid::new_v4());
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO messages (
                    id, account_id, folder_id, server_uid, server_uidl, sender_name, sender_address,
                    to_recipients, cc_recipients, bcc_recipients, subject, snippet, body_text, body_html,
                    timestamp, is_read, is_starred, is_important, is_draft, has_attachments, size_bytes
                 )
                 SELECT ?1, account_id, ?2, 0, NULL, sender_name, sender_address,
                        to_recipients, cc_recipients, bcc_recipients, subject, snippet, body_text, body_html,
                        timestamp, is_read, is_starred, is_important, is_draft, has_attachments, size_bytes
                 FROM messages WHERE id = ?3",
                params![new_id, resolved_folder, message_id],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(new_id)
    }

    pub fn move_messages_batch(
        &self,
        message_ids: &[String],
        target_folder_id: &str,
    ) -> Result<usize> {
        let _batch = self.begin_cst_batch();
        let mut moved = 0;
        for id in message_ids {
            if self.move_message(id, target_folder_id).is_ok() {
                moved += 1;
            }
        }
        Ok(moved)
    }

    pub fn copy_messages_batch(
        &self,
        message_ids: &[String],
        target_folder_id: &str,
    ) -> Result<usize> {
        let _batch = self.begin_cst_batch();
        let mut copied = 0;
        for id in message_ids {
            if self.copy_message(id, target_folder_id).is_ok() {
                copied += 1;
            }
        }
        Ok(copied)
    }

    // -------------------------------------------------------------------------
    // Mail Rules (Phase 4)
    // -------------------------------------------------------------------------

    pub fn get_mail_rules(&self) -> Result<Vec<crate::storage::rules::MailRuleRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, name, enabled, priority, match_mode, conditions_json,
                    COALESCE(condition_groups_json, '[]'), actions_json,
                    stop_processing, created_at, updated_at
             FROM mail_rules
             ORDER BY priority ASC, created_at ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            let cond_raw: String = row.get(5)?;
            let groups_raw: String = row.get(6)?;
            let act_raw: String = row.get(7)?;
            let conditions = serde_json::from_str(&cond_raw).unwrap_or_default();
            let condition_groups = serde_json::from_str(&groups_raw).unwrap_or_default();
            let actions = serde_json::from_str(&act_raw).unwrap_or_default();
            Ok(crate::storage::rules::MailRuleRecord {
                id: row.get(0)?,
                name: row.get(1)?,
                enabled: row.get::<_, i32>(2)? != 0,
                priority: row.get(3)?,
                match_mode: row.get(4)?,
                conditions,
                condition_groups,
                actions,
                stop_processing: row.get::<_, i32>(8)? != 0,
                created_at: row.get(9)?,
                updated_at: row.get(10)?,
            })
        })?;
        rows.collect()
    }

    pub fn save_mail_rule(&self, rule: &crate::storage::rules::MailRuleRecord) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            let now = chrono::Utc::now().timestamp();
            let cond_json =
                serde_json::to_string(&rule.conditions).unwrap_or_else(|_| "[]".to_string());
            let groups_json =
                serde_json::to_string(&rule.condition_groups).unwrap_or_else(|_| "[]".to_string());
            let act_json =
                serde_json::to_string(&rule.actions).unwrap_or_else(|_| "[]".to_string());
            let created = if rule.created_at > 0 {
                rule.created_at
            } else {
                now
            };
            conn.execute(
                "INSERT OR REPLACE INTO mail_rules (
                    id, name, enabled, priority, match_mode, conditions_json, condition_groups_json,
                    actions_json, stop_processing, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    rule.id,
                    rule.name,
                    rule.enabled as i32,
                    rule.priority,
                    rule.match_mode,
                    cond_json,
                    groups_json,
                    act_json,
                    rule.stop_processing as i32,
                    created,
                    now
                ],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn delete_mail_rule(&self, rule_id: &str) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute("DELETE FROM mail_rules WHERE id = ?1", params![rule_id])?;
            conn.execute(
                "DELETE FROM rule_executions WHERE rule_id = ?1",
                params![rule_id],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn reorder_mail_rules(&self, ordered_ids: &[String]) -> Result<()> {
        {
            let mut conn = self.conn.lock().unwrap();
            let tx = conn.transaction()?;
            for (idx, id) in ordered_ids.iter().enumerate() {
                tx.execute(
                    "UPDATE mail_rules SET priority = ?1 WHERE id = ?2",
                    params![idx as i32, id],
                )?;
            }
            tx.commit()?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn has_rule_executed(&self, message_id: &str, rule_id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let found: Option<i32> = conn
            .query_row(
                "SELECT 1 FROM rule_executions WHERE message_id = ?1 AND rule_id = ?2",
                params![message_id, rule_id],
                |r| r.get(0),
            )
            .ok();
        Ok(found.is_some())
    }

    pub fn record_rule_execution(&self, message_id: &str, rule_id: &str) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            let now = chrono::Utc::now().timestamp();
            conn.execute(
                "INSERT OR IGNORE INTO rule_executions (message_id, rule_id, applied_at) VALUES (?1, ?2, ?3)",
                params![message_id, rule_id, now],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn has_rule_action_executed(
        &self,
        message_id: &str,
        rule_id: &str,
        action_token: &str,
    ) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT actions_taken_json FROM rule_execution_logs
             WHERE message_id = ?1 AND rule_id = ?2 AND matched = 1",
        )?;
        let rows = stmt.query_map(params![message_id, rule_id], |r| r.get::<_, String>(0))?;
        for raw in rows.flatten() {
            if let Ok(actions) = serde_json::from_str::<Vec<String>>(&raw) {
                if actions
                    .iter()
                    .any(|a| a == action_token || a.starts_with(action_token))
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    pub fn get_message_by_id(&self, id: &str) -> Result<Option<MessageRecord>> {
        let conn = self.conn.lock().unwrap();
        let sql = "SELECT m.id, m.account_id, m.folder_id, m.server_uid, m.server_uidl, m.sender_name, m.sender_address,
                          m.to_recipients, m.cc_recipients, m.bcc_recipients, m.subject, m.snippet,
                          m.body_text, m.body_html, m.timestamp, m.is_read, m.is_starred, m.is_important,
                          m.is_draft, m.has_attachments, m.size_bytes
                   FROM messages m
                   WHERE m.id = ?1 LIMIT 1";
        let mut stmt = conn.prepare(sql)?;
        let mut rows = stmt.query_map(params![id], Self::parse_message_row)?;
        if let Some(row) = rows.next() {
            let mut list = vec![row?];
            self.hydrate_attachments_and_tags(&conn, &mut list)?;
            Ok(list.into_iter().next())
        } else {
            Ok(None)
        }
    }

    // -------------------------------------------------------------------------
    // Extended Metadata, Categories, Pinning, Snoozing, Search, Identities,
    // Saved Searches, Rule Logs, Workflows, Templates, Signatures, Contact Groups
    // -------------------------------------------------------------------------

    pub fn get_all_attachment_records(&self) -> Result<Vec<AttachmentRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, message_id, filename, content_type, size_bytes, local_path, is_downloaded
             FROM attachments",
        )?;
        let iter = stmt.query_map([], |row| {
            Ok(AttachmentRecord {
                id: row.get(0)?,
                message_id: row.get(1)?,
                filename: row.get(2)?,
                content_type: row.get(3)?,
                size_bytes: row.get::<_, i64>(4)? as u64,
                local_path: row.get(5)?,
                is_downloaded: row.get::<_, i32>(6)? == 1,
            })
        })?;
        iter.collect()
    }

    pub fn get_message_extended_meta(
        &self,
        message_id: &str,
    ) -> Result<Option<MessageExtendedMeta>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT COALESCE(category, 'primary'), COALESCE(category_overridden, 0),
                    COALESCE(is_pinned, 0), snoozed_until,
                    thread_id, list_id, COALESCE(spam_status, 'clean'), raw_headers
             FROM messages WHERE id = ?1",
        )?;
        let mut rows = stmt.query(params![message_id])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let mut att_stmt = conn.prepare(
            "SELECT id, filename, content_type, local_path, content_id
             FROM attachments WHERE message_id = ?1 AND (content_id IS NOT NULL OR is_inline = 1)",
        )?;
        let inline_cids = att_stmt
            .query_map(params![message_id], |r| {
                let id: String = r.get(0)?;
                let filename: String = r.get(1)?;
                let content_type: String = r.get(2)?;
                let local_path: Option<String> = r.get(3)?;
                let cid: Option<String> = r.get(4)?;
                Ok(InlineCidRef {
                    content_id: cid.unwrap_or_else(|| filename.clone()),
                    attachment_id: id,
                    filename,
                    content_type,
                    local_path,
                })
            })?
            .filter_map(|r| r.ok())
            .collect();

        Ok(Some(MessageExtendedMeta {
            message_id: message_id.to_string(),
            category: row.get(0)?,
            category_overridden: row.get::<_, i32>(1)? != 0,
            is_pinned: row.get::<_, i32>(2)? != 0,
            snoozed_until: row.get(3)?,
            thread_id: row.get(4)?,
            list_id: row.get(5)?,
            spam_status: row.get(6)?,
            raw_headers: row.get(7)?,
            inline_cids,
        }))
    }

    pub fn enrich_messages(
        &self,
        messages: Vec<MessageRecord>,
    ) -> Result<Vec<EnrichedMessageRecord>> {
        let mut out = Vec::with_capacity(messages.len());
        for msg in messages {
            let meta = self
                .get_message_extended_meta(&msg.id)?
                .unwrap_or(MessageExtendedMeta {
                    message_id: msg.id.clone(),
                    category: "primary".to_string(),
                    category_overridden: false,
                    is_pinned: false,
                    snoozed_until: None,
                    thread_id: None,
                    list_id: None,
                    spam_status: "clean".to_string(),
                    raw_headers: None,
                    inline_cids: Vec::new(),
                });
            out.push(EnrichedMessageRecord {
                message: msg,
                category: meta.category,
                category_overridden: meta.category_overridden,
                is_pinned: meta.is_pinned,
                snoozed_until: meta.snoozed_until,
                thread_id: meta.thread_id,
                list_id: meta.list_id,
                spam_status: meta.spam_status,
                inline_cids: meta.inline_cids,
            });
        }
        Ok(out)
    }

    pub fn set_message_pinned(&self, message_id: &str, is_pinned: bool) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "UPDATE messages SET is_pinned = ?1 WHERE id = ?2",
                params![is_pinned as i32, message_id],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn set_message_snoozed(
        &self,
        message_id: &str,
        snoozed_until_ms: Option<i64>,
    ) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "UPDATE messages SET snoozed_until = ?1 WHERE id = ?2",
                params![snoozed_until_ms, message_id],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn set_message_category(&self, message_id: &str, category: &str) -> Result<()> {
        self.set_message_category_with_override(message_id, category, true)
    }

    pub fn set_message_category_with_override(
        &self,
        message_id: &str,
        category: &str,
        user_override: bool,
    ) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            let clean = category.trim().to_lowercase();
            let normalized = if clean.is_empty() {
                "primary".to_string()
            } else {
                clean
            };
            if user_override {
                conn.execute(
                    "UPDATE messages SET category = ?1, category_overridden = 1 WHERE id = ?2",
                    params![normalized, message_id],
                )?;
            } else {
                conn.execute(
                    "UPDATE messages SET category = ?1 WHERE id = ?2 AND COALESCE(category_overridden, 0) = 0",
                    params![normalized, message_id],
                )?;
            }
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn set_message_headers_meta(
        &self,
        message_id: &str,
        thread_id: Option<&str>,
        message_id_hdr: Option<&str>,
        in_reply_to: Option<&str>,
        list_id: Option<&str>,
        spam_status: &str,
        raw_headers: Option<&str>,
    ) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "UPDATE messages SET thread_id = COALESCE(?1, thread_id),
                                     message_id_hdr = COALESCE(?2, message_id_hdr),
                                     in_reply_to = COALESCE(?3, in_reply_to),
                                     list_id = COALESCE(?4, list_id),
                                     spam_status = ?5,
                                     raw_headers = COALESCE(?6, raw_headers)
                 WHERE id = ?7",
                params![
                    thread_id,
                    message_id_hdr,
                    in_reply_to,
                    list_id,
                    spam_status,
                    raw_headers,
                    message_id
                ],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn set_attachment_cid_and_hash(
        &self,
        attachment_id: &str,
        content_id: Option<&str>,
        is_inline: bool,
        sha256: Option<&str>,
    ) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "UPDATE attachments SET content_id = ?1, is_inline = ?2, sha256 = ?3 WHERE id = ?4",
                params![content_id, is_inline as i32, sha256, attachment_id],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn update_attachment_local_path(
        &self,
        attachment_id: &str,
        local_path: &str,
        is_downloaded: bool,
    ) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "UPDATE attachments SET local_path = ?1, is_downloaded = ?2 WHERE id = ?3",
                params![local_path, is_downloaded as i32, attachment_id],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn save_task_with_message(
        &self,
        task: &TaskRecord,
        linked_message_id: Option<&str>,
        linked_subject: Option<&str>,
    ) -> Result<()> {
        let _batch = self.begin_cst_batch();
        self.save_task(task)?;
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "UPDATE tasks SET linked_message_id = ?1, linked_subject = ?2 WHERE id = ?3",
                params![linked_message_id, linked_subject, task.id],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn get_account_identities(&self, account_id: &str) -> Result<Vec<AccountIdentityRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, account_id, display_name, email, reply_to, signature, is_default, created_at
             FROM account_identities WHERE account_id = ?1 ORDER BY is_default DESC, created_at ASC",
        )?;
        let rows = stmt.query_map(params![account_id], |r| {
            Ok(AccountIdentityRecord {
                id: r.get(0)?,
                account_id: r.get(1)?,
                display_name: r.get(2)?,
                email: r.get(3)?,
                reply_to: r.get(4)?,
                signature: r.get(5)?,
                is_default: r.get::<_, i32>(6)? != 0,
                created_at: r.get(7)?,
            })
        })?;
        rows.collect()
    }

    pub fn save_account_identity(&self, id: &AccountIdentityRecord) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            if id.is_default {
                conn.execute(
                    "UPDATE account_identities SET is_default = 0 WHERE account_id = ?1",
                    params![id.account_id],
                )?;
            }
            conn.execute(
                "INSERT OR REPLACE INTO account_identities
                 (id, account_id, display_name, email, reply_to, signature, is_default, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    id.id,
                    id.account_id,
                    id.display_name,
                    id.email,
                    id.reply_to,
                    id.signature,
                    id.is_default as i32,
                    id.created_at
                ],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn delete_account_identity(&self, id: &str) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute("DELETE FROM account_identities WHERE id = ?1", params![id])?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn get_saved_searches(&self) -> Result<Vec<SavedSearchRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, name, query_json, created_at, updated_at FROM saved_searches ORDER BY updated_at DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(SavedSearchRecord {
                id: r.get(0)?,
                name: r.get(1)?,
                query_json: r.get(2)?,
                created_at: r.get(3)?,
                updated_at: r.get(4)?,
            })
        })?;
        rows.collect()
    }

    pub fn save_saved_search(&self, s: &SavedSearchRecord) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "INSERT OR REPLACE INTO saved_searches (id, name, query_json, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![s.id, s.name, s.query_json, s.created_at, s.updated_at],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn delete_saved_search(&self, id: &str) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute("DELETE FROM saved_searches WHERE id = ?1", params![id])?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn log_rule_execution(
        &self,
        rule_id: &str,
        rule_name: &str,
        message_id: &str,
        matched: bool,
        actions_taken: &[String],
        explanation: &str,
    ) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            let actions_json =
                serde_json::to_string(actions_taken).unwrap_or_else(|_| "[]".to_string());
            let now = chrono::Utc::now().timestamp_millis();
            conn.execute(
                "INSERT INTO rule_execution_logs (rule_id, rule_name, message_id, matched, actions_taken_json, explanation, executed_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![rule_id, rule_name, message_id, matched as i32, actions_json, explanation, now],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn get_rule_execution_logs(
        &self,
        limit: u32,
    ) -> Result<Vec<crate::storage::rules::RuleExecutionLogRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, rule_id, rule_name, message_id, matched, actions_taken_json, explanation, executed_at
             FROM rule_execution_logs ORDER BY executed_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit], |r| {
            let raw_actions: String = r.get(5)?;
            Ok(crate::storage::rules::RuleExecutionLogRecord {
                id: r.get(0)?,
                rule_id: r.get(1)?,
                rule_name: r.get(2)?,
                message_id: r.get(3)?,
                matched: r.get::<_, i32>(4)? != 0,
                actions_taken: serde_json::from_str(&raw_actions).unwrap_or_default(),
                explanation: r.get(6)?,
                executed_at: r.get(7)?,
            })
        })?;
        rows.collect()
    }

    pub fn get_workflows(&self) -> Result<Vec<crate::storage::workflows::WorkflowRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, name, description, enabled, trigger_type, trigger_config_json,
                    steps_json, retry_max, created_at, updated_at
             FROM workflows ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            let steps_raw: String = r.get(6)?;
            Ok(crate::storage::workflows::WorkflowRecord {
                id: r.get(0)?,
                name: r.get(1)?,
                description: r.get(2)?,
                enabled: r.get::<_, i32>(3)? != 0,
                trigger_type: r.get(4)?,
                trigger_config_json: r.get(5)?,
                steps: serde_json::from_str(&steps_raw).unwrap_or_default(),
                retry_max: r.get::<_, i64>(7)? as u32,
                created_at: r.get(8)?,
                updated_at: r.get(9)?,
            })
        })?;
        rows.collect()
    }

    pub fn save_workflow(&self, wf: &crate::storage::workflows::WorkflowRecord) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            let steps_json = serde_json::to_string(&wf.steps).unwrap_or_else(|_| "[]".to_string());
            let now = chrono::Utc::now().timestamp_millis();
            conn.execute(
                "INSERT OR REPLACE INTO workflows
                 (id, name, description, enabled, trigger_type, trigger_config_json, steps_json, retry_max, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    wf.id,
                    wf.name,
                    wf.description,
                    wf.enabled as i32,
                    wf.trigger_type,
                    wf.trigger_config_json,
                    steps_json,
                    wf.retry_max as i64,
                    if wf.created_at > 0 { wf.created_at } else { now },
                    now
                ],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn delete_workflow(&self, id: &str) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute("DELETE FROM workflows WHERE id = ?1", params![id])?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn save_workflow_execution(
        &self,
        exec: &crate::storage::workflows::WorkflowExecutionRecord,
    ) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            let logs_json = serde_json::to_string(&exec.logs).unwrap_or_else(|_| "[]".to_string());
            conn.execute(
                "INSERT OR REPLACE INTO workflow_executions
                 (id, workflow_id, workflow_name, message_id, status, current_step, logs_json, retry_count, pending_approval_step, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    exec.id,
                    exec.workflow_id,
                    exec.workflow_name,
                    exec.message_id,
                    exec.status,
                    exec.current_step as i64,
                    logs_json,
                    exec.retry_count as i64,
                    exec.pending_approval_step,
                    exec.created_at,
                    exec.updated_at
                ],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn get_workflow_executions(
        &self,
        limit: u32,
    ) -> Result<Vec<crate::storage::workflows::WorkflowExecutionRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, workflow_id, workflow_name, message_id, status, current_step,
                    logs_json, retry_count, pending_approval_step, created_at, updated_at
             FROM workflow_executions ORDER BY updated_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit], |r| {
            let logs_raw: String = r.get(6)?;
            Ok(crate::storage::workflows::WorkflowExecutionRecord {
                id: r.get(0)?,
                workflow_id: r.get(1)?,
                workflow_name: r.get(2)?,
                message_id: r.get(3)?,
                status: r.get(4)?,
                current_step: r.get::<_, i64>(5)? as usize,
                logs: serde_json::from_str(&logs_raw).unwrap_or_default(),
                retry_count: r.get::<_, i64>(7)? as u32,
                pending_approval_step: r.get(8)?,
                created_at: r.get(9)?,
                updated_at: r.get(10)?,
            })
        })?;
        rows.collect()
    }

    pub fn get_email_templates(&self) -> Result<Vec<EmailTemplateRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, name, subject, body_text, body_html, created_at, updated_at
             FROM email_templates ORDER BY updated_at DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(EmailTemplateRecord {
                id: r.get(0)?,
                name: r.get(1)?,
                subject: r.get(2)?,
                body_text: r.get(3)?,
                body_html: r.get(4)?,
                created_at: r.get(5)?,
                updated_at: r.get(6)?,
            })
        })?;
        rows.collect()
    }

    pub fn save_email_template(&self, tpl: &EmailTemplateRecord) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            let now = chrono::Utc::now().timestamp_millis();
            conn.execute(
                "INSERT OR REPLACE INTO email_templates
                 (id, name, subject, body_text, body_html, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    tpl.id,
                    tpl.name,
                    tpl.subject,
                    tpl.body_text,
                    tpl.body_html,
                    if tpl.created_at > 0 {
                        tpl.created_at
                    } else {
                        now
                    },
                    now
                ],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn delete_email_template(&self, id: &str) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute("DELETE FROM email_templates WHERE id = ?1", params![id])?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn get_email_signatures(&self) -> Result<Vec<EmailSignatureRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, account_id, name, content_text, content_html, is_default, created_at
             FROM email_signatures ORDER BY is_default DESC, created_at ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(EmailSignatureRecord {
                id: r.get(0)?,
                account_id: r.get(1)?,
                name: r.get(2)?,
                content_text: r.get(3)?,
                content_html: r.get(4)?,
                is_default: r.get::<_, i32>(5)? != 0,
                created_at: r.get(6)?,
            })
        })?;
        rows.collect()
    }

    pub fn save_email_signature(&self, sig: &EmailSignatureRecord) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "INSERT OR REPLACE INTO email_signatures
                 (id, account_id, name, content_text, content_html, is_default, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    sig.id,
                    sig.account_id,
                    sig.name,
                    sig.content_text,
                    sig.content_html,
                    sig.is_default as i32,
                    sig.created_at
                ],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn delete_email_signature(&self, id: &str) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute("DELETE FROM email_signatures WHERE id = ?1", params![id])?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn get_contact_groups(&self) -> Result<Vec<ContactGroupRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, name, description, member_ids_json, created_at FROM contact_groups ORDER BY name ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            let members_raw: String = r.get(3)?;
            Ok(ContactGroupRecord {
                id: r.get(0)?,
                name: r.get(1)?,
                description: r.get(2)?,
                member_ids: serde_json::from_str(&members_raw).unwrap_or_default(),
                created_at: r.get(4)?,
            })
        })?;
        rows.collect()
    }

    pub fn save_contact_group(&self, grp: &ContactGroupRecord) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            let members_json =
                serde_json::to_string(&grp.member_ids).unwrap_or_else(|_| "[]".to_string());
            conn.execute(
                "INSERT OR REPLACE INTO contact_groups (id, name, description, member_ids_json, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![grp.id, grp.name, grp.description, members_json, grp.created_at],
            )?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn delete_contact_group(&self, id: &str) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute("DELETE FROM contact_groups WHERE id = ?1", params![id])?;
        }
        self.mark_cst_mutated()?;
        Ok(())
    }

    pub fn rebuild_fts_index(&self) -> Result<u64> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM messages_fts", [])?;
        conn.execute(
            "INSERT INTO messages_fts (id, subject, snippet, body_text, sender_name, sender_address)
             SELECT id, subject, snippet, body_text, sender_name, sender_address FROM messages",
            [],
        )?;
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM messages_fts", [], |r| r.get(0))?;
        Ok(count as u64)
    }

    pub fn get_search_diagnostics(&self) -> Result<SearchDiagnosticsReport> {
        let start = std::time::Instant::now();
        let conn = self.conn.lock().unwrap();
        let total_messages: i64 =
            conn.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))?;
        let fts_indexed_messages: i64 = conn
            .query_row("SELECT COUNT(*) FROM messages_fts", [], |r| r.get(0))
            .unwrap_or(0);
        let elapsed_ms = start.elapsed().as_millis() as u64;
        Ok(SearchDiagnosticsReport {
            total_messages: total_messages as u64,
            fts_indexed_messages: fts_indexed_messages as u64,
            last_query_ms: elapsed_ms,
            index_in_sync: total_messages == fts_indexed_messages,
        })
    }

    pub fn search_messages_with_operators(&self, q: &SearchQuery) -> Result<Vec<MessageRecord>> {
        // Parse Gmail-style search operators from quick_query if present
        let mut parsed = q.clone();
        let mut extra_filename: Option<String> = None;
        let mut extra_filetype: Option<String> = None;
        let mut extra_folder: Option<String> = None;
        let mut extra_category: Option<String> = None;

        if let Some(ref raw) = q.quick_query {
            let mut free_terms = Vec::new();
            for token in raw.split_whitespace() {
                let lower = token.to_ascii_lowercase();
                if let Some(val) = lower.strip_prefix("from:") {
                    if !val.is_empty() {
                        parsed.sender = Some(val.to_string());
                    }
                } else if let Some(val) = lower.strip_prefix("to:") {
                    if !val.is_empty() {
                        parsed.recipient = Some(val.to_string());
                    }
                } else if let Some(val) = lower.strip_prefix("subject:") {
                    if !val.is_empty() {
                        parsed.subject = Some(val.to_string());
                    }
                } else if lower == "has:attachment" || lower == "has:attachments" {
                    parsed.has_attachments = Some(true);
                } else if lower == "is:unread" {
                    parsed.is_read = Some(false);
                } else if lower == "is:read" {
                    parsed.is_read = Some(true);
                } else if let Some(val) = lower.strip_prefix("filename:") {
                    if !val.is_empty() {
                        extra_filename = Some(val.to_string());
                    }
                } else if let Some(val) = lower.strip_prefix("type:") {
                    if !val.is_empty() {
                        extra_filetype = Some(val.to_string());
                    }
                } else if let Some(val) = lower.strip_prefix("folder:") {
                    if !val.is_empty() {
                        extra_folder = Some(val.to_string());
                    }
                } else if let Some(val) = lower.strip_prefix("category:") {
                    if !val.is_empty() {
                        extra_category = Some(val.to_string());
                    }
                } else {
                    free_terms.push(token);
                }
            }
            parsed.quick_query = if free_terms.is_empty() {
                None
            } else {
                Some(free_terms.join(" "))
            };
        }

        let mut results = self.search_messages(&parsed)?;
        if extra_filename.is_some()
            || extra_filetype.is_some()
            || extra_folder.is_some()
            || extra_category.is_some()
        {
            results.retain(|m| {
                if let Some(ref fname) = extra_filename {
                    if !m
                        .attachments
                        .iter()
                        .any(|a| a.filename.to_lowercase().contains(fname))
                    {
                        return false;
                    }
                }
                if let Some(ref ftype) = extra_filetype {
                    if !m.attachments.iter().any(|a| {
                        a.content_type.to_lowercase().contains(ftype)
                            || a.filename.to_lowercase().ends_with(&format!(".{ftype}"))
                    }) {
                        return false;
                    }
                }
                if let Some(ref fld) = extra_folder {
                    if !m.folder_id.to_lowercase().contains(fld) {
                        return false;
                    }
                }
                if let Some(ref cat) = extra_category {
                    let msg_cat = self
                        .get_message_extended_meta(&m.id)
                        .ok()
                        .flatten()
                        .map(|x| x.category)
                        .unwrap_or_else(|| "primary".to_string());
                    if !msg_cat.eq_ignore_ascii_case(cat) {
                        return false;
                    }
                }
                true
            });
        }
        Ok(results)
    }

    pub fn get_messages_for_rules_scope(
        &self,
        scope: &str,
        folder_id: Option<&str>,
        account_id: Option<&str>,
        message_ids: &[String],
    ) -> Result<Vec<MessageRecord>> {
        let ids: Vec<String> = {
            let conn = self.conn.lock().unwrap();
            match scope {
                "selected" => message_ids.to_vec(),
                "folder" => {
                    let fid = folder_id.unwrap_or("");
                    if let Some(uf_type) = fid.strip_prefix("uf_") {
                        let sql = match uf_type {
                            "all" | "unread" | "starred" | "important" | "snoozed" => {
                                "SELECT id FROM messages ORDER BY timestamp DESC LIMIT 2000"
                            }
                            _ => {
                                "SELECT m.id FROM messages m
                                  JOIN folders f ON m.folder_id = f.id
                                  WHERE LOWER(f.folder_type) = LOWER(?1)
                                  ORDER BY m.timestamp DESC LIMIT 2000"
                            }
                        };
                        if sql.contains("?1") {
                            let mut stmt = conn.prepare(sql)?;
                            let rows = stmt
                                .query_map(params![uf_type], |r| r.get::<_, String>(0))?
                                .filter_map(|r| r.ok())
                                .collect();
                            rows
                        } else {
                            let mut stmt = conn.prepare(sql)?;
                            let rows = stmt
                                .query_map([], |r| r.get::<_, String>(0))?
                                .filter_map(|r| r.ok())
                                .collect();
                            rows
                        }
                    } else {
                        let mut stmt = conn.prepare(
                            "SELECT id FROM messages WHERE folder_id = ?1 ORDER BY timestamp DESC LIMIT 2000",
                        )?;
                        let rows = stmt
                            .query_map(params![fid], |r| r.get::<_, String>(0))?
                            .filter_map(|r| r.ok())
                            .collect();
                        rows
                    }
                }
                _ => {
                    if let Some(aid) = account_id.filter(|s| !s.is_empty()) {
                        let mut stmt = conn.prepare(
                            "SELECT id FROM messages WHERE account_id = ?1 ORDER BY timestamp DESC LIMIT 5000",
                        )?;
                        let rows = stmt
                            .query_map(params![aid], |r| r.get::<_, String>(0))?
                            .filter_map(|r| r.ok())
                            .collect();
                        rows
                    } else {
                        let mut stmt = conn.prepare(
                            "SELECT id FROM messages ORDER BY timestamp DESC LIMIT 5000",
                        )?;
                        let rows = stmt
                            .query_map([], |r| r.get::<_, String>(0))?
                            .filter_map(|r| r.ok())
                            .collect();
                        rows
                    }
                }
            }
        };

        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            if let Ok(Some(msg)) = self.get_message_by_id(&id) {
                out.push(msg);
            }
        }
        Ok(out)
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ImportedContactRecord {
    pub id: String,
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub remote_id: Option<String>,
    #[serde(default)]
    pub etag: Option<String>,
    pub display_name: String,
    pub email: String,
    #[serde(default)]
    pub phone: Option<String>,
    #[serde(default)]
    pub company: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub photo_path: Option<String>,
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
}
