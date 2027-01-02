use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use rusqlite::{Connection, DatabaseName, OpenFlags};
use serde::{Deserialize, Serialize};
use std::ffi::{CStr, CString};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::raw::c_char;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::runtime::Runtime;
use uuid::Uuid;

use crate::account_engine::{
    account_config::{
        AuthMethod, IncomingProtocol, IncomingServerConfig, OAuth2Config, OutgoingServerConfig,
        SocketSecurity,
    },
    account_manager::{AccountManager, CreateAccountRequest, UpdateAccountRequest},
    account_persistence,
    authentication::{load_incoming_secret, load_outgoing_secret, resolve_protocol_credential},
    connection_validator::ConnectionValidator,
    server_discovery::ServerDiscovery,
};
use crate::authentication::credentials::CredentialVault;
use crate::authentication::oauth::OAuthTokenManager;
use crate::protocols::imap::{CelestialImapClient, ImapSessionConfig};
use crate::protocols::parse_mime_bytes_with_dir;
use crate::protocols::smtp::{
    CelestialSmtpClient, OutboxAttachment, SendEmailRequest, SmtpSessionConfig,
};
#[cfg(test)]
use crate::protocols::validate_endpoint;
use crate::providers::provider_config::ProviderRegistry;
use crate::storage::db::MailDatabase;
use crate::storage::models::*;
use crate::synchronization::engine::SyncEngine;
use crate::updates::manager::{UpdateManager, UpdateManagerConfig};
use crate::updates::manifest::{default_trusted_key_config_error, UpdateChannel};

static RUNTIME: OnceLock<Runtime> = OnceLock::new();
static ENGINE: OnceLock<EngineContext> = OnceLock::new();

struct EngineContext {
    db: Arc<MailDatabase>,
    sync_engine: Arc<SyncEngine>,
    update_manager: Arc<UpdateManager>,
}

fn get_runtime() -> &'static Runtime {
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .expect("Failed to initialize Tokio runtime")
    })
}

fn get_engine() -> Result<&'static EngineContext, String> {
    ENGINE
        .get()
        .ok_or_else(|| "Mail engine is not initialized. Call celestial_init first.".to_string())
}

#[derive(Serialize)]
struct ApiResponse<T: Serialize> {
    success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

fn to_c_string<T: Serialize>(result: Result<T, String>) -> *mut c_char {
    let resp = match result {
        Ok(data) => ApiResponse {
            success: true,
            data: Some(data),
            error: None,
        },
        Err(err) => ApiResponse {
            success: false,
            data: None,
            error: Some(err),
        },
    };
    let json_str = serde_json::to_string(&resp)
        .unwrap_or_else(|_| "{\"success\":false,\"error\":\"Serialization error\"}".to_string());
    CString::new(json_str)
        .unwrap_or_else(|_| {
            CString::new("{\"success\":false,\"error\":\"NUL byte in native response\"}").unwrap()
        })
        .into_raw()
}

unsafe fn parse_c_str(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    CStr::from_ptr(ptr).to_string_lossy().into_owned()
}

unsafe fn parse_c_str_utf8_bounded(ptr: *const c_char, max_bytes: usize) -> Result<String, String> {
    if ptr.is_null() {
        return Err("Missing required FFI string argument (null pointer).".to_string());
    }
    let bytes = CStr::from_ptr(ptr).to_bytes();
    if bytes.len() > max_bytes {
        return Err(format!(
            "FFI input payload exceeds maximum allowed size ({max_bytes} bytes)."
        ));
    }
    std::str::from_utf8(bytes)
        .map(str::to_string)
        .map_err(|_| "FFI input payload must be valid UTF-8.".to_string())
}

fn parse_ffi_bool(raw: &str, field_name: &str) -> Result<bool, String> {
    if raw.bytes().any(|b| b.is_ascii_control()) {
        return Err(format!(
            "Invalid boolean value for {field_name}: contains control characters."
        ));
    }
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Ok(true),
        "false" | "0" | "no" | "off" => Ok(false),
        other => Err(format!("Invalid boolean value '{other}' for {field_name}.")),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StorageMigrationManifest {
    format_version: u32,
    source_database: String,
    source_root: String,
    source_size: u64,
    source_modified_ms: u64,
    target_database_fingerprint: Option<String>,
}

fn canonical_path(path: &Path) -> Result<PathBuf, String> {
    let path = std::fs::canonicalize(path)
        .map_err(|e| format!("Could not resolve storage path {}: {}", path.display(), e))?;
    #[cfg(windows)]
    {
        let value = path.to_string_lossy();
        if let Some(unc_path) = value.strip_prefix(r"\\?\UNC\") {
            return Ok(PathBuf::from(format!(r"\\{}", unc_path)));
        }
        if let Some(dos_path) = value.strip_prefix(r"\\?\") {
            return Ok(PathBuf::from(dos_path));
        }
    }
    Ok(path)
}

fn source_manifest(
    source_database: &Path,
    source_root: &Path,
) -> Result<StorageMigrationManifest, String> {
    let source_database = canonical_path(source_database)?;
    let source_root = canonical_path(source_root)?;
    let metadata = std::fs::metadata(&source_database).map_err(|e| {
        format!(
            "Could not inspect source database {}: {}",
            source_database.display(),
            e
        )
    })?;
    let modified = metadata
        .modified()
        .map_err(|e| format!("Could not inspect source database timestamp: {}", e))?
        .duration_since(UNIX_EPOCH)
        .map_err(|e| format!("Source database timestamp is invalid: {}", e))?
        .as_millis() as u64;
    Ok(StorageMigrationManifest {
        format_version: 2,
        source_database: source_database.to_string_lossy().to_string(),
        source_root: source_root.to_string_lossy().to_string(),
        source_size: metadata.len(),
        source_modified_ms: modified,
        target_database_fingerprint: None,
    })
}

fn same_source(left: &StorageMigrationManifest, right: &StorageMigrationManifest) -> bool {
    left.format_version == right.format_version
        && left
            .source_database
            .eq_ignore_ascii_case(&right.source_database)
        && left.source_root.eq_ignore_ascii_case(&right.source_root)
        && left.source_size == right.source_size
        && left.source_modified_ms == right.source_modified_ms
}

fn read_migration_manifest(path: &Path) -> Result<StorageMigrationManifest, String> {
    let text = std::fs::read_to_string(path).map_err(|e| {
        format!(
            "Could not read migration metadata {}: {}",
            path.display(),
            e
        )
    })?;
    let manifest: StorageMigrationManifest = serde_json::from_str(&text)
        .map_err(|e| format!("Migration metadata {} is invalid: {}", path.display(), e))?;
    if manifest.format_version != 2 {
        return Err(format!(
            "Unsupported storage migration metadata version in {}",
            path.display()
        ));
    }
    Ok(manifest)
}

fn write_migration_manifest(
    path: &Path,
    manifest: &StorageMigrationManifest,
) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "Migration metadata has no parent directory".to_string())?;
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("Could not create migration metadata directory: {}", e))?;
    let bytes = serde_json::to_vec(manifest)
        .map_err(|e| format!("Could not encode migration metadata: {}", e))?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| {
            format!(
                "Could not create migration metadata {}: {}",
                path.display(),
                e
            )
        })?;
    file.write_all(&bytes)
        .and_then(|_| file.sync_all())
        .map_err(|e| format!("Could not persist migration metadata: {}", e))
}

fn validate_current_database(path: &Path) -> Result<(), String> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| {
        format!(
            "Could not open database {} read-only: {}",
            path.display(),
            e
        )
    })?;
    let integrity: String = conn
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .map_err(|e| format!("Could not check database integrity: {}", e))?;
    if integrity != "ok" {
        return Err(format!(
            "Database {} failed integrity check: {}",
            path.display(),
            integrity
        ));
    }
    let mut stmt = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
        .map_err(|e| format!("Could not inspect database schema: {}", e))?;
    let tables = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|e| format!("Could not inspect database schema: {}", e))?
        .collect::<rusqlite::Result<std::collections::HashSet<_>>>()
        .map_err(|e| format!("Could not inspect database schema: {}", e))?;
    let required_columns: [(&str, &[&str]); 5] = [
        (
            "accounts",
            &[
                "id",
                "email",
                "display_name",
                "provider_type",
                "incoming_protocol",
                "auth_mode",
                "imap_host",
                "imap_port",
                "imap_ssl",
                "smtp_host",
                "smtp_port",
                "smtp_ssl",
                "is_active",
                "created_at",
            ],
        ),
        (
            "folders",
            &["id", "account_id", "name", "server_path", "folder_type"],
        ),
        (
            "messages",
            &[
                "id",
                "account_id",
                "folder_id",
                "sender_name",
                "sender_address",
                "subject",
                "body_text",
                "timestamp",
            ],
        ),
        (
            "attachments",
            &[
                "id",
                "message_id",
                "filename",
                "content_type",
                "size_bytes",
                "local_path",
                "is_downloaded",
            ],
        ),
        ("settings", &["key", "value"]),
    ];
    for (table, columns) in required_columns {
        if !tables.contains(table) {
            return Err(format!(
                "Database {} is valid SQLite but is not a CELESTIAL Mail database (missing table {}).",
                path.display(),
                table
            ));
        }
        let mut stmt = conn
            .prepare(&format!("PRAGMA table_info({})", table))
            .map_err(|e| format!("Could not inspect {} schema: {}", table, e))?;
        let actual_columns = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|e| format!("Could not inspect {} schema: {}", table, e))?
            .collect::<rusqlite::Result<std::collections::HashSet<_>>>()
            .map_err(|e| format!("Could not inspect {} schema: {}", table, e))?;
        if let Some(missing) = columns
            .iter()
            .copied()
            .find(|column| !actual_columns.contains(*column))
        {
            return Err(format!(
                "Database {} is missing required column {}.{}.",
                path.display(),
                table,
                missing
            ));
        }
    }
    Ok(())
}

fn fingerprint_file(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| {
        format!(
            "Could not read migration database {}: {}",
            path.display(),
            e
        )
    })?;
    let mut low = 0xcbf29ce484222325_u64;
    let mut high = 0x9e3779b97f4a7c15_u64;
    let mut buffer = vec![0_u8; 1024 * 1024];
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|e| format!("Could not fingerprint migration database: {}", e))?;
        if count == 0 {
            break;
        }
        for byte in &buffer[..count] {
            low = (low ^ u64::from(*byte)).wrapping_mul(0x100000001b3);
            high = (high ^ (u64::from(*byte) + 0x9d)).wrapping_mul(0x85ebca6b);
        }
    }
    Ok(format!("{:016x}{:016x}", high, low))
}

fn files_equal(left: &Path, right: &Path) -> Result<bool, String> {
    let left_metadata = std::fs::metadata(left).map_err(|e| e.to_string())?;
    let right_metadata = std::fs::metadata(right).map_err(|e| e.to_string())?;
    if left_metadata.len() != right_metadata.len() {
        return Ok(false);
    }
    let mut left_file = File::open(left).map_err(|e| e.to_string())?;
    let mut right_file = File::open(right).map_err(|e| e.to_string())?;
    let mut left_buffer = vec![0_u8; 64 * 1024];
    let mut right_buffer = vec![0_u8; 64 * 1024];
    loop {
        let left_count = left_file
            .read(&mut left_buffer)
            .map_err(|e| e.to_string())?;
        let right_count = right_file
            .read(&mut right_buffer)
            .map_err(|e| e.to_string())?;
        if left_count != right_count || left_buffer[..left_count] != right_buffer[..right_count] {
            return Ok(false);
        }
        if left_count == 0 {
            return Ok(true);
        }
    }
}

fn copy_file_no_overwrite(source: &Path, destination: &Path) -> Result<(), String> {
    if destination.exists() {
        return if files_equal(source, destination)? {
            Ok(())
        } else {
            Err(format!(
                "Attachment conflict at {}; neither file was overwritten",
                destination.display()
            ))
        };
    }
    let parent = destination
        .parent()
        .ok_or_else(|| format!("Attachment path has no parent: {}", destination.display()))?;
    std::fs::create_dir_all(parent).map_err(|e| {
        format!(
            "Could not create attachment directory {}: {}",
            parent.display(),
            e
        )
    })?;
    let temporary = parent.join(format!(".migration-{}.tmp", Uuid::new_v4().simple()));
    let result = (|| -> Result<(), String> {
        let mut input = File::open(source)
            .map_err(|e| format!("Could not read attachment {}: {}", source.display(), e))?;
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|e| format!("Could not stage attachment {}: {}", source.display(), e))?;
        std::io::copy(&mut input, &mut output)
            .and_then(|_| output.flush())
            .and_then(|_| output.sync_all())
            .map_err(|e| format!("Could not copy attachment {}: {}", source.display(), e))?;
        match std::fs::rename(&temporary, destination) {
            Ok(()) => Ok(()),
            Err(error) if destination.exists() => {
                if files_equal(source, destination)? {
                    Ok(())
                } else {
                    Err(format!(
                        "Attachment conflict at {}; neither file was overwritten ({})",
                        destination.display(),
                        error
                    ))
                }
            }
            Err(error) => Err(format!(
                "Could not install attachment {}: {}",
                destination.display(),
                error
            )),
        }
    })();
    if temporary.exists() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

fn copy_tree_idempotent(source: &Path, destination: &Path) -> Result<(), String> {
    if !source.exists() {
        return Ok(());
    }
    if destination.exists() && !destination.is_dir() {
        return Err(format!(
            "Expected an attachment directory at {}; existing file preserved",
            destination.display()
        ));
    }
    std::fs::create_dir_all(destination).map_err(|e| {
        format!(
            "Could not create attachment directory {}: {}",
            destination.display(),
            e
        )
    })?;
    for entry in std::fs::read_dir(source).map_err(|e| {
        format!(
            "Could not read attachment directory {}: {}",
            source.display(),
            e
        )
    })? {
        let entry = entry.map_err(|e| e.to_string())?;
        let source_path = entry.path();
        let target_path = destination.join(entry.file_name());
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        if kind.is_symlink() {
            return Err(format!(
                "Storage migration does not follow symbolic links: {}",
                source_path.display()
            ));
        } else if kind.is_dir() {
            copy_tree_idempotent(&source_path, &target_path)?;
        } else if kind.is_file() {
            copy_file_no_overwrite(&source_path, &target_path)?;
        }
    }
    Ok(())
}

fn copy_attachments(source_root: &Path, destination: &Path) -> Result<(), String> {
    let lowercase = source_root.join("attachments");
    let uppercase = source_root.join("Attachments");
    if lowercase.exists() {
        copy_tree_idempotent(&lowercase, destination)?;
        if cfg!(not(windows)) && uppercase.exists() {
            copy_tree_idempotent(&uppercase, destination)?;
        }
    } else if uppercase.exists() {
        copy_tree_idempotent(&uppercase, destination)?;
    }
    Ok(())
}

fn migrate_database_snapshot(
    source_database: &Path,
    source_root: &Path,
    destination_root: &Path,
) -> Result<(), String> {
    migrate_database_snapshot_inner(source_database, source_root, destination_root, false)
}

fn migrate_validated_database_snapshot(
    source_database: &Path,
    source_root: &Path,
    destination_root: &Path,
) -> Result<(), String> {
    migrate_database_snapshot_inner(source_database, source_root, destination_root, true)
}

fn migrate_database_snapshot_inner(
    source_database: &Path,
    source_root: &Path,
    destination_root: &Path,
    source_validated: bool,
) -> Result<(), String> {
    let source_database = canonical_path(source_database)?;
    let source_root = canonical_path(source_root)?;
    let destination_root = if destination_root.exists() {
        canonical_path(destination_root)?
    } else {
        std::fs::create_dir_all(destination_root)
            .map_err(|e| format!("Could not create storage destination: {}", e))?;
        canonical_path(destination_root)?
    };
    let target_database = destination_root.join("Data").join("celestial_mail.db");
    if source_database == target_database {
        validate_current_database(&target_database)?;
        return Ok(());
    }
    if !source_validated {
        validate_current_database(&source_database)?;
    }

    let mut source = source_manifest(&source_database, &source_root)?;
    let marker_path = destination_root
        .join("Data")
        .join(".celestial-storage-migration-v2.json");
    if target_database.is_file() && marker_path.is_file() {
        let marker = read_migration_manifest(&marker_path)?;
        validate_current_database(&target_database)?;
        if same_source(&marker, &source) {
            let db = MailDatabase::new(&target_database)
                .map_err(|e| format!("Could not open migrated database: {}", e))?;
            db.verify_downloaded_attachments()?;
            return Ok(());
        }
    }

    // Keep the SQLite staging path short enough to leave room for its journal
    // sidecar on Windows, whose legacy path limit also affects SQLite builds.
    let legacy_stage_root = destination_root.join(".celestial-mail-storage-migration-v2.stage");
    let stage_root = destination_root.join(".cm-v2.stage");
    if legacy_stage_root.exists() {
        if stage_root.exists() {
            return Err(format!(
                "Both legacy and current migration staging folders exist in {}. All data was preserved for recovery.",
                destination_root.display()
            ));
        }
        std::fs::rename(&legacy_stage_root, &stage_root).map_err(|e| {
            format!(
                "Could not resume the existing storage migration in {}: {}",
                destination_root.display(),
                e
            )
        })?;
    }
    let initial_path = stage_root.join("manifest.json");
    let ready_path = stage_root.join("ready.json");
    let stage_database = stage_root.join("Data").join("celestial_mail.db");
    let stage_attachments = stage_root.join("Attachments").join("LegacyAppData");
    let installed_attachments = destination_root.join("Attachments").join("LegacyAppData");
    let target_fingerprint;

    if stage_root.exists() {
        if !initial_path.is_file() {
            let mut entries = std::fs::read_dir(&stage_root)
                .map_err(|e| format!("Could not inspect migration staging folder: {}", e))?;
            if entries.next().is_some() {
                return Err(format!(
                    "An unrecognized migration staging folder exists at {}. It was left untouched.",
                    stage_root.display()
                ));
            }
            write_migration_manifest(&initial_path, &source)?;
            std::fs::create_dir_all(stage_root.join("Data"))
                .map_err(|e| format!("Could not resume migration staging: {}", e))?;
            std::fs::create_dir_all(stage_root.join("Attachments"))
                .map_err(|e| format!("Could not resume attachment staging: {}", e))?;
        } else {
            let existing = read_migration_manifest(&initial_path)?;
            if !same_source(&existing, &source) {
                return Err(format!(
                    "The source database changed while a migration was interrupted. The original, destination, and staging data were preserved at {}.",
                    stage_root.display()
                ));
            }
            source = existing;
        }
    } else {
        std::fs::create_dir_all(&stage_root)
            .map_err(|e| format!("Could not create migration staging directory: {}", e))?;
        write_migration_manifest(&initial_path, &source)?;
    }
    std::fs::create_dir_all(stage_root.join("Data"))
        .map_err(|e| format!("Could not create migration staging directory: {}", e))?;
    std::fs::create_dir_all(stage_root.join("Attachments"))
        .map_err(|e| format!("Could not create attachment staging directory: {}", e))?;

    if ready_path.is_file() {
        let ready = read_migration_manifest(&ready_path)?;
        if !same_source(&ready, &source) {
            return Err("Staged migration metadata does not match the current source; all files were preserved.".to_string());
        }
        target_fingerprint = ready
            .target_database_fingerprint
            .ok_or_else(|| "Staged migration metadata has no database fingerprint.".to_string())?;
        if stage_database.is_file() && fingerprint_file(&stage_database)? != target_fingerprint {
            return Err("The staged database does not match its migration manifest; source data was preserved.".to_string());
        }
    } else {
        for suffix in ["", "-wal", "-shm"] {
            let partial = PathBuf::from(format!("{}{}", stage_database.display(), suffix));
            if partial.is_file() {
                std::fs::remove_file(&partial).map_err(|e| {
                    format!("Could not restart an incomplete staging database: {}", e)
                })?;
            }
        }
        let source_conn = Connection::open_with_flags(
            &source_database,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| format!("Could not open source database read-only: {}", e))?;
        source_conn
            .backup(DatabaseName::Main, &stage_database, None)
            .map_err(|e| format!("SQLite online backup failed; source was not changed: {}", e))?;
        drop(source_conn);

        copy_attachments(&source_root, &stage_attachments)?;
        let staged_db = MailDatabase::new(&stage_database)
            .map_err(|e| format!("Could not validate the staged mail database: {}", e))?;
        staged_db
            .remap_attachment_paths_to(&source_root, &installed_attachments)
            .map_err(|e| format!("Could not remap attachment paths: {}", e))?;
        if staged_db.integrity_check().map_err(|e| e.to_string())? != "ok" {
            return Err("Staged database failed SQLite integrity_check.".to_string());
        }
        let source_message_count: u64 = Connection::open_with_flags(
            &source_database,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .and_then(|conn| conn.query_row("SELECT COUNT(*) FROM messages", [], |row| row.get(0)))
        .map_err(|e| format!("Could not verify source message count: {}", e))?;
        if staged_db.message_count().map_err(|e| e.to_string())? != source_message_count {
            return Err(
                "Message count changed in the staged database; the source was preserved."
                    .to_string(),
            );
        }
        drop(staged_db);
        target_fingerprint = fingerprint_file(&stage_database)?;
        let mut ready = source.clone();
        ready.target_database_fingerprint = Some(target_fingerprint.clone());
        write_migration_manifest(&ready_path, &ready)?;
    }

    if target_database.exists() {
        validate_current_database(&target_database)?;
        if fingerprint_file(&target_database)? != target_fingerprint {
            return Err(format!(
                "Both storage locations contain different valid mail databases. Neither was overwritten. Choose which storage to open; migration details are in {}.",
                stage_root.display()
            ));
        }
    }

    copy_tree_idempotent(&stage_attachments, &installed_attachments)?;
    if stage_database.is_file() {
        let staged_db = MailDatabase::new(&stage_database)
            .map_err(|e| format!("Could not reopen the staged mail database: {}", e))?;
        staged_db.verify_downloaded_attachments()?;
        if staged_db.integrity_check().map_err(|e| e.to_string())? != "ok" {
            return Err("Staged database failed SQLite integrity_check.".to_string());
        }
    } else if target_database.is_file() {
        let installed_db = MailDatabase::new(&target_database)
            .map_err(|e| format!("Could not reopen the installed mail database: {}", e))?;
        installed_db.verify_downloaded_attachments()?;
    } else {
        return Err(
            "The staged database is missing and no installed database is available; source data was preserved."
                .to_string(),
        );
    }

    if target_database.exists() {
        validate_current_database(&target_database)?;
        let existing_fingerprint = fingerprint_file(&target_database)?;
        if existing_fingerprint != target_fingerprint {
            return Err(format!(
                "Both storage locations contain different valid mail databases. Neither was overwritten. Choose which storage to open; migration details are in {}.",
                stage_root.display()
            ));
        }
    } else {
        std::fs::create_dir_all(target_database.parent().unwrap())
            .map_err(|e| format!("Could not create the destination Data directory: {}", e))?;
        std::fs::rename(&stage_database, &target_database).map_err(|e| {
            format!(
                "Could not install the verified database without overwriting existing data: {}",
                e
            )
        })?;
    }

    validate_current_database(&target_database)?;
    let installed_db = MailDatabase::new(&target_database)
        .map_err(|e| format!("Could not open the migrated database: {}", e))?;
    installed_db.verify_downloaded_attachments()?;
    if installed_db.integrity_check().map_err(|e| e.to_string())? != "ok" {
        return Err("Installed database failed SQLite integrity_check.".to_string());
    }
    drop(installed_db);

    let mut complete = source;
    complete.target_database_fingerprint = Some(target_fingerprint);
    if marker_path.exists() {
        let marker = read_migration_manifest(&marker_path)?;
        if !same_source(&marker, &complete) {
            return Err("Existing migration metadata conflicts with the verified destination; all databases were preserved.".to_string());
        }
    } else {
        write_migration_manifest(&marker_path, &complete)?;
    }
    if stage_root.exists() {
        if let Err(error) = std::fs::remove_dir_all(&stage_root) {
            eprintln!(
                "Storage migration completed; staging cleanup deferred: {}",
                error
            );
        }
    }
    Ok(())
}

fn migrate_startup_storage(root: &Path, allow_appdata_source: bool) -> Result<(), String> {
    let target_database = root.join("Data").join("celestial_mail.db");
    let local_legacy_database = root.join("celestial_mail.db");
    let appdata_database = allow_appdata_source
        .then(|| {
            std::env::var_os("APPDATA")
                .map(PathBuf::from)
                .map(|path| path.join("CelestialMail").join("celestial_mail.db"))
        })
        .flatten();
    let local_candidate = (local_legacy_database.is_file()
        && canonical_path(&local_legacy_database).ok() != canonical_path(&target_database).ok())
    .then_some(local_legacy_database);
    let mut source_errors = Vec::new();
    let mut source_database = None;
    if let Some(candidate) = local_candidate {
        match validate_current_database(&candidate) {
            Ok(()) => source_database = Some(candidate),
            Err(error) => {
                source_errors.push(format!("{}: {}", candidate.display(), error));
            }
        }
    }
    if source_database.is_none() {
        if let Some(candidate) = appdata_database.filter(|path| path.is_file()) {
            match validate_current_database(&candidate) {
                Ok(()) => source_database = Some(candidate),
                Err(error) => {
                    source_errors.push(format!("{}: {}", candidate.display(), error));
                }
            }
        }
    }

    if let Some(source_database) = source_database {
        let source_root = source_database
            .parent()
            .ok_or_else(|| "Source database path has no parent directory".to_string())?;
        return migrate_validated_database_snapshot(&source_database, source_root, root);
    }
    if target_database.is_file() {
        validate_current_database(&target_database)?;
        let db = MailDatabase::new(&target_database).map_err(|e| {
            format!(
                "Could not initialize the existing destination database: {}",
                e
            )
        })?;
        db.verify_downloaded_attachments()?;
        return Ok(());
    }
    if !source_errors.is_empty() {
        return Err(format!(
            "An existing database could not be validated and was left untouched: {}",
            source_errors.join("; ")
        ));
    }
    Ok(())
}

#[derive(Deserialize)]
struct RawMimeImportItem {
    account_id: String,
    folder_id: String,
    source_key: String,
    raw_base64: String,
    #[serde(default)]
    is_read: bool,
}

#[derive(Serialize)]
struct RawMimeImportResult {
    inserted: u32,
    skipped: u32,
    failed: u32,
    errors: Vec<String>,
}

fn imported_message_id(account_id: &str, folder_id: &str, raw: &[u8]) -> String {
    let mut hash = 0xcbf29ce484222325_u64;
    for byte in account_id
        .bytes()
        .chain([0])
        .chain(folder_id.bytes())
        .chain([0])
        .chain(raw.iter().copied())
    {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("import_{hash:016x}")
}

fn resolve_active_cst_path(storage_root: &Path) -> PathBuf {
    let pointer = storage_root.join("Data").join(".cst_active_path");
    if let Ok(raw) = std::fs::read_to_string(&pointer) {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let candidate = PathBuf::from(trimmed);
            if candidate
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.eq_ignore_ascii_case("cst"))
            {
                return candidate;
            }
        }
    }
    let single_file = storage_root.join("CelestialMail.cst");
    if single_file.is_file() {
        return single_file;
    }
    let legacy = storage_root.join("Data").join("celestial_mail.cst");
    if legacy.is_file() {
        return legacy;
    }
    single_file
}

fn save_active_cst_path(storage_root: &Path, cst_path: &Path) -> Result<(), String> {
    let canonical_single = storage_root.join("CelestialMail.cst");
    if cst_path == canonical_single {
        // Keep clean single-file layout without creating extra directories.
        let pointer = storage_root.join("Data").join(".cst_active_path");
        if pointer.is_file() {
            let _ = std::fs::remove_file(pointer);
        }
        return Ok(());
    }
    let data_dir = storage_root.join("Data");
    std::fs::create_dir_all(&data_dir)
        .map_err(|e| format!("Could not create Data directory for CST pointer: {}", e))?;
    let pointer = data_dir.join(".cst_active_path");
    std::fs::write(&pointer, cst_path.to_string_lossy().as_bytes())
        .map_err(|e| format!("Could not persist active .cst pointer: {}", e))?;
    Ok(())
}

fn storage_migration_stage(source: &MailDatabase, destination: &Path) -> Result<(), String> {
    let source_root = source.effective_storage_dir();
    let dest_data = destination.join("Data");
    std::fs::create_dir_all(&dest_data)
        .map_err(|e| format!("Could not create destination Data directory: {}", e))?;
    for directory in ["Attachments", "Downloads", "Imports", "Exports", "Backups"] {
        std::fs::create_dir_all(destination.join(directory))
            .map_err(|e| format!("Could not create {} directory: {}", directory, e))?;
    }

    let source_database = source_root.join("Data").join("celestial_mail.db");
    if source_database.is_file() {
        let _ = migrate_database_snapshot(&source_database, &source_root, destination);
    } else {
        let dest_att = destination.join("Attachments");
        let _ = copy_attachments(&source_root, &dest_att);
    }

    // Export & verify active CST store into destination directory
    let master_key = crate::storage::cst_format::get_or_create_cst_master_key()?;
    let dest_cst = dest_data.join("celestial_mail.cst");
    let (payload, saved) = crate::storage::cst_format::build_cst_payload_from_db(source)?;
    crate::storage::cst_format::write_cst_file(
        &dest_cst,
        &payload,
        saved,
        &master_key,
        crate::storage::cst_format::CST_MASTER_KEY_VAULT_ID,
    )?;
    let val = crate::storage::cst_format::validate_cst_file(&dest_cst, &master_key)?;
    if !val.valid {
        return Err("Migrated .cst store failed post-write validation.".to_string());
    }
    let destination_root = canonical_path(destination)?;
    save_active_cst_path(
        &destination_root,
        &destination_root.join("Data").join("celestial_mail.cst"),
    )?;
    Ok(())
}

fn is_default_documents_storage(root: &Path) -> bool {
    let Some(user_profile) = std::env::var_os("USERPROFILE") else {
        return false;
    };
    let expected = PathBuf::from(user_profile)
        .join("Documents")
        .join("CELESTIAL Mail");
    match (canonical_path(root), canonical_path(&expected)) {
        (Ok(root), Ok(expected)) => root
            .to_string_lossy()
            .eq_ignore_ascii_case(&expected.to_string_lossy()),
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// C ABI EXPORTED FUNCTIONS
// ---------------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn celestial_abi_v1() -> u32 {
    1
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_free_string(ptr: *mut c_char) {
    if !ptr.is_null() {
        unsafe {
            let _ = CString::from_raw(ptr);
        }
    }
}

fn initialize_engine(
    storage_path_ptr: *const c_char,
    start_background_sync: bool,
    allow_appdata_source: bool,
) -> *mut c_char {
    if ENGINE.get().is_some() {
        return to_c_string(Ok("Mail engine already initialized"));
    }

    let raw_storage = match unsafe { parse_c_str_utf8_bounded(storage_path_ptr, 4096) } {
        Ok(s) if !s.trim().is_empty() && !s.bytes().any(|b| b.is_ascii_control()) => s,
        Ok(_) => {
            return to_c_string::<()>(Err(
                "Storage path must be a non-empty valid path without control characters."
                    .to_string(),
            ))
        }
        Err(e) => return to_c_string::<()>(Err(format!("Invalid storage path: {e}"))),
    };
    let storage_root = PathBuf::from(raw_storage);
    if let Err(e) = std::fs::create_dir_all(&storage_root) {
        return to_c_string::<()>(Err(format!("Storage directory error: {}", e)));
    }
    let db_path = storage_root.join("Data").join("celestial_mail.db");
    if let Err(e) = migrate_startup_storage(&storage_root, allow_appdata_source) {
        return to_c_string::<()>(Err(format!("Existing mail data migration failed: {}", e)));
    }
    // Single-file storage architecture: do NOT auto-create the 10-folder / 30-subdir tree.
    let active_cst_path = resolve_active_cst_path(&storage_root);
    let master_key = match crate::storage::cst_format::get_or_create_cst_master_key_for_store(
        &active_cst_path,
    ) {
        Ok(k) => k,
        Err(e) => {
            return to_c_string::<()>(Err(format!(
                "Could not access CST master encryption key: {}",
                e
            )))
        }
    };

    // Crash recovery: clean interrupted .tmp staging files or recover missing primary .cst from .cst.bak
    if let Err(e) =
        crate::storage::cst_format::recover_interrupted_cst_writes(&active_cst_path, &master_key)
    {
        return to_c_string::<()>(Err(format!("CST crash recovery error: {}", e)));
    }

    // Legacy SQLite protection & safe verified migration into .cst (never auto-deletes legacy SQLite)
    if !active_cst_path.exists() && db_path.is_file() {
        let legacy_db = match MailDatabase::new(&db_path) {
            Ok(d) => d,
            Err(e) => {
                return to_c_string::<()>(Err(format!(
                    "Could not inspect legacy SQLite database for CST migration: {}",
                    e
                )))
            }
        };
        let migration_report = match crate::storage::cst_format::migrate_sqlite_to_cst(
            &legacy_db,
            &active_cst_path,
            &master_key,
            crate::storage::cst_format::CST_MASTER_KEY_VAULT_ID,
        ) {
            Ok(rep) => rep,
            Err(e) => {
                return to_c_string::<()>(Err(format!(
                    "Legacy SQLite -> .cst migration failed (original database preserved): {}",
                    e
                )))
            }
        };
        let manifest = crate::storage::cst_format::CstMigrationManifest {
            format_version: crate::storage::cst_format::CST_FORMAT_VERSION,
            migrated_at_utc: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            legacy_sqlite_path: db_path.to_string_lossy().to_string(),
            backup_sqlite_path: migration_report.backup_sqlite_path.clone(),
            cst_path: migration_report.cst_path.clone(),
            source_preserved: true,
            verified: migration_report.verified,
            messages_migrated: migration_report.messages_migrated,
            unique_blobs_written: migration_report.unique_blobs_written,
        };
        if let Ok(json) = serde_json::to_string_pretty(&manifest) {
            let _ = std::fs::write(
                storage_root
                    .join("Data")
                    .join(".cst_migration_manifest.json"),
                json,
            );
        }
        let _ = save_active_cst_path(&storage_root, &active_cst_path);
        drop(legacy_db);
    }

    let db = match MailDatabase::open_cst_store(
        &storage_root,
        &active_cst_path,
        master_key,
        crate::storage::cst_format::CST_MASTER_KEY_VAULT_ID,
    ) {
        Ok(d) => Arc::new(d),
        Err(e) => return to_c_string::<()>(Err(format!("CST storage init error: {}", e))),
    };

    let sync_engine = Arc::new(SyncEngine::new(db.clone()));

    if let Ok(Some(limit_str)) = db.get_setting("download_speed_limit") {
        if let Ok(limit) = limit_str.parse::<u64>() {
            if limit > 0 {
                sync_engine.set_download_speed_limit(limit);
            }
        }
    }

    if start_background_sync {
        let rt = get_runtime();
        SyncEngine::start_background_sync(sync_engine.clone(), 300, Some(rt.handle()));
    }

    let key_cfg_err = default_trusted_key_config_error();
    if let Some(ref err) = key_cfg_err {
        eprintln!(
            "OTA trusted public key configuration error (fail-closed; updates disabled): {err}"
        );
    }
    let update_manager = Arc::new(
        UpdateManager::with_config(&storage_root, UpdateManagerConfig::production())
            .with_key_config_error(key_cfg_err),
    );

    let ctx = EngineContext {
        db,
        sync_engine,
        update_manager,
    };
    let _ = ENGINE.set(ctx);

    to_c_string(Ok("Mail engine initialized"))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_init(storage_path_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let raw_storage = match unsafe { parse_c_str_utf8_bounded(storage_path_ptr, 4096) } {
            Ok(s) if !s.trim().is_empty() && !s.bytes().any(|b| b.is_ascii_control()) => s,
            Ok(_) => {
                return to_c_string::<()>(Err(
                    "Storage path must be a non-empty valid path without control characters."
                        .to_string(),
                ))
            }
            Err(e) => return to_c_string::<()>(Err(format!("Invalid storage path: {e}"))),
        };
        let storage_root = PathBuf::from(raw_storage);
        initialize_engine(
            storage_path_ptr,
            true,
            is_default_documents_storage(&storage_root),
        )
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_init".to_string())))
}

#[no_mangle]
pub extern "C" fn celestial_init_recovery(storage_path_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| initialize_engine(storage_path_ptr, false, true))
        .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_init_recovery".to_string())))
}

#[no_mangle]
pub extern "C" fn celestial_test_close() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let result = match get_engine() {
            Ok(context) => context
                .db
                .close_for_testing()
                .map(|()| "Mail engine closed for test cleanup")
                .map_err(|error| error.to_string()),
            Err(error) => Err(error),
        };
        to_c_string(result)
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_test_close".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_migrate_storage(destination_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let destination = PathBuf::from(unsafe { parse_c_str(destination_ptr) });
        if destination.as_os_str().is_empty() {
            return to_c_string::<()>(Err(
                "A destination storage directory is required".to_string()
            ));
        }
        match storage_migration_stage(&ctx.db, &destination) {
            Ok(()) => {
                let dest_cst = destination.join("Data").join("celestial_mail.cst");
                if let Ok(key) = crate::storage::cst_format::get_or_create_cst_master_key() {
                    let _ = ctx.db.switch_active_cst_store(
                        Some(&destination),
                        &dest_cst,
                        key,
                        crate::storage::cst_format::CST_MASTER_KEY_VAULT_ID,
                        false,
                    );
                }
                to_c_string(Ok(destination.to_string_lossy().to_string()))
            }
            Err(e) => to_c_string::<()>(Err(e)),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_migrate_storage".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_backup_database(destination_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let destination = PathBuf::from(unsafe { parse_c_str(destination_ptr) });
        if destination.exists() {
            return to_c_string::<()>(Err(
                "The backup file already exists; it was not overwritten".to_string(),
            ));
        }
        let Some(parent) = destination.parent() else {
            return to_c_string::<()>(Err(
                "The backup destination has no parent directory".to_string()
            ));
        };
        if let Err(e) = std::fs::create_dir_all(parent) {
            return to_c_string::<()>(Err(format!("Could not create backup directory: {}", e)));
        }
        let temporary = destination.with_extension(format!("tmp-{}", Uuid::new_v4().simple()));
        let is_cst_target = crate::storage::cst_format::is_cst_path(&destination);
        let result = if is_cst_target {
            crate::storage::cst_format::get_or_create_cst_master_key_for_store(
                ctx.db.active_cst_path().as_deref().unwrap_or(&destination),
            )
            .and_then(|master_key| {
                let (payload, saved) =
                    crate::storage::cst_format::build_cst_payload_from_db(&ctx.db)?;
                crate::storage::cst_format::write_cst_file(
                    &destination,
                    &payload,
                    saved,
                    &master_key,
                    crate::storage::cst_format::CST_MASTER_KEY_VAULT_ID,
                )?;
                let rep = crate::storage::cst_format::validate_cst_file(&destination, &master_key)?;
                if !rep.valid {
                    return Err("Created .cst backup failed integrity validation.".to_string());
                }
                Ok(())
            })
        } else {
            ctx.db
                .backup_to(&temporary)
                .map_err(|e| format!("SQLite online backup failed: {}", e))
                .and_then(|_| {
                    let check =
                        Connection::open_with_flags(&temporary, OpenFlags::SQLITE_OPEN_READ_ONLY)
                            .map_err(|e| format!("Could not verify the backup: {}", e))?
                            .query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0))
                            .map_err(|e| format!("Could not verify the backup: {}", e))?;
                    if check != "ok" {
                        return Err(format!("Backup integrity check failed: {}", check));
                    }
                    std::fs::rename(&temporary, &destination)
                        .map_err(|e| format!("Could not finalize the backup: {}", e))
                })
        };
        if let Err(e) = result {
            let _ = std::fs::remove_file(&temporary);
            return to_c_string::<()>(Err(e));
        }
        to_c_string(Ok(destination.to_string_lossy().to_string()))
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_backup_database".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_restore_database(source_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let source = PathBuf::from(unsafe { parse_c_str(source_ptr) });
        let source_check =
            match Connection::open_with_flags(&source, OpenFlags::SQLITE_OPEN_READ_ONLY) {
                Ok(conn) => {
                    conn.query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0))
                }
                Err(e) => {
                    return to_c_string::<()>(Err(format!(
                        "Could not open restore database: {}",
                        e
                    )))
                }
            };
        match source_check {
            Ok(check) if check == "ok" => {}
            Ok(check) => {
                return to_c_string::<()>(Err(format!(
                    "Restore database failed integrity check: {}",
                    check
                )))
            }
            Err(e) => {
                return to_c_string::<()>(Err(format!("Could not verify restore database: {}", e)))
            }
        }

        let backup_dir = ctx.db.storage_dir().join("Backups");
        if let Err(e) = std::fs::create_dir_all(&backup_dir) {
            return to_c_string::<()>(Err(format!(
                "Could not create rollback backup directory: {}",
                e
            )));
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let rollback = backup_dir.join(format!("pre-restore-{}.db", now));
        if let Err(e) = ctx.db.backup_to(&rollback) {
            return to_c_string::<()>(Err(format!("Could not create pre-restore backup: {}", e)));
        }

        if let Err(e) = ctx.db.restore_from(&source) {
            return to_c_string::<()>(Err(format!(
                "Database restore failed; original data is backed up: {}",
                e
            )));
        }
        match ctx.db.integrity_check() {
            Ok(check) if check == "ok" => to_c_string(Ok(rollback.to_string_lossy().to_string())),
            Ok(check) => {
                let rollback_result = ctx.db.restore_from(&rollback);
                to_c_string::<()>(Err(format!(
                    "Restored database failed integrity check ({}) and rollback {}",
                    check,
                    if rollback_result.is_ok() {
                        "succeeded"
                    } else {
                        "failed; rollback backup is available"
                    }
                )))
            }
            Err(e) => {
                let rollback_result = ctx.db.restore_from(&rollback);
                to_c_string::<()>(Err(format!(
                    "Could not verify restored database: {}; rollback {}",
                    e,
                    if rollback_result.is_ok() {
                        "succeeded"
                    } else {
                        "failed; rollback backup is available"
                    }
                )))
            }
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_restore_database".to_string())))
}

#[no_mangle]
pub extern "C" fn celestial_create_local_archive_account() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let accounts = match ctx.db.get_accounts() {
            Ok(accounts) => accounts,
            Err(e) => {
                return to_c_string::<()>(Err(format!("Could not inspect local archive: {}", e)))
            }
        };
        if let Some(account) = accounts
            .iter()
            .find(|account| account.provider_type == "local_archive")
        {
            return to_c_string(Ok(account.id.clone()));
        }

        let id = Uuid::new_v4().to_string();
        let archive_email = if accounts
            .iter()
            .any(|account| account.email.trim().is_empty())
        {
            format!("local-archive-{}@invalid", Uuid::new_v4().simple())
        } else {
            String::new()
        };
        let account = AccountRecord {
            id: id.clone(),
            email: archive_email,
            display_name: "Local Mail Archive".to_string(),
            provider_type: "local_archive".to_string(),
            incoming_protocol: "local".to_string(),
            auth_mode: "local".to_string(),
            imap_host: String::new(),
            imap_port: 0,
            imap_ssl: false,
            smtp_host: String::new(),
            smtp_port: 0,
            smtp_ssl: false,
            is_active: false,
            created_at: chrono::Utc::now().timestamp_millis(),
            incoming_username: None,
            incoming_security: "none".to_string(),
            smtp_username: None,
            smtp_security: "none".to_string(),
            smtp_auth_mode: "none".to_string(),
            leave_on_server: true,
            oauth_config_json: None,
        };
        match ctx.db.insert_account(&account) {
            Ok(()) => to_c_string(Ok(id)),
            Err(e) => to_c_string::<()>(Err(format!("Could not create local archive: {}", e))),
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err(
            "Panic in celestial_create_local_archive_account".to_string()
        ))
    })
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_import_raw_mime_batch(
    payload_ptr: *const c_char,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let payload = unsafe { parse_c_str(payload_ptr) };
        let items: Vec<RawMimeImportItem> = match serde_json::from_str(&payload) {
            Ok(items) => items,
            Err(e) => {
                return to_c_string::<()>(Err(format!("Invalid raw mail import payload: {}", e)))
            }
        };

        let _cst_batch = ctx.db.begin_cst_batch();
        let mut messages = Vec::new();
        let mut cid_pairs: Vec<(String, String)> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut skipped = 0_u32;
        let mut errors = Vec::new();
        let mut created_attachment_paths = Vec::new();

        for item in items {
            if item.account_id.trim().is_empty() || item.folder_id.trim().is_empty() {
                errors.push(format!(
                    "{}: missing destination account or folder",
                    item.source_key
                ));
                continue;
            }
            let raw = match BASE64.decode(item.raw_base64.as_bytes()) {
                Ok(raw) => raw,
                Err(e) => {
                    errors.push(format!(
                        "{}: invalid base64 message data: {}",
                        item.source_key, e
                    ));
                    continue;
                }
            };
            let id = imported_message_id(&item.account_id, &item.folder_id, &raw);
            if !seen.insert(id.clone()) {
                skipped += 1;
                continue;
            }
            match ctx.db.message_exists(&id) {
                Ok(true) => {
                    skipped += 1;
                    continue;
                }
                Ok(false) => {}
                Err(e) => {
                    errors.push(format!(
                        "{}: duplicate check failed: {}",
                        item.source_key, e
                    ));
                    continue;
                }
            }

            let parsed = parse_mime_bytes_with_dir(&raw, &id, Some(ctx.db.storage_dir()));
            cid_pairs.extend(parsed.cid_attachments);
            if parsed.subject == "Unparsed message"
                && parsed.sender_address.is_empty()
                && parsed.body_text.is_empty()
                && parsed.attachments.is_empty()
            {
                errors.push(format!(
                    "{}: Rust MIME parser could not read this message",
                    item.source_key
                ));
                continue;
            }
            created_attachment_paths.extend(
                parsed
                    .attachments
                    .iter()
                    .filter_map(|attachment| attachment.local_path.clone()),
            );
            messages.push(MessageRecord {
                id,
                account_id: item.account_id,
                folder_id: item.folder_id,
                server_uid: 0,
                server_uidl: Some(item.source_key),
                sender_name: parsed.sender_name,
                sender_address: parsed.sender_address,
                to_recipients: parsed.to_recipients,
                cc_recipients: parsed.cc_recipients,
                bcc_recipients: parsed.bcc_recipients,
                subject: parsed.subject,
                snippet: parsed.snippet,
                body_text: parsed.body_text,
                body_html: parsed.body_html,
                timestamp: parsed.date_millis.unwrap_or(0),
                is_read: item.is_read,
                is_starred: false,
                is_important: false,
                is_draft: false,
                has_attachments: !parsed.attachments.is_empty(),
                size_bytes: raw.len() as u64,
                attachments: parsed.attachments,
                tag_ids: Vec::new(),
            });
        }

        let inserted = match ctx.db.save_messages_batch(&messages) {
            Ok((inserted, updated)) => {
                for (att_id, cid) in cid_pairs {
                    let _ = ctx
                        .db
                        .set_attachment_cid_and_hash(&att_id, Some(&cid), true, None);
                }
                skipped += updated;
                inserted
            }
            Err(e) => {
                for path in created_attachment_paths {
                    let _ = std::fs::remove_file(path);
                }
                return to_c_string::<()>(Err(format!(
                    "Could not persist imported messages: {}",
                    e
                )));
            }
        };
        to_c_string(Ok(RawMimeImportResult {
            inserted,
            skipped,
            failed: errors.len() as u32,
            errors,
        }))
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_import_raw_mime_batch".to_string()))
    })
}

#[no_mangle]
pub extern "C" fn celestial_get_accounts() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        let accounts = match ctx.db.get_accounts() {
            Ok(a) => a,
            Err(e) => return to_c_string::<()>(Err(format!("Failed to load accounts: {}", e))),
        };

        let counts = ctx.db.get_mailbox_counts().ok();
        let mut enriched = Vec::with_capacity(accounts.len());

        for acc in accounts {
            let is_local_archive = acc.provider_type == "local_archive";
            let has_credentials = !is_local_archive
                && CredentialVault::get_secret_opt(&acc.id)
                    .ok()
                    .flatten()
                    .map(|s| !s.trim().is_empty())
                    .unwrap_or(false);

            let sync_row = ctx.db.get_account_sync_status(&acc.id).ok().flatten();
            let (
                last_sync_time,
                mut sync_status,
                mut last_error,
                messages_retrieved,
                messages_updated,
            ) = match sync_row {
                Some(s) => (
                    s.last_sync_time,
                    s.sync_status,
                    s.last_error,
                    s.messages_retrieved,
                    s.messages_updated,
                ),
                None => (0, "not_connected".to_string(), None, 0, 0),
            };

            if is_local_archive {
                sync_status = "local_archive".to_string();
                last_error = None;
            } else if !has_credentials {
                sync_status = "auth_required".to_string();
                if last_error.is_none() {
                    last_error = Some(if acc.auth_mode.eq_ignore_ascii_case("oauth2") {
                        "OAuth2 token missing in Windows Credential Manager".to_string()
                    } else {
                        "Credentials missing in Windows Credential Manager".to_string()
                    });
                }
            }

            let acc_count = counts
                .as_ref()
                .and_then(|c| c.account_counts.iter().find(|ac| ac.account_id == acc.id));
            let auto_sync_enabled = ctx
                .db
                .get_setting(&format!("account_auto_sync.{}", acc.id))
                .ok()
                .flatten()
                .map(|value| value != "false")
                .unwrap_or(true);

            enriched.push(AccountWithStatusRecord {
                unread_count: acc_count.map(|c| c.unread_count).unwrap_or(0),
                total_count: acc_count.map(|c| c.total_count).unwrap_or(0),
                account: acc,
                auto_sync_enabled,
                has_credentials,
                last_sync_time,
                sync_status,
                last_error,
                messages_retrieved,
                messages_updated,
            });
        }

        to_c_string(Ok(enriched))
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_get_accounts".to_string())))
}

#[derive(Deserialize)]
struct AddAccountPayload {
    email: String,
    display_name: String,
    password: Option<String>,
    provider_type: Option<String>,
    incoming_protocol: Option<String>,
    auth_mode: Option<String>,
    imap_host: Option<String>,
    imap_port: Option<u16>,
    imap_ssl: Option<bool>,
    smtp_host: Option<String>,
    smtp_port: Option<u16>,
    smtp_ssl: Option<bool>,
    incoming_username: Option<String>,
    incoming_security: Option<String>,
    smtp_username: Option<String>,
    smtp_security: Option<String>,
    smtp_auth_mode: Option<String>,
    smtp_password: Option<String>,
    leave_on_server: Option<bool>,
    oauth2: Option<OAuth2Config>,
}

#[cfg(test)]
fn validate_account_server_settings(
    incoming_protocol: &str,
    incoming_host: &str,
    incoming_port: u16,
    smtp_host: &str,
    smtp_port: u16,
) -> Result<(), String> {
    let protocol = if incoming_protocol.eq_ignore_ascii_case("imap") {
        "IMAP"
    } else if incoming_protocol.eq_ignore_ascii_case("pop3") {
        "POP3"
    } else {
        return Err(format!(
            "Unsupported incoming mail protocol: {}",
            incoming_protocol
        ));
    };
    validate_endpoint(incoming_host, incoming_port, protocol)?;
    validate_endpoint(smtp_host, smtp_port, "SMTP")
}

#[cfg(test)]
mod account_server_settings_tests {
    use super::{
        classify_connection_error, run_connection_test_detailed, validate_account_server_settings,
    };
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    #[test]
    fn account_configuration_requires_supported_protocol_and_valid_endpoints() {
        assert!(validate_account_server_settings(
            "imap",
            "imap.example.test",
            993,
            "smtp.example.test",
            465
        )
        .is_ok());
        assert!(
            validate_account_server_settings("imap", "", 993, "smtp.example.test", 465).is_err()
        );
        assert!(validate_account_server_settings(
            "imap",
            "imap.example.test",
            0,
            "smtp.example.test",
            465
        )
        .is_err());
        assert!(validate_account_server_settings(
            "smtp",
            "imap.example.test",
            993,
            "smtp.example.test",
            465
        )
        .is_err());
    }

    #[test]
    fn error_classifier_distinguishes_all_connection_and_auth_failures() {
        assert_eq!(
            classify_connection_error(
                "failed to lookup address information: No such host",
                false,
                "IMAP",
                "bad.invalid",
                993
            )
            .0,
            "dns_failure"
        );
        assert_eq!(
            classify_connection_error(
                "Connection timed out connecting to 1.2.3.4:993",
                false,
                "IMAP",
                "1.2.3.4",
                993
            )
            .0,
            "connection_timeout"
        );
        assert_eq!(
            classify_connection_error(
                "TLS handshake failed: certificate verify failed",
                false,
                "IMAP",
                "mail.test",
                993
            )
            .0,
            "tls_failure"
        );
        assert_eq!(
            classify_connection_error(
                "OAuth access token expired and no refresh token is stored",
                true,
                "OAuth",
                "imap.gmail.com",
                993
            )
            .0,
            "expired_access_token"
        );
        assert_eq!(
            classify_connection_error(
                "OAuth refresh failed (invalid_grant): Token has been revoked",
                true,
                "OAuth",
                "imap.gmail.com",
                993
            )
            .0,
            "oauth_failure"
        );
        assert_eq!(
            classify_connection_error(
                "IMAP unsupported authentication mechanism: host does not advertise AUTH=XOAUTH2",
                true,
                "IMAP",
                "mail.test",
                993
            )
            .0,
            "unsupported_auth_mechanism"
        );
        assert_eq!(
            classify_connection_error(
                "IMAP login failed: Invalid credentials (AUTHENTICATIONFAILED)",
                false,
                "IMAP",
                "imap.test",
                993
            )
            .0,
            "auth_rejected"
        );
        assert_eq!(
            classify_connection_error(
                "SMTP sending failure via smtp.test: 550 5.7.1 Relay access denied",
                false,
                "SMTP",
                "smtp.test",
                465
            )
            .0,
            "smtp_send_failure"
        );
    }

    #[tokio::test]
    async fn independent_connection_test_reports_incoming_ok_and_outgoing_rejected_separately() {
        // Controlled IMAP server accepting login
        let imap_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let imap_port = imap_listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            if let Ok((socket, _)) = imap_listener.accept().await {
                let (r, mut w) = socket.into_split();
                let mut reader = BufReader::new(r);
                let _ = w
                    .write_all(b"* OK [CAPABILITY IMAP4rev1 AUTH=PLAIN] Ready\r\n")
                    .await;
                let mut line = String::new();
                while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                    let tag = line.split_whitespace().next().unwrap_or("A1");
                    let _ = w.write_all(format!("{} OK Done\r\n", tag).as_bytes()).await;
                    if line.to_uppercase().contains("LOGOUT") {
                        break;
                    }
                    line.clear();
                }
            }
        });

        // Controlled SMTP server rejecting credentials with 535
        let smtp_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let smtp_port = smtp_listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            if let Ok((socket, _)) = smtp_listener.accept().await {
                let (r, mut w) = socket.into_split();
                let mut reader = BufReader::new(r);
                let _ = w.write_all(b"220 localhost ESMTP\r\n").await;
                let mut line = String::new();
                while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                    let upper = line.trim().to_uppercase();
                    if upper.starts_with("EHLO") {
                        let _ = w
                            .write_all(b"250-localhost\r\n250 AUTH PLAIN LOGIN\r\n")
                            .await;
                    } else if upper.starts_with("AUTH ") {
                        let _ = w
                            .write_all(b"535 5.7.8 Authentication credentials invalid\r\n")
                            .await;
                    } else if upper == "QUIT" {
                        let _ = w.write_all(b"221 Bye\r\n").await;
                        break;
                    } else {
                        let _ = w.write_all(b"250 Ok\r\n").await;
                    }
                    line.clear();
                }
            }
        });

        let report = run_connection_test_detailed(
            "imap",
            "cs.gandhidham@divyashipping.com".to_string(),
            "password",
            "secret".to_string(),
            "127.0.0.1".to_string(),
            imap_port,
            false,
            "127.0.0.1".to_string(),
            smtp_port,
            false,
            None,
        )
        .await;

        assert!(!report.overall_ok);
        assert!(report.incoming.ok);
        assert!(!report.outgoing.ok);
        assert_eq!(report.outgoing.error_kind.as_deref(), Some("auth_rejected"));
    }
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_add_account(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        let payload_str = unsafe { parse_c_str(payload_ptr) };
        let payload: AddAccountPayload = match serde_json::from_str(&payload_str) {
            Ok(p) => p,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid JSON payload: {}", e))),
        };

        let email_trimmed = payload.email.trim().to_string();
        let preset = ProviderRegistry::get_preset_for_email(&email_trimmed);
        let prov_type = payload.provider_type.unwrap_or_else(|| {
            preset
                .as_ref()
                .map(|p| p.name.to_string())
                .unwrap_or_else(|| "Custom".to_string())
        });
        let incoming_protocol = payload.incoming_protocol.unwrap_or_else(|| {
            if prov_type.to_lowercase().contains("pop") {
                "pop3".to_string()
            } else {
                "imap".to_string()
            }
        });
        let i_host = payload
            .imap_host
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                preset.as_ref().map(|p| {
                    if incoming_protocol.eq_ignore_ascii_case("pop3") && !p.pop3_host.is_empty() {
                        p.pop3_host.to_string()
                    } else {
                        p.imap_host.to_string()
                    }
                })
            })
            .unwrap_or_default();
        let i_port = payload
            .imap_port
            .or_else(|| {
                preset.as_ref().map(|p| {
                    if incoming_protocol.eq_ignore_ascii_case("pop3") {
                        p.pop3_port
                    } else {
                        p.imap_port
                    }
                })
            })
            .unwrap_or(if incoming_protocol.eq_ignore_ascii_case("pop3") {
                995
            } else {
                993
            });
        let i_ssl = payload
            .imap_ssl
            .or_else(|| {
                preset.as_ref().map(|p| {
                    if incoming_protocol.eq_ignore_ascii_case("pop3") {
                        p.pop3_ssl
                    } else {
                        p.imap_ssl
                    }
                })
            })
            .unwrap_or(true);
        let s_host = payload
            .smtp_host
            .filter(|s| !s.trim().is_empty())
            .or_else(|| preset.as_ref().map(|p| p.smtp_host.to_string()))
            .unwrap_or_default();
        let s_port = payload
            .smtp_port
            .or_else(|| preset.as_ref().map(|p| p.smtp_port))
            .unwrap_or(465);
        let s_ssl = payload
            .smtp_ssl
            .or_else(|| preset.as_ref().map(|p| p.smtp_ssl))
            .unwrap_or(true);

        let i_sec = payload.incoming_security.unwrap_or_else(|| {
            if i_ssl {
                "ssl_tls".to_string()
            } else if crate::protocols::is_loopback_host(&i_host) {
                "none".to_string()
            } else {
                "starttls".to_string()
            }
        });
        let s_sec = payload.smtp_security.unwrap_or_else(|| {
            if s_port == 465 || (s_ssl && !matches!(s_port, 25 | 587 | 2525)) {
                "ssl_tls".to_string()
            } else if !s_ssl && crate::protocols::is_loopback_host(&s_host) {
                "none".to_string()
            } else {
                "starttls".to_string()
            }
        });

        let req = CreateAccountRequest {
            email: email_trimmed,
            display_name: payload.display_name,
            provider_name: Some(prov_type),
            incoming_protocol,
            incoming_host: i_host,
            incoming_port: i_port,
            incoming_security: i_sec,
            incoming_auth_method: payload.auth_mode.clone(),
            incoming_username: payload.incoming_username,
            incoming_password: payload.password,
            leave_on_server: payload.leave_on_server.unwrap_or(true),
            smtp_host: s_host,
            smtp_port: s_port,
            smtp_security: s_sec,
            smtp_auth_method: payload.smtp_auth_mode.or(payload.auth_mode),
            smtp_username: payload.smtp_username,
            smtp_password: payload.smtp_password,
            oauth2: payload.oauth2,
        };

        match AccountManager::create_account(&ctx.db, req) {
            Ok((_rec, enriched)) => to_c_string(Ok(enriched)),
            Err(e) => to_c_string::<()>(Err(e)),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_add_account".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_create_account_v2(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let payload_str = unsafe { parse_c_str(payload_ptr) };
        let req: CreateAccountRequest = match serde_json::from_str(&payload_str) {
            Ok(r) => r,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid account payload: {e}"))),
        };
        match AccountManager::create_account(&ctx.db, req) {
            Ok((_rec, enriched)) => to_c_string(Ok(enriched)),
            Err(e) => to_c_string::<()>(Err(e)),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_create_account_v2".to_string())))
}

#[derive(Deserialize)]
struct DiscoverAccountPayload {
    email: String,
    preferred_protocol: Option<String>,
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_discover_account_config(
    payload_ptr: *const c_char,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let payload_str = unsafe { parse_c_str(payload_ptr) };
        let payload: DiscoverAccountPayload = match serde_json::from_str(&payload_str) {
            Ok(p) => p,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid discovery payload: {e}"))),
        };
        let preferred = payload
            .preferred_protocol
            .as_deref()
            .and_then(|s| IncomingProtocol::from_lossy(s).ok())
            .unwrap_or(IncomingProtocol::Imap);
        let rt = get_runtime();
        let report = rt.block_on(ServerDiscovery::discover(&payload.email, preferred));
        to_c_string(Ok(report))
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_discover_account_config".to_string()))
    })
}

#[derive(Deserialize)]
struct ValidateAccountConfigPayload {
    email: String,
    incoming_protocol: String,
    incoming_host: String,
    incoming_port: u16,
    incoming_security: String,
    incoming_auth_method: Option<String>,
    incoming_username: Option<String>,
    incoming_password: String,
    smtp_host: String,
    smtp_port: u16,
    smtp_security: String,
    smtp_auth_method: Option<String>,
    smtp_username: Option<String>,
    smtp_password: Option<String>,
    account_id: Option<String>,
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_validate_account_config(
    payload_ptr: *const c_char,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let payload_str = unsafe { parse_c_str(payload_ptr) };
        let p: ValidateAccountConfigPayload = match serde_json::from_str(&payload_str) {
            Ok(v) => v,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid validation payload: {e}"))),
        };
        let incoming_proto = match IncomingProtocol::from_lossy(&p.incoming_protocol) {
            Ok(v) => v,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let incoming_sec =
            SocketSecurity::from_lossy(&p.incoming_security, true, p.incoming_port, false);
        let smtp_sec =
            SocketSecurity::from_lossy(&p.smtp_security, p.smtp_port == 465, p.smtp_port, true);
        let incoming_auth = p
            .incoming_auth_method
            .as_deref()
            .map(AuthMethod::from_lossy)
            .unwrap_or(AuthMethod::PasswordCleartext);
        let smtp_auth = p
            .smtp_auth_method
            .as_deref()
            .map(AuthMethod::from_lossy)
            .unwrap_or(incoming_auth);
        let incoming_username = p
            .incoming_username
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(p.email.trim())
            .to_string();
        let smtp_username = p
            .smtp_username
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&incoming_username)
            .to_string();
        let incoming_cfg = IncomingServerConfig {
            protocol: incoming_proto,
            hostname: p.incoming_host.trim().to_string(),
            port: p.incoming_port,
            security: incoming_sec,
            auth_method: incoming_auth,
            username: incoming_username,
            leave_on_server: true,
        };
        let outgoing_cfg = OutgoingServerConfig {
            hostname: p.smtp_host.trim().to_string(),
            port: p.smtp_port,
            security: smtp_sec,
            auth_method: smtp_auth,
            username: smtp_username,
        };
        let mut incoming_secret = p.incoming_password;
        let incoming_was_supplied = !incoming_secret.is_empty();
        let mut smtp_secret = p.smtp_password.unwrap_or_default();
        let smtp_was_supplied = !smtp_secret.is_empty();
        if let Some(ref acc_id) = p.account_id {
            if let Some(Ok(Some(ctx))) = ENGINE.get().map(|c| c.db.get_account(acc_id)) {
                let saved = account_persistence::from_record(&ctx);
                if let Err(e) = saved.validate_account_association(acc_id, &p.email) {
                    return to_c_string::<()>(Err(e));
                }
                if incoming_secret.is_empty() && incoming_auth != AuthMethod::None {
                    if let Ok(Some(s)) = load_incoming_secret(acc_id) {
                        incoming_secret = s;
                    }
                }
                // Only load saved outgoing secret when the user did NOT supply a fresh
                // incoming password (avoids testing a stale `<id>.smtp` entry against a
                // newly entered App Password when incoming/SMTP share credentials).
                if !smtp_was_supplied && !incoming_was_supplied && smtp_auth != AuthMethod::None {
                    if let Ok(Some(s)) = load_outgoing_secret(acc_id) {
                        smtp_secret = s;
                    }
                }
            }
        }
        if smtp_secret.is_empty() && smtp_auth != AuthMethod::None {
            smtp_secret = incoming_secret.clone();
        }

        let rt = get_runtime();
        let report = rt.block_on(ConnectionValidator::validate_both(
            &incoming_cfg,
            &incoming_secret,
            &outgoing_cfg,
            &smtp_secret,
            p.account_id.as_deref(),
        ));
        to_c_string(Ok(report))
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_validate_account_config".to_string()))
    })
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_remove_account(account_id_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        let account_id = unsafe { parse_c_str(account_id_ptr) };
        if let Err(e) = AccountManager::remove_account(&ctx.db, &account_id) {
            return to_c_string::<()>(Err(e));
        }

        to_c_string(Ok(true))
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_remove_account".to_string())))
}

#[derive(Deserialize)]
struct TestConnectionPayload {
    email: String,
    password: String,
    incoming_protocol: Option<String>,
    auth_mode: Option<String>,
    imap_host: String,
    imap_port: u16,
    imap_ssl: bool,
    smtp_host: String,
    smtp_port: u16,
    smtp_ssl: bool,
}

#[derive(Serialize, Clone)]
struct ConnectionTestSideReport {
    ok: bool,
    protocol: String,
    host: String,
    port: u16,
    security: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    error_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    summary: String,
}

#[derive(Serialize, Clone)]
struct DetailedConnectionTestReport {
    overall_ok: bool,
    summary: String,
    incoming: ConnectionTestSideReport,
    outgoing: ConnectionTestSideReport,
}

fn security_label(protocol: &str, host: &str, port: u16, ssl: bool) -> String {
    if protocol.eq_ignore_ascii_case("smtp") {
        if port == 465 || (ssl && port != 587 && port != 2525) {
            "SSL/TLS".to_string()
        } else if matches!(port, 25 | 587 | 2525)
            || !crate::protocols::is_loopback_test_endpoint(host, port)
        {
            "STARTTLS".to_string()
        } else {
            "Plaintext (local)".to_string()
        }
    } else if ssl {
        "SSL/TLS".to_string()
    } else if protocol.eq_ignore_ascii_case("imap")
        && (port == 143 || !crate::protocols::is_loopback_test_endpoint(host, port))
    {
        "STARTTLS".to_string()
    } else {
        "Plaintext".to_string()
    }
}

fn classify_connection_error(
    raw: &str,
    use_oauth2: bool,
    protocol: &str,
    host: &str,
    port: u16,
) -> (&'static str, String) {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("failed to lookup address")
        || lower.contains("no such host")
        || lower.contains("os error 11001")
        || lower.contains("os error 11004")
        || lower.contains("name or service not known")
        || lower.contains("temporary failure in name resolution")
    {
        return (
            "dns_failure",
            format!(
                "DNS lookup failed for {} ({}). Check the server hostname and network DNS.",
                host, raw
            ),
        );
    }
    if lower.contains("timed out") || lower.contains("timeout") || lower.contains("os error 10060")
    {
        return (
            "connection_timeout",
            format!(
                "{} connection to {}:{} timed out. Verify host, port, and firewall rules.",
                protocol, host, port
            ),
        );
    }
    if lower.contains("unsupported authentication mechanism")
        || lower.contains("does not advertise auth=xoauth2")
        || lower.contains("does not advertise xoauth2")
        || lower.contains("unknown mechanism")
        || lower.contains("no compatible authentication")
        || lower.contains("504 ")
    {
        return (
            "unsupported_auth_mechanism",
            format!("Unsupported authentication mechanism on {}: {}", host, raw),
        );
    }
    if lower.contains("oauth access token expired")
        || lower.contains("token_expired")
        || lower.contains("invalid_token")
        || lower.contains("aadsts70008")
        || (use_oauth2 && lower.contains("expired") && !lower.contains("certificate"))
    {
        return (
            "expired_access_token",
            format!("Expired OAuth access token: {}", raw),
        );
    }
    if lower.contains("oauth refresh failed")
        || lower.contains("invalid_grant")
        || lower.contains("consent_required")
        || lower.contains("interaction_required")
        || lower.contains("revoked")
        || lower.contains("aadsts65001")
        || lower.contains("xoauth2")
    {
        return (
            "oauth_failure",
            format!("OAuth 2.0 authorization failed: {}", raw),
        );
    }
    if lower.contains("tls")
        || lower.contains("ssl")
        || lower.contains("certificate")
        || lower.contains("handshake")
        || lower.contains("starttls")
        || lower.contains("schannel")
    {
        return (
            "tls_failure",
            format!("TLS/SSL failure connecting to {}:{}: {}", host, port, raw),
        );
    }
    if lower.contains("smtp sending failure")
        || lower.contains("550")
        || lower.contains("551")
        || lower.contains("552")
        || lower.contains("553")
        || lower.contains("554")
        || lower.contains("relay")
    {
        return ("smtp_send_failure", raw.to_string());
    }
    if lower.contains("authenticationfailed")
        || lower.contains("invalid credentials")
        || lower.contains("login failed")
        || lower.contains("password rejected")
        || lower.contains("username rejected")
        || lower.contains("authentication rejected")
        || lower.contains("535")
        || lower.contains("credentials")
    {
        return (
            "auth_rejected",
            format!("Authentication rejected by {}: {}", host, raw),
        );
    }
    if lower.contains("connection refused")
        || lower.contains("os error 10061")
        || lower.contains("os error 10051")
        || lower.contains("unreachable")
        || lower.contains("tcp connect error")
        || lower.contains("failed to connect")
        || lower.contains("closed connection")
    {
        return (
            "connection_refused",
            format!("Could not connect to {}:{} ({}).", host, port, raw),
        );
    }
    ("connection_failed", raw.to_string())
}

fn failed_side(
    protocol: &str,
    host: &str,
    port: u16,
    ssl: bool,
    kind: &str,
    err: String,
) -> ConnectionTestSideReport {
    ConnectionTestSideReport {
        ok: false,
        protocol: protocol.to_string(),
        host: host.to_string(),
        port,
        security: security_label(protocol, host, port, ssl),
        error_kind: Some(kind.to_string()),
        summary: err.clone(),
        error: Some(err),
    }
}

async fn run_connection_test_detailed(
    incoming_protocol: &str,
    email: String,
    auth_mode: &str,
    raw_secret: String,
    imap_host: String,
    imap_port: u16,
    imap_ssl: bool,
    smtp_host: String,
    smtp_port: u16,
    smtp_ssl: bool,
    account_id: Option<&str>,
) -> DetailedConnectionTestReport {
    let incoming_proto_label = if incoming_protocol.eq_ignore_ascii_case("pop3") {
        "POP3"
    } else if incoming_protocol.eq_ignore_ascii_case("imap") {
        "IMAP"
    } else {
        incoming_protocol
    };

    if email.trim().is_empty() {
        let msg = "Email address is required".to_string();
        return DetailedConnectionTestReport {
            overall_ok: false,
            summary: msg.clone(),
            incoming: failed_side(
                incoming_proto_label,
                &imap_host,
                imap_port,
                imap_ssl,
                "invalid_settings",
                msg.clone(),
            ),
            outgoing: failed_side(
                "SMTP",
                &smtp_host,
                smtp_port,
                smtp_ssl,
                "invalid_settings",
                msg,
            ),
        };
    }

    if raw_secret.trim().is_empty() {
        let msg = if auth_mode.eq_ignore_ascii_case("oauth2") {
            "OAuth 2.0 credentials are missing. Sign in with OAuth first.".to_string()
        } else {
            "Password or app password is required".to_string()
        };
        return DetailedConnectionTestReport {
            overall_ok: false,
            summary: msg.clone(),
            incoming: failed_side(
                incoming_proto_label,
                &imap_host,
                imap_port,
                imap_ssl,
                "auth_rejected",
                msg.clone(),
            ),
            outgoing: failed_side(
                "SMTP",
                &smtp_host,
                smtp_port,
                smtp_ssl,
                "auth_rejected",
                msg,
            ),
        };
    }

    let (secret, use_oauth2) =
        match OAuthTokenManager::resolve_secret(account_id, auth_mode, &raw_secret).await {
            Ok(pair) => pair,
            Err(err) => {
                let (kind, friendly) = classify_connection_error(
                    &err,
                    auth_mode.eq_ignore_ascii_case("oauth2"),
                    "OAuth",
                    &imap_host,
                    imap_port,
                );
                return DetailedConnectionTestReport {
                    overall_ok: false,
                    summary: friendly.clone(),
                    incoming: failed_side(
                        incoming_proto_label,
                        &imap_host,
                        imap_port,
                        imap_ssl,
                        kind,
                        friendly.clone(),
                    ),
                    outgoing: failed_side("SMTP", &smtp_host, smtp_port, smtp_ssl, kind, friendly),
                };
            }
        };

    let incoming_fut = async {
        let sec = security_label(incoming_proto_label, &imap_host, imap_port, imap_ssl);
        let Ok(proto_enum) = IncomingProtocol::from_lossy(incoming_protocol) else {
            return failed_side(
                incoming_proto_label,
                &imap_host,
                imap_port,
                imap_ssl,
                "invalid_settings",
                format!("Unsupported incoming mail protocol: {}", incoming_protocol),
            );
        };
        let in_sec = SocketSecurity::from_lossy(
            if imap_ssl {
                "ssl_tls"
            } else if crate::protocols::is_loopback_test_endpoint(&imap_host, imap_port) {
                "none"
            } else {
                "starttls"
            },
            imap_ssl,
            imap_port,
            false,
        );
        let in_cfg = IncomingServerConfig {
            protocol: proto_enum,
            hostname: imap_host.clone(),
            port: imap_port,
            security: in_sec,
            auth_method: AuthMethod::from_lossy(auth_mode),
            username: email.clone(),
            leave_on_server: true,
        };
        let side = ConnectionValidator::validate_incoming(&in_cfg, &secret, account_id).await;
        ConnectionTestSideReport {
            ok: side.ok,
            protocol: side.protocol,
            host: side.host,
            port: side.port,
            security: if side.security.is_empty() {
                sec
            } else {
                side.security
            },
            error_kind: side.error_kind,
            error: side.error,
            summary: side.summary,
        }
    };

    let outgoing_fut = async {
        let sec = security_label("SMTP", &smtp_host, smtp_port, smtp_ssl);
        let smtp_config = SmtpSessionConfig {
            host: smtp_host.clone(),
            port: smtp_port,
            ssl: smtp_ssl,
            username: email.clone(),
            password: secret.clone(),
            use_oauth2,
        };
        match CelestialSmtpClient::test_connection(&smtp_config).await {
            Ok(()) => ConnectionTestSideReport {
                ok: true,
                protocol: "SMTP".to_string(),
                host: smtp_host.clone(),
                port: smtp_port,
                security: sec.clone(),
                error_kind: None,
                error: None,
                summary: format!("SMTP verified on {}:{} ({})", smtp_host, smtp_port, sec),
            },
            Err(err) => {
                let (kind, friendly) =
                    classify_connection_error(&err, use_oauth2, "SMTP", &smtp_host, smtp_port);
                failed_side("SMTP", &smtp_host, smtp_port, smtp_ssl, kind, friendly)
            }
        }
    };

    let (incoming, outgoing) = tokio::join!(incoming_fut, outgoing_fut);
    let overall_ok = incoming.ok && outgoing.ok;
    let summary = if overall_ok {
        format!(
            "Incoming ({}) and outgoing (SMTP) connections verified.",
            incoming.protocol
        )
    } else if !incoming.ok && !outgoing.ok {
        format!(
            "Incoming failed: {} | Outgoing failed: {}",
            incoming.summary, outgoing.summary
        )
    } else if !incoming.ok {
        format!(
            "Incoming failed: {} (SMTP outgoing succeeded)",
            incoming.summary
        )
    } else {
        format!(
            "Outgoing SMTP failed: {} ({} incoming succeeded)",
            outgoing.summary, incoming.protocol
        )
    };

    DetailedConnectionTestReport {
        overall_ok,
        summary,
        incoming,
        outgoing,
    }
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_test_connection(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let payload_str = unsafe { parse_c_str(payload_ptr) };
        let payload: TestConnectionPayload = match serde_json::from_str(&payload_str) {
            Ok(p) => p,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid test payload: {}", e))),
        };
        let auth_mode = payload.auth_mode.as_deref().unwrap_or("password");
        let proto = payload.incoming_protocol.as_deref().unwrap_or("imap");

        let rt = get_runtime();
        rt.block_on(async {
            let report = run_connection_test_detailed(
                proto,
                payload.email,
                auth_mode,
                payload.password,
                payload.imap_host,
                payload.imap_port,
                payload.imap_ssl,
                payload.smtp_host,
                payload.smtp_port,
                payload.smtp_ssl,
                None,
            )
            .await;
            if report.overall_ok {
                to_c_string(Ok(report.summary))
            } else {
                to_c_string::<()>(Err(report.summary))
            }
        })
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_test_connection".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_test_connection_detailed(
    payload_ptr: *const c_char,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let payload_str = unsafe { parse_c_str(payload_ptr) };
        let payload: TestConnectionPayload = match serde_json::from_str(&payload_str) {
            Ok(p) => p,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid test payload: {}", e))),
        };
        let auth_mode = payload.auth_mode.as_deref().unwrap_or("password");
        let proto = payload.incoming_protocol.as_deref().unwrap_or("imap");

        let rt = get_runtime();
        rt.block_on(async {
            let report = run_connection_test_detailed(
                proto,
                payload.email,
                auth_mode,
                payload.password,
                payload.imap_host,
                payload.imap_port,
                payload.imap_ssl,
                payload.smtp_host,
                payload.smtp_port,
                payload.smtp_ssl,
                None,
            )
            .await;
            to_c_string(Ok(report))
        })
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err(
            "Panic in celestial_test_connection_detailed".to_string()
        ))
    })
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_sync_account(account_id_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        let account_id = unsafe { parse_c_str(account_id_ptr) };
        let rt = get_runtime();

        rt.block_on(async {
            match ctx.sync_engine.sync_account(&account_id).await {
                Ok(result) => to_c_string(Ok(result)),
                Err(err) => to_c_string::<()>(Err(err)),
            }
        })
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_sync_account".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_get_sync_diagnostics(
    account_id_ptr: *const c_char,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let account_id = unsafe { parse_c_str(account_id_ptr) };
        match ctx.db.get_sync_diagnostics(&account_id, 20) {
            Ok(records) => to_c_string(Ok(records)),
            Err(error) => to_c_string::<()>(Err(format!(
                "Failed to load synchronization diagnostics: {}",
                error
            ))),
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_get_sync_diagnostics".to_string()))
    })
}

#[no_mangle]
pub extern "C" fn celestial_set_download_speed_limit(bytes_per_sec: u64) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        ctx.sync_engine.set_download_speed_limit(bytes_per_sec);
        let _ = ctx
            .db
            .set_setting("download_speed_limit", &bytes_per_sec.to_string());
        to_c_string(Ok(true))
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err(
            "Panic in celestial_set_download_speed_limit".to_string()
        ))
    })
}

#[no_mangle]
pub extern "C" fn celestial_get_sync_progress() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        to_c_string(Ok(ctx.sync_engine.progress_snapshot()))
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_get_sync_progress".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_cancel_sync(account_id_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let account_id = unsafe { parse_c_str(account_id_ptr) };
        let target = if account_id.trim().is_empty() {
            None
        } else {
            Some(account_id.as_str())
        };
        ctx.sync_engine.cancel_sync(target);
        to_c_string(Ok(true))
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_cancel_sync".to_string())))
}

#[derive(Deserialize)]
struct MeasureNetworkSpeedPayload {
    download_url: String,
    upload_url: Option<String>,
    upload_bytes: Option<usize>,
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_measure_network_speed(
    payload_ptr: *const c_char,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let payload_str = unsafe { parse_c_str(payload_ptr) };
        let payload: MeasureNetworkSpeedPayload = match serde_json::from_str(&payload_str) {
            Ok(p) => p,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid speed test payload: {}", e))),
        };
        if payload.download_url.trim().is_empty() {
            return to_c_string::<()>(Err("Speed test download_url is required".to_string()));
        }
        let upload_bytes = payload.upload_bytes.unwrap_or(262_144);
        let rt = get_runtime();
        let res = rt.block_on(async {
            ctx.sync_engine
                .run_controlled_speed_test(
                    &payload.download_url,
                    payload.upload_url.as_deref(),
                    upload_bytes,
                )
                .await
        });
        to_c_string(Ok(res))
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_measure_network_speed".to_string()))
    })
}

#[derive(Deserialize)]
struct SendAttachmentPayload {
    filename: String,
    content_type: String,
    local_path: String,
}

#[derive(Deserialize)]
struct SendEmailPayload {
    account_id: String,
    to: Vec<String>,
    cc: Vec<String>,
    bcc: Vec<String>,
    subject: String,
    body_text: String,
    body_html: Option<String>,
    #[serde(default)]
    attachments: Vec<SendAttachmentPayload>,
    #[serde(default)]
    reply_to: Option<String>,
    #[serde(default)]
    scheduled_at: Option<i64>,
    #[serde(default)]
    identity_name: Option<String>,
    #[serde(default)]
    identity_email: Option<String>,
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_send_email(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        let payload_str = unsafe { parse_c_str(payload_ptr) };
        let payload: SendEmailPayload = match serde_json::from_str(&payload_str) {
            Ok(p) => p,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid send payload: {}", e))),
        };

        let acc = match ctx.db.get_account(&payload.account_id) {
            Ok(Some(a)) => a,
            Ok(None) => {
                return to_c_string::<()>(Err(format!("Account {} not found", payload.account_id)))
            }
            Err(e) => return to_c_string::<()>(Err(format!("DB error: {}", e))),
        };

        let smtp_auth_method = AuthMethod::from_lossy(&acc.smtp_auth_mode);
        let password = if smtp_auth_method == AuthMethod::None {
            String::new()
        } else {
            match load_outgoing_secret(&payload.account_id) {
                Ok(Some(pwd)) if !pwd.trim().is_empty() => pwd,
                Ok(_) => {
                    return to_c_string::<()>(Err(
                        "Credentials empty for account. Update password or App Password in Settings > Accounts."
                            .to_string(),
                    ))
                }
                Err(e) => {
                    return to_c_string::<()>(Err(format!(
                        "Credentials unavailable for account: {}",
                        e
                    )))
                }
            }
        };

        let mut smtp_attachments = Vec::new();
        let mut att_records = Vec::new();
        let sent_msg_id = format!("msg_sent_{}", Uuid::new_v4().simple());

        for att in &payload.attachments {
            let bytes = match std::fs::read(&att.local_path) {
                Ok(b) => b,
                Err(e) => {
                    return to_c_string::<()>(Err(format!(
                        "Failed to read attachment '{}': {}",
                        att.filename, e
                    )))
                }
            };
            let size = bytes.len() as u64;
            smtp_attachments.push(OutboxAttachment {
                filename: att.filename.clone(),
                content_type: att.content_type.clone(),
                data: bytes,
            });
            att_records.push(AttachmentRecord {
                id: format!("att_{}", Uuid::new_v4().simple()),
                message_id: sent_msg_id.clone(),
                filename: att.filename.clone(),
                content_type: att.content_type.clone(),
                size_bytes: size,
                local_path: Some(att.local_path.clone()),
                is_downloaded: true,
            });
        }

        let rt = get_runtime();
        rt.block_on(async {
            let (resolved_secret, use_oauth2) =
                match resolve_protocol_credential(Some(&acc.id), smtp_auth_method, &password).await {
                    Ok(pair) => pair,
                    Err(e) => {
                        let safe = crate::security::redact_secret_and_sensitive_text(
                            &e,
                            &[&password],
                        );
                        return to_c_string::<()>(Err(format!("Authentication error: {}", safe)));
                    }
                };

            let smtp_username = acc
                .smtp_username
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    acc.incoming_username
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                })
                .unwrap_or(&acc.email)
                .to_string();
            let smtp_sec =
                SocketSecurity::from_lossy(&acc.smtp_security, acc.smtp_ssl, acc.smtp_port, true);
            let smtp_config = SmtpSessionConfig {
                host: acc.smtp_host,
                port: acc.smtp_port,
                ssl: matches!(smtp_sec, SocketSecurity::SslTls),
                username: smtp_username,
                password: resolved_secret,
                use_oauth2,
            };

            let from_name = payload
                .identity_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&acc.display_name)
                .to_string();
            let from_address = payload
                .identity_email
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&acc.email)
                .to_string();

            // Support scheduled sending via persistent outbox queue
            if let Some(sched_ms) = payload.scheduled_at {
                if sched_ms > chrono::Utc::now().timestamp_millis() + 5_000 {
                    let outbox_id = format!("sched_{}", Uuid::new_v4().simple());
                    let att_json = serde_json::to_string(
                        &payload
                            .attachments
                            .iter()
                            .map(|a| {
                                serde_json::json!({
                                    "filename": a.filename,
                                    "content_type": a.content_type,
                                    "local_path": a.local_path
                                })
                            })
                            .collect::<Vec<_>>(),
                    )
                    .unwrap_or_else(|_| "[]".to_string());
                    let outbox_rec = OutboxMessageRecord {
                        id: outbox_id.clone(),
                        account_id: acc.id.clone(),
                        to_recipients: payload.to.clone(),
                        cc_recipients: payload.cc.clone(),
                        bcc_recipients: payload.bcc.clone(),
                        subject: payload.subject.clone(),
                        body_text: payload.body_text.clone(),
                        body_html: payload.body_html.clone(),
                        attachments_json: att_json,
                        status: "pending".to_string(),
                        error_message: None,
                        created_at: chrono::Utc::now().timestamp(),
                        scheduled_at: Some(sched_ms),
                    };
                    if let Err(e) = ctx.db.enqueue_outbox(&outbox_rec) {
                        return to_c_string::<()>(Err(format!("Failed to schedule email: {}", e)));
                    }
                    let scheduled_msg = MessageRecord {
                        id: outbox_id,
                        account_id: acc.id.clone(),
                        folder_id: format!("acc_{}_drafts", acc.id),
                        server_uid: 0,
                        server_uidl: None,
                        sender_name: from_name,
                        sender_address: from_address,
                        to_recipients: payload.to,
                        cc_recipients: payload.cc,
                        bcc_recipients: payload.bcc,
                        subject: payload.subject,
                        snippet: payload.body_text.chars().take(100).collect(),
                        body_text: payload.body_text.clone(),
                        body_html: payload.body_html,
                        timestamp: sched_ms,
                        is_read: true,
                        is_starred: false,
                        is_important: false,
                        is_draft: true,
                        has_attachments: !att_records.is_empty(),
                        size_bytes: payload.body_text.len() as u64,
                        attachments: att_records,
                        tag_ids: Vec::new(),
                    };
                    return to_c_string(Ok(scheduled_msg));
                }
            }

            let send_req = SendEmailRequest {
                from_name: from_name.clone(),
                from_address: from_address.clone(),
                to: payload.to.clone(),
                cc: payload.cc.clone(),
                bcc: payload.bcc.clone(),
                subject: payload.subject.clone(),
                body_text: payload.body_text.clone(),
                body_html: payload.body_html.clone(),
                attachments: smtp_attachments,
            };

            match CelestialSmtpClient::send_email_with_reply_to(
                &smtp_config,
                &send_req,
                payload.reply_to.as_deref(),
            )
            .await
            {
                Ok(_response_msg) => {
                    let sent_folder_id = match ctx
                        .db
                        .ensure_account_folder(&acc.id, "sent", "Sent", "Sent")
                    {
                        Ok(fid) => fid,
                        Err(e) => {
                            return to_c_string::<()>(Err(format!(
                                "Email sent via SMTP, but failed to resolve Sent folder: {}",
                                e
                            )))
                        }
                    };

                    let single_line: String = payload
                        .body_text
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ");
                    let snippet = if single_line.chars().count() > 100 {
                        format!("{}…", single_line.chars().take(100).collect::<String>())
                    } else {
                        single_line
                    };

                    let sent_msg = MessageRecord {
                        id: sent_msg_id,
                        account_id: acc.id.clone(),
                        folder_id: sent_folder_id,
                        server_uid: 0,
                        server_uidl: None,
                        sender_name: acc.display_name,
                        sender_address: acc.email,
                        to_recipients: payload.to,
                        cc_recipients: payload.cc,
                        bcc_recipients: payload.bcc,
                        subject: payload.subject,
                        snippet,
                        body_text: payload.body_text.clone(),
                        body_html: payload.body_html,
                        timestamp: chrono::Utc::now().timestamp_millis(),
                        is_read: true,
                        is_starred: false,
                        is_important: false,
                        is_draft: false,
                        has_attachments: !att_records.is_empty(),
                        size_bytes: payload.body_text.len() as u64,
                        attachments: att_records,
                        tag_ids: Vec::new(),
                    };

                    if let Err(e) = ctx.db.save_messages_batch(&[sent_msg.clone()]) {
                        return to_c_string::<()>(Err(format!(
                            "Email sent via SMTP, but failed to save locally: {}",
                            e
                        )));
                    }

                    to_c_string(Ok(sent_msg))
                }
                Err(err) => to_c_string::<()>(Err(format!("SMTP delivery failed: {}", err))),
            }
        })
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_send_email".to_string())))
}

#[derive(Deserialize)]
struct SaveDraftPayload {
    id: Option<String>,
    account_id: String,
    to: Vec<String>,
    cc: Vec<String>,
    bcc: Vec<String>,
    subject: String,
    body_text: String,
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_save_draft(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        let payload_str = unsafe { parse_c_str(payload_ptr) };
        let payload: SaveDraftPayload = match serde_json::from_str(&payload_str) {
            Ok(p) => p,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid draft payload: {}", e))),
        };

        let acc = match ctx.db.get_account(&payload.account_id) {
            Ok(Some(a)) => a,
            Ok(None) => {
                return to_c_string::<()>(Err(format!("Account {} not found", payload.account_id)))
            }
            Err(e) => return to_c_string::<()>(Err(format!("DB error: {}", e))),
        };

        let drafts_folder_id = match ctx
            .db
            .ensure_account_folder(&acc.id, "drafts", "Drafts", "Drafts")
        {
            Ok(fid) => fid,
            Err(e) => return to_c_string::<()>(Err(format!("Drafts folder error: {}", e))),
        };

        let draft_id = payload
            .id
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("msg_draft_{}", Uuid::new_v4().simple()));
        let single_line: String = payload
            .body_text
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let snippet = if single_line.chars().count() > 100 {
            format!("{}…", single_line.chars().take(100).collect::<String>())
        } else {
            single_line
        };

        let draft_msg = MessageRecord {
            id: draft_id,
            account_id: acc.id,
            folder_id: drafts_folder_id,
            server_uid: 0,
            server_uidl: None,
            sender_name: acc.display_name,
            sender_address: acc.email,
            to_recipients: payload.to,
            cc_recipients: payload.cc,
            bcc_recipients: payload.bcc,
            subject: if payload.subject.trim().is_empty() {
                "(No subject)".to_string()
            } else {
                payload.subject
            },
            snippet,
            body_text: payload.body_text.clone(),
            body_html: None,
            timestamp: chrono::Utc::now().timestamp_millis(),
            is_read: true,
            is_starred: false,
            is_important: false,
            is_draft: true,
            has_attachments: false,
            size_bytes: payload.body_text.len() as u64,
            attachments: Vec::new(),
            tag_ids: Vec::new(),
        };

        match ctx.db.save_messages_batch(&[draft_msg.clone()]) {
            Ok(_) => to_c_string(Ok(draft_msg)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to save draft: {}", e))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_save_draft".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_get_folders(account_id_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        let account_id = unsafe { parse_c_str(account_id_ptr) };
        match ctx.db.get_folders(&account_id) {
            Ok(folders) => to_c_string(Ok(folders)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to get folders: {}", e))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_get_folders".to_string())))
}

#[no_mangle]
pub extern "C" fn celestial_get_mailbox_counts() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        match ctx.db.get_mailbox_counts() {
            Ok(counts) => to_c_string(Ok(counts)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to get mailbox counts: {}", e))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_get_mailbox_counts".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_get_messages_summary(
    folder_id_ptr: *const c_char,
    limit: u32,
    offset: u32,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        let folder_id = unsafe { parse_c_str(folder_id_ptr) };
        match ctx.db.get_messages_summary(&folder_id, limit, offset) {
            Ok(messages) => match ctx.db.enrich_messages(messages) {
                Ok(enriched) => to_c_string(Ok(enriched)),
                Err(e) => to_c_string::<()>(Err(format!("Failed to enrich summaries: {}", e))),
            },
            Err(e) => to_c_string::<()>(Err(format!("Failed to get message summaries: {}", e))),
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_get_messages_summary".to_string()))
    })
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_get_message_detail(
    message_id_ptr: *const c_char,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let message_id = unsafe { parse_c_str(message_id_ptr) };
        match ctx.db.get_message_by_id(&message_id) {
            Ok(Some(msg)) => match ctx.db.enrich_messages(vec![msg]) {
                Ok(mut enriched) => to_c_string(Ok(enriched.pop())),
                Err(e) => to_c_string::<()>(Err(format!("Failed to enrich message: {}", e))),
            },
            Ok(None) => to_c_string::<Option<MessageRecord>>(Ok(None)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to load message detail: {}", e))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_get_message_detail".to_string())))
}

#[no_mangle]
pub extern "C" fn celestial_flush_cst() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        match ctx.db.flush_cst() {
            Ok(()) => to_c_string(Ok(true)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to flush .cst store: {}", e))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_flush_cst".to_string())))
}

#[no_mangle]
pub extern "C" fn celestial_cleanup_temp_files() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let layout = crate::storage::layout::StorageLayout::new(ctx.db.effective_storage_dir());
        let removed = layout.cleanup_temporary_files(3600);
        to_c_string(Ok(serde_json::json!({ "removed_files": removed })))
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_cleanup_temp_files".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_get_messages(
    folder_id_ptr: *const c_char,
    limit: u32,
    offset: u32,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        let folder_id = unsafe { parse_c_str(folder_id_ptr) };
        match ctx.db.get_messages(&folder_id, limit, offset) {
            Ok(messages) => match ctx.db.enrich_messages(messages) {
                Ok(enriched) => to_c_string(Ok(enriched)),
                Err(e) => to_c_string::<()>(Err(format!("Failed to enrich messages: {}", e))),
            },
            Err(e) => to_c_string::<()>(Err(format!("Failed to get messages: {}", e))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_get_messages".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_search_messages(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        let payload_str = unsafe { parse_c_str(payload_ptr) };
        let query: SearchQuery = match serde_json::from_str(&payload_str) {
            Ok(q) => q,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid search query: {}", e))),
        };

        match ctx.db.search_messages_with_operators(&query) {
            Ok(messages) => match ctx.db.enrich_messages(messages) {
                Ok(enriched) => to_c_string(Ok(enriched)),
                Err(e) => to_c_string::<()>(Err(format!("Failed to enrich search results: {}", e))),
            },
            Err(e) => to_c_string::<()>(Err(format!("Search failed: {}", e))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_search_messages".to_string())))
}

enum ImapMessageOp {
    Seen(bool),
    Flagged(bool),
    MoveTo(String),
    Delete,
}

fn spawn_imap_message_op(
    db: Arc<MailDatabase>,
    account_id: String,
    source_mailbox: String,
    uid: u32,
    op: ImapMessageOp,
) {
    if uid == 0 || source_mailbox.trim().is_empty() {
        return;
    }
    let rt = get_runtime();
    rt.spawn(async move {
        let Ok(Some(acc)) = db.get_account(&account_id) else {
            return;
        };
        if acc.incoming_protocol.eq_ignore_ascii_case("pop3") {
            return;
        }
        let Ok(stored_secret) = CredentialVault::get_secret(&acc.id) else {
            return;
        };
        if stored_secret.trim().is_empty() {
            return;
        }
        let Ok((password, use_oauth2)) =
            OAuthTokenManager::resolve_secret(Some(&acc.id), &acc.auth_mode, &stored_secret).await
        else {
            return;
        };
        let incoming_username = acc
            .incoming_username
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&acc.email)
            .to_string();
        let cfg = ImapSessionConfig {
            host: acc.imap_host,
            port: acc.imap_port,
            ssl: acc.imap_ssl,
            username: incoming_username,
            password,
            use_oauth2,
        };
        match op {
            ImapMessageOp::Seen(seen) => {
                let _ = CelestialImapClient::set_flag_seen(&source_mailbox, uid, seen, &cfg).await;
            }
            ImapMessageOp::Flagged(flagged) => {
                let _ = CelestialImapClient::set_flag_flagged(&source_mailbox, uid, flagged, &cfg)
                    .await;
            }
            ImapMessageOp::MoveTo(dest_mailbox) => {
                if !dest_mailbox.trim().is_empty() && dest_mailbox != source_mailbox {
                    let _ = CelestialImapClient::move_message(
                        &source_mailbox,
                        &dest_mailbox,
                        uid,
                        &cfg,
                    )
                    .await;
                }
            }
            ImapMessageOp::Delete => {
                let _ = CelestialImapClient::delete_message_uid(&source_mailbox, uid, &cfg).await;
            }
        }
    });
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_mark_read(
    message_id_ptr: *const c_char,
    is_read: i32,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        let message_id = unsafe { parse_c_str(message_id_ptr) };
        let meta = ctx.db.get_message_sync_meta(&message_id).ok().flatten();
        match ctx.db.set_read(&message_id, is_read != 0) {
            Ok(_) => {
                if let Some((acc_id, _, uid, server_path, _)) = meta {
                    spawn_imap_message_op(
                        ctx.db.clone(),
                        acc_id,
                        server_path,
                        uid,
                        ImapMessageOp::Seen(is_read != 0),
                    );
                }
                to_c_string(Ok(true))
            }
            Err(e) => to_c_string::<()>(Err(e.to_string())),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_mark_read".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_set_starred(
    message_id_ptr: *const c_char,
    is_starred: i32,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        let message_id = unsafe { parse_c_str(message_id_ptr) };
        let meta = ctx.db.get_message_sync_meta(&message_id).ok().flatten();
        match ctx.db.set_starred(&message_id, is_starred != 0) {
            Ok(_) => {
                if let Some((acc_id, _, uid, server_path, _)) = meta {
                    spawn_imap_message_op(
                        ctx.db.clone(),
                        acc_id,
                        server_path,
                        uid,
                        ImapMessageOp::Flagged(is_starred != 0),
                    );
                }
                to_c_string(Ok(true))
            }
            Err(e) => to_c_string::<()>(Err(e.to_string())),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_set_starred".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_set_important(
    message_id_ptr: *const c_char,
    is_important: i32,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        let message_id = unsafe { parse_c_str(message_id_ptr) };
        match ctx.db.set_important(&message_id, is_important != 0) {
            Ok(_) => to_c_string(Ok(true)),
            Err(e) => to_c_string::<()>(Err(e.to_string())),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_set_important".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_move_message(
    message_id_ptr: *const c_char,
    target_folder_ptr: *const c_char,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        let message_id = unsafe { parse_c_str(message_id_ptr) };
        let target_folder = unsafe { parse_c_str(target_folder_ptr) };
        let meta = ctx.db.get_message_sync_meta(&message_id).ok().flatten();
        match ctx.db.move_message(&message_id, &target_folder) {
            Ok(resolved_folder) => {
                if let Some((acc_id, _, uid, src_path, _)) = meta {
                    if let Ok(folders) = ctx.db.get_folders(&acc_id) {
                        if let Some(dest) = folders.into_iter().find(|f| f.id == resolved_folder) {
                            spawn_imap_message_op(
                                ctx.db.clone(),
                                acc_id,
                                src_path,
                                uid,
                                ImapMessageOp::MoveTo(dest.server_path),
                            );
                        }
                    }
                }
                to_c_string(Ok(resolved_folder))
            }
            Err(e) => to_c_string::<()>(Err(e.to_string())),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_move_message".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_delete_message(message_id_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        let message_id = unsafe { parse_c_str(message_id_ptr) };
        let meta = ctx.db.get_message_sync_meta(&message_id).ok().flatten();
        match ctx.db.delete_message(&message_id) {
            Ok(_) => {
                if let Some((acc_id, _, uid, src_path, _)) = meta {
                    spawn_imap_message_op(
                        ctx.db.clone(),
                        acc_id,
                        src_path,
                        uid,
                        ImapMessageOp::Delete,
                    );
                }
                to_c_string(Ok(true))
            }
            Err(e) => to_c_string::<()>(Err(e.to_string())),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_delete_message".to_string())))
}

#[derive(Deserialize)]
struct UpdateAccountPayload {
    id: String,
    display_name: Option<String>,
    password: Option<String>,
    provider_type: Option<String>,
    incoming_protocol: Option<String>,
    auth_mode: Option<String>,
    imap_host: Option<String>,
    imap_port: Option<u16>,
    imap_ssl: Option<bool>,
    smtp_host: Option<String>,
    smtp_port: Option<u16>,
    smtp_ssl: Option<bool>,
    is_active: Option<bool>,
    incoming_username: Option<String>,
    incoming_security: Option<String>,
    smtp_username: Option<String>,
    smtp_security: Option<String>,
    smtp_auth_mode: Option<String>,
    smtp_password: Option<String>,
    leave_on_server: Option<bool>,
    oauth2: Option<Option<OAuth2Config>>,
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_update_account(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        let payload_str = unsafe { parse_c_str(payload_ptr) };
        let payload: UpdateAccountPayload = match serde_json::from_str(&payload_str) {
            Ok(p) => p,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid update payload: {}", e))),
        };

        let incoming_security = payload.incoming_security.or_else(|| {
            payload.imap_ssl.map(|ssl| {
                if ssl {
                    "ssl_tls".to_string()
                } else {
                    "starttls".to_string()
                }
            })
        });
        let smtp_security = payload.smtp_security.or_else(|| {
            payload.smtp_ssl.map(|ssl| {
                if ssl {
                    "ssl_tls".to_string()
                } else {
                    "starttls".to_string()
                }
            })
        });

        let req = UpdateAccountRequest {
            id: payload.id,
            display_name: payload.display_name,
            provider_name: payload.provider_type,
            incoming_protocol: payload.incoming_protocol,
            incoming_host: payload.imap_host,
            incoming_port: payload.imap_port,
            incoming_security,
            incoming_auth_method: payload.auth_mode,
            incoming_username: payload.incoming_username,
            incoming_password: payload.password,
            leave_on_server: payload.leave_on_server,
            smtp_host: payload.smtp_host,
            smtp_port: payload.smtp_port,
            smtp_security,
            smtp_auth_method: payload.smtp_auth_mode,
            smtp_username: payload.smtp_username,
            smtp_password: payload.smtp_password,
            oauth2: payload.oauth2,
            is_active: payload.is_active,
        };

        match AccountManager::update_account(&ctx.db, req) {
            Ok(updated) => to_c_string(Ok(updated)),
            Err(e) => to_c_string::<()>(Err(e)),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_update_account".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_update_account_v2(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let payload_str = unsafe { parse_c_str(payload_ptr) };
        let req: UpdateAccountRequest = match serde_json::from_str(&payload_str) {
            Ok(r) => r,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid update payload: {e}"))),
        };
        match AccountManager::update_account(&ctx.db, req) {
            Ok(updated) => to_c_string(Ok(updated)),
            Err(e) => to_c_string::<()>(Err(e)),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_update_account_v2".to_string())))
}

// ---------------------------------------------------------------------------
// Tags FFI
// ---------------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn celestial_get_tags() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        match ctx.db.get_tags() {
            Ok(tags) => to_c_string(Ok(tags)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to load tags: {}", e))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_get_tags".to_string())))
}

#[derive(Deserialize)]
struct SaveTagPayload {
    id: Option<String>,
    name: String,
    color: String,
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_save_tag(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        let payload_str = unsafe { parse_c_str(payload_ptr) };
        let payload: SaveTagPayload = match serde_json::from_str(&payload_str) {
            Ok(p) => p,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid tag payload: {}", e))),
        };

        let tag = TagRecord {
            id: payload
                .id
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("tag_{}", Uuid::new_v4().simple())),
            name: payload.name,
            color: payload.color,
            is_system: false,
        };

        match ctx.db.save_tag(&tag) {
            Ok(_) => to_c_string(Ok(tag)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to save tag: {}", e))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_save_tag".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_toggle_message_tag(
    msg_id_ptr: *const c_char,
    tag_id_ptr: *const c_char,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        let msg_id = unsafe { parse_c_str(msg_id_ptr) };
        let tag_id = unsafe { parse_c_str(tag_id_ptr) };

        match ctx.db.toggle_message_tag(&msg_id, &tag_id) {
            Ok(attached) => to_c_string(Ok(attached)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to toggle tag: {}", e))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_toggle_message_tag".to_string())))
}

// ---------------------------------------------------------------------------
// Settings FFI
// ---------------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn celestial_get_settings() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        match ctx.db.get_all_settings() {
            Ok(settings) => to_c_string(Ok(settings)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to get settings: {}", e))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_get_settings".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_set_setting(
    key_ptr: *const c_char,
    val_ptr: *const c_char,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        let key = unsafe { parse_c_str(key_ptr) };
        let val = unsafe { parse_c_str(val_ptr) };

        match ctx.db.set_setting(&key, &val) {
            Ok(_) => to_c_string(Ok(true)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to set setting: {}", e))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_set_setting".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_set_oauth_client_secret(
    key_ptr: *const c_char,
    secret_ptr: *const c_char,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let key = unsafe { parse_c_str(key_ptr) };
        if !key.starts_with("oauth_client_secret.") {
            return to_c_string::<()>(Err("Invalid OAuth client secret key namespace".to_string()));
        }
        let secret = unsafe { parse_c_str(secret_ptr) };
        if secret.trim().is_empty() {
            let _ = CredentialVault::delete_secret(&key);
            return to_c_string(Ok(true));
        }
        match CredentialVault::store_secret(&key, secret.trim()) {
            Ok(_) => to_c_string(Ok(true)),
            Err(e) => to_c_string::<()>(Err(e)),
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_set_oauth_client_secret".to_string()))
    })
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_get_oauth_client_secret(key_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let key = unsafe { parse_c_str(key_ptr) };
        if !key.starts_with("oauth_client_secret.") {
            return to_c_string::<()>(Err("Invalid OAuth client secret key namespace".to_string()));
        }
        match CredentialVault::get_secret_opt(&key) {
            Ok(secret) => to_c_string(Ok(secret)),
            Err(e) => to_c_string::<()>(Err(e)),
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_get_oauth_client_secret".to_string()))
    })
}

// ---------------------------------------------------------------------------
// Tasks FFI
// ---------------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn celestial_get_tasks() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        match ctx.db.get_tasks() {
            Ok(tasks) => to_c_string(Ok(tasks)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to get tasks: {}", e))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_get_tasks".to_string())))
}

#[derive(Deserialize)]
struct SaveTaskPayload {
    id: Option<String>,
    list_name: String,
    title: String,
    notes: String,
    due_date: Option<i64>,
    priority: String,
    reminder: String,
    is_completed: bool,
    subtasks_json: String,
    created_at: Option<i64>,
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_save_task(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        let payload_str = unsafe { parse_c_str(payload_ptr) };
        let payload: SaveTaskPayload = match serde_json::from_str(&payload_str) {
            Ok(p) => p,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid task payload: {}", e))),
        };

        let now = chrono::Utc::now().timestamp_millis();
        let record = TaskRecord {
            id: payload
                .id
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("tsk_{}", Uuid::new_v4().simple())),
            list_name: payload.list_name,
            title: payload.title,
            notes: payload.notes,
            due_date: payload.due_date,
            priority: payload.priority,
            reminder: payload.reminder,
            is_completed: payload.is_completed,
            subtasks_json: payload.subtasks_json,
            created_at: payload.created_at.unwrap_or(now),
            updated_at: now,
        };

        match ctx.db.save_task(&record) {
            Ok(_) => to_c_string(Ok(record)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to save task: {}", e))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_save_task".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_delete_task(id_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        let id = unsafe { parse_c_str(id_ptr) };
        match ctx.db.delete_task(&id) {
            Ok(_) => to_c_string(Ok(true)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to delete task: {}", e))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_delete_task".to_string())))
}

// ---------------------------------------------------------------------------
// Local Contacts FFI
// ---------------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn celestial_get_contacts() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        match ctx.db.get_contacts() {
            Ok(contacts) => to_c_string(Ok(contacts)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to load contacts: {}", e))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_get_contacts".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_save_contact(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        let payload_str = unsafe { parse_c_str(payload_ptr) };
        let contact: crate::storage::db::ImportedContactRecord =
            match serde_json::from_str(&payload_str) {
                Ok(c) => c,
                Err(e) => return to_c_string::<()>(Err(format!("Invalid contact payload: {}", e))),
            };

        match ctx.db.save_contact(&contact) {
            Ok(()) => to_c_string(Ok(contact)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to save contact: {}", e))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_save_contact".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_delete_contact(id_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        let id = unsafe { parse_c_str(id_ptr) };
        match ctx.db.delete_contact(&id) {
            Ok(()) => to_c_string(Ok(true)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to delete contact: {}", e))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_delete_contact".to_string())))
}

// ---------------------------------------------------------------------------
// Dynamic Calendar & Events FFI
// ---------------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn celestial_get_calendars() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        match ctx.db.get_calendars() {
            Ok(cals) => to_c_string(Ok(cals)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to get calendars: {}", e))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_get_calendars".to_string())))
}

#[derive(Deserialize)]
struct SaveCalendarPayload {
    id: String,
    account_id: Option<String>,
    name: String,
    color: String,
    is_visible: bool,
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_save_calendar(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        let payload_str = unsafe { parse_c_str(payload_ptr) };
        let payload: SaveCalendarPayload = match serde_json::from_str(&payload_str) {
            Ok(p) => p,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid calendar payload: {}", e))),
        };

        let record = CalendarRecord {
            id: payload.id,
            account_id: payload.account_id,
            name: payload.name,
            color: payload.color,
            is_visible: payload.is_visible,
        };

        match ctx.db.save_calendar(&record) {
            Ok(_) => to_c_string(Ok(record)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to save calendar: {}", e))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_save_calendar".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_delete_calendar(id_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        let id = unsafe { parse_c_str(id_ptr) };
        match ctx.db.delete_calendar(&id) {
            Ok(_) => to_c_string(Ok(true)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to delete calendar: {}", e))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_delete_calendar".to_string())))
}

#[no_mangle]
pub extern "C" fn celestial_get_events(start_ts: i64, end_ts: i64) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        match ctx.db.get_events(start_ts, end_ts) {
            Ok(events) => to_c_string(Ok(events)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to get events: {}", e))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_get_events".to_string())))
}

#[derive(Deserialize)]
struct SaveEventPayload {
    id: String,
    calendar_id: String,
    title: String,
    description: Option<String>,
    location: Option<String>,
    start_time: i64,
    end_time: i64,
    is_all_day: bool,
    color: String,
    recurrence_rule: Option<String>,
    reminders: Option<String>,
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_save_event(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        let payload_str = unsafe { parse_c_str(payload_ptr) };
        let payload: SaveEventPayload = match serde_json::from_str(&payload_str) {
            Ok(p) => p,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid event payload: {}", e))),
        };

        let now = chrono::Utc::now().timestamp_millis();
        let record = CalendarEventRecord {
            id: payload.id,
            calendar_id: payload.calendar_id,
            title: payload.title,
            description: payload.description.unwrap_or_default(),
            location: payload.location.unwrap_or_default(),
            start_time: payload.start_time,
            end_time: payload.end_time,
            is_all_day: payload.is_all_day,
            color: payload.color,
            recurrence_rule: payload.recurrence_rule,
            reminders: payload.reminders,
            created_at: now,
            updated_at: now,
        };

        match ctx.db.save_event(&record) {
            Ok(_) => to_c_string(Ok(record)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to save event: {}", e))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_save_event".to_string())))
}

#[derive(Deserialize)]
struct TestSavedAccountPayload {
    account_id: String,
    imap_host: Option<String>,
    imap_port: Option<u16>,
    imap_ssl: Option<bool>,
    smtp_host: Option<String>,
    smtp_port: Option<u16>,
    smtp_ssl: Option<bool>,
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_test_saved_account(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        let payload_str = unsafe { parse_c_str(payload_ptr) };
        let payload: TestSavedAccountPayload = match serde_json::from_str(&payload_str) {
            Ok(p) => p,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid saved test payload: {}", e))),
        };

        let acc = match ctx.db.get_account(&payload.account_id) {
            Ok(Some(a)) => a,
            Ok(None) => {
                return to_c_string::<()>(Err(format!("Account {} not found", payload.account_id)))
            }
            Err(e) => return to_c_string::<()>(Err(format!("DB error: {}", e))),
        };

        let mut cfg = account_persistence::from_record(&acc);
        if let Some(h) = payload.imap_host.filter(|s| !s.trim().is_empty()) {
            cfg.incoming.hostname = h;
        }
        if let Some(p) = payload.imap_port {
            cfg.incoming.port = p;
        }
        if let Some(ssl) = payload.imap_ssl {
            cfg.incoming.security = SocketSecurity::from_lossy(
                if ssl {
                    "ssl_tls"
                } else if crate::protocols::is_loopback_test_endpoint(
                    &cfg.incoming.hostname,
                    cfg.incoming.port,
                ) {
                    "none"
                } else {
                    "starttls"
                },
                ssl,
                cfg.incoming.port,
                false,
            );
        }
        if let Some(h) = payload.smtp_host.filter(|s| !s.trim().is_empty()) {
            cfg.outgoing.hostname = h;
        }
        if let Some(p) = payload.smtp_port {
            cfg.outgoing.port = p;
        }
        if let Some(ssl) = payload.smtp_ssl {
            cfg.outgoing.security = SocketSecurity::from_lossy(
                if ssl {
                    "ssl_tls"
                } else if crate::protocols::is_loopback_test_endpoint(
                    &cfg.outgoing.hostname,
                    cfg.outgoing.port,
                ) {
                    "none"
                } else {
                    "starttls"
                },
                ssl,
                cfg.outgoing.port,
                true,
            );
        }

        let in_secret = if cfg.incoming.auth_method == AuthMethod::None {
            String::new()
        } else {
            match load_incoming_secret(&acc.id) {
                Ok(Some(s)) if !s.trim().is_empty() => s,
                Ok(_) => {
                    return to_c_string::<()>(Err(if acc.auth_mode.eq_ignore_ascii_case("oauth2") {
                        "OAuth 2.0 credentials are missing. Update token in Settings > Accounts."
                            .to_string()
                    } else {
                        "Password or App Password is missing in Windows Credential Manager."
                            .to_string()
                    }))
                }
                Err(e) => {
                    return to_c_string::<()>(Err(format!(
                        "Unable to read credentials from vault: {}",
                        e
                    )))
                }
            }
        };
        let out_secret = if cfg.outgoing.auth_method == AuthMethod::None {
            String::new()
        } else {
            load_outgoing_secret(&acc.id)
                .ok()
                .flatten()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| in_secret.clone())
        };

        let rt = get_runtime();
        rt.block_on(async {
            let report = ConnectionValidator::validate_both(
                &cfg.incoming,
                &in_secret,
                &cfg.outgoing,
                &out_secret,
                Some(&acc.id),
            )
            .await;
            if report.overall_ok {
                to_c_string(Ok(report.summary))
            } else {
                to_c_string::<()>(Err(report.summary))
            }
        })
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_test_saved_account".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_test_saved_account_detailed(
    payload_ptr: *const c_char,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        let payload_str = unsafe { parse_c_str(payload_ptr) };
        let payload: TestSavedAccountPayload = match serde_json::from_str(&payload_str) {
            Ok(p) => p,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid saved test payload: {}", e))),
        };

        let acc = match ctx.db.get_account(&payload.account_id) {
            Ok(Some(a)) => a,
            Ok(None) => {
                return to_c_string::<()>(Err(format!("Account {} not found", payload.account_id)))
            }
            Err(e) => return to_c_string::<()>(Err(format!("DB error: {}", e))),
        };

        let mut cfg = account_persistence::from_record(&acc);
        if let Some(h) = payload.imap_host.filter(|s| !s.trim().is_empty()) {
            cfg.incoming.hostname = h;
        }
        if let Some(p) = payload.imap_port {
            cfg.incoming.port = p;
        }
        if let Some(ssl) = payload.imap_ssl {
            cfg.incoming.security = SocketSecurity::from_lossy(
                if ssl {
                    "ssl_tls"
                } else if crate::protocols::is_loopback_test_endpoint(
                    &cfg.incoming.hostname,
                    cfg.incoming.port,
                ) {
                    "none"
                } else {
                    "starttls"
                },
                ssl,
                cfg.incoming.port,
                false,
            );
        }
        if let Some(h) = payload.smtp_host.filter(|s| !s.trim().is_empty()) {
            cfg.outgoing.hostname = h;
        }
        if let Some(p) = payload.smtp_port {
            cfg.outgoing.port = p;
        }
        if let Some(ssl) = payload.smtp_ssl {
            cfg.outgoing.security = SocketSecurity::from_lossy(
                if ssl {
                    "ssl_tls"
                } else if crate::protocols::is_loopback_test_endpoint(
                    &cfg.outgoing.hostname,
                    cfg.outgoing.port,
                ) {
                    "none"
                } else {
                    "starttls"
                },
                ssl,
                cfg.outgoing.port,
                true,
            );
        }
        let in_secret = if cfg.incoming.auth_method == AuthMethod::None {
            String::new()
        } else {
            load_incoming_secret(&acc.id)
                .ok()
                .flatten()
                .unwrap_or_default()
        };
        let out_secret = if cfg.outgoing.auth_method == AuthMethod::None {
            String::new()
        } else {
            load_outgoing_secret(&acc.id)
                .ok()
                .flatten()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| in_secret.clone())
        };
        let rt = get_runtime();
        rt.block_on(async {
            let report = ConnectionValidator::validate_both(
                &cfg.incoming,
                &in_secret,
                &cfg.outgoing,
                &out_secret,
                Some(&acc.id),
            )
            .await;
            to_c_string(Ok(report))
        })
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err(
            "Panic in celestial_test_saved_account_detailed".to_string()
        ))
    })
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_recover_cst_store(path_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let raw = unsafe { parse_c_str(path_ptr) };
        let target = if raw.trim().is_empty() {
            ctx.db.active_cst_path().unwrap_or_else(|| {
                ctx.db
                    .effective_storage_dir()
                    .join("Data")
                    .join("celestial_mail.cst")
            })
        } else {
            PathBuf::from(raw.trim())
        };
        let master_key =
            match crate::storage::cst_format::get_or_create_cst_master_key_for_store(&target) {
                Ok(k) => k,
                Err(e) => return to_c_string::<()>(Err(e)),
            };
        match crate::storage::cst_format::recover_cst_from_backup(&target, &master_key) {
            Ok(quarantined) => {
                let _ = ctx.db.switch_active_cst_store(
                    None,
                    &target,
                    master_key,
                    crate::storage::cst_format::CST_MASTER_KEY_VAULT_ID,
                    false,
                );
                to_c_string(Ok(serde_json::json!({
                    "recovered_path": target.to_string_lossy(),
                    "quarantined_corrupt_path": quarantined.to_string_lossy(),
                })))
            }
            Err(e) => to_c_string::<()>(Err(e)),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_recover_cst_store".to_string())))
}

#[no_mangle]
pub extern "C" fn celestial_list_cst_backups() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let paths: Vec<String> =
            crate::storage::cst_format::list_cst_backups(&ctx.db.effective_storage_dir())
                .into_iter()
                .map(|p| p.to_string_lossy().to_string())
                .collect();
        to_c_string(Ok(paths))
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_list_cst_backups".to_string())))
}

#[no_mangle]
pub extern "C" fn celestial_inspect_storage_layout() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let report = crate::storage::layout::inventory_storage(&ctx.db);
        to_c_string(Ok(report))
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_inspect_storage_layout".to_string()))
    })
}

#[derive(Deserialize)]
struct MigrateLayoutPayload {
    #[serde(default = "default_true_flag")]
    dry_run: bool,
}

fn default_true_flag() -> bool {
    true
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_migrate_storage_layout(
    payload_ptr: *const c_char,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let raw = unsafe { parse_c_str(payload_ptr) };
        let dry_run = if raw.trim().is_empty() {
            true
        } else {
            serde_json::from_str::<MigrateLayoutPayload>(&raw)
                .map(|p| p.dry_run)
                .unwrap_or(true)
        };
        match crate::storage::layout::migrate_storage_layout(&ctx.db, dry_run) {
            Ok(report) => to_c_string(Ok(report)),
            Err(e) => to_c_string::<()>(Err(e)),
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_migrate_storage_layout".to_string()))
    })
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_get_sync_performance_config(
    account_id_ptr: *const c_char,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let account_id = unsafe { parse_c_str(account_id_ptr) };
        let global =
            crate::synchronization::performance::SyncPerformanceStore::load_global(&ctx.db);
        if account_id.trim().is_empty() {
            to_c_string(Ok(serde_json::json!({
                "scope": "global",
                "has_override": false,
                "config": global,
            })))
        } else {
            let override_cfg =
                crate::synchronization::performance::SyncPerformanceStore::load_account_override(
                    &ctx.db,
                    account_id.trim(),
                );
            let has_override = override_cfg.is_some();
            let effective = override_cfg.unwrap_or(global);
            to_c_string(Ok(serde_json::json!({
                "scope": account_id.trim(),
                "has_override": has_override,
                "config": effective,
            })))
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err(
            "Panic in celestial_get_sync_performance_config".to_string()
        ))
    })
}

#[derive(Deserialize)]
struct SetSyncPerfPayload {
    account_id: Option<String>,
    config: Option<crate::synchronization::performance::SyncPerformanceConfig>,
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_set_sync_performance_config(
    payload_ptr: *const c_char,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let raw = unsafe { parse_c_str(payload_ptr) };
        let req: SetSyncPerfPayload = match serde_json::from_str(&raw) {
            Ok(v) => v,
            Err(e) => {
                return to_c_string::<()>(Err(format!(
                    "Invalid sync performance config payload: {e}"
                )))
            }
        };
        if let Some(acc_id) = req
            .account_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            match crate::synchronization::performance::SyncPerformanceStore::save_account_override(
                &ctx.db, acc_id, req.config,
            ) {
                Ok(saved) => {
                    let has_override = saved.is_some();
                    let effective = saved.unwrap_or_else(|| {
                        crate::synchronization::performance::SyncPerformanceStore::load_global(
                            &ctx.db,
                        )
                    });
                    to_c_string(Ok(serde_json::json!({
                        "scope": acc_id,
                        "has_override": has_override,
                        "config": effective,
                    })))
                }
                Err(e) => to_c_string::<()>(Err(e)),
            }
        } else {
            let Some(cfg) = req.config else {
                return to_c_string::<()>(Err(
                    "Global sync performance config cannot be null.".to_string()
                ));
            };
            match crate::synchronization::performance::SyncPerformanceStore::save_global(
                &ctx.db, cfg,
            ) {
                Ok(saved) => to_c_string(Ok(serde_json::json!({
                    "scope": "global",
                    "has_override": false,
                    "config": saved,
                }))),
                Err(e) => to_c_string::<()>(Err(e)),
            }
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err(
            "Panic in celestial_set_sync_performance_config".to_string()
        ))
    })
}

#[no_mangle]
pub extern "C" fn celestial_get_cleanup_policy() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        to_c_string(Ok(ctx.db.get_cleanup_policy()))
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_get_cleanup_policy".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_set_cleanup_policy(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let raw = unsafe { parse_c_str(payload_ptr) };
        let policy: crate::storage::db::CleanupPolicy = match serde_json::from_str(&raw) {
            Ok(p) => p,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid cleanup policy: {e}"))),
        };
        match ctx.db.set_cleanup_policy(policy) {
            Ok(saved) => to_c_string(Ok(saved)),
            Err(e) => to_c_string::<()>(Err(e)),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_set_cleanup_policy".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_preview_cleanup_policy(
    payload_ptr: *const c_char,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let raw = unsafe { parse_c_str(payload_ptr) };
        let policy: crate::storage::db::CleanupPolicy = if raw.trim().is_empty() {
            ctx.db.get_cleanup_policy()
        } else {
            match serde_json::from_str(&raw) {
                Ok(p) => p,
                Err(e) => return to_c_string::<()>(Err(format!("Invalid cleanup policy: {e}"))),
            }
        };
        match ctx.db.preview_cleanup_policy(&policy) {
            Ok(preview) => to_c_string(Ok(preview)),
            Err(e) => to_c_string::<()>(Err(format!("Cleanup preview failed: {e}"))),
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_preview_cleanup_policy".to_string()))
    })
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_run_cleanup_policy(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        if ctx.sync_engine.has_active_sync() {
            return to_c_string::<()>(Err(
                "Cannot run email cleanup while synchronization is active. Wait for sync to finish or pause it first.".to_string(),
            ));
        }
        let raw = unsafe { parse_c_str(payload_ptr) };
        let policy: crate::storage::db::CleanupPolicy = if raw.trim().is_empty() {
            ctx.db.get_cleanup_policy()
        } else {
            match serde_json::from_str(&raw) {
                Ok(p) => p,
                Err(e) => return to_c_string::<()>(Err(format!("Invalid cleanup policy: {e}"))),
            }
        };
        match ctx.db.execute_cleanup_policy(&policy) {
            Ok(res) => to_c_string(Ok(res)),
            Err(e) => to_c_string::<()>(Err(format!("Cleanup failed: {e}"))),
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_run_cleanup_policy".to_string()))
    })
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_delete_event(id_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        let id = unsafe { parse_c_str(id_ptr) };
        match ctx.db.delete_event(&id) {
            Ok(_) => to_c_string(Ok(true)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to delete event: {}", e))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_delete_event".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_fetch_message_body(
    message_id_ptr: *const c_char,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        let message_id = unsafe { parse_c_str(message_id_ptr) };
        if message_id.trim().is_empty() {
            return to_c_string::<()>(Err("message_id is required".to_string()));
        }

        let rt = get_runtime();
        let res = rt.block_on(ctx.sync_engine.fetch_message_body(&message_id));
        match res {
            Ok(msg) => to_c_string(Ok(msg)),
            Err(e) => to_c_string::<()>(Err(e)),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_fetch_message_body".to_string())))
}

#[no_mangle]
pub extern "C" fn celestial_start_idle_watchers() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        let rt = get_runtime();
        SyncEngine::start_idle_watchers(ctx.sync_engine.clone(), rt.handle());
        to_c_string(Ok(true))
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_start_idle_watchers".to_string()))
    })
}

#[no_mangle]
pub extern "C" fn celestial_poll_idle_updates() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };

        let updated = ctx.sync_engine.poll_idle_updates();
        to_c_string(Ok(updated))
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_poll_idle_updates".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_import_folder(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let payload_str = unsafe { parse_c_str(payload_ptr) };
        let folder: FolderRecord = match serde_json::from_str(&payload_str) {
            Ok(f) => f,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid folder payload: {}", e))),
        };
        match ctx.db.insert_folder(&folder) {
            Ok(_) => to_c_string(Ok(true)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to import folder: {}", e))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_import_folder".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_import_messages_batch(
    payload_ptr: *const c_char,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let payload_str = unsafe { parse_c_str(payload_ptr) };
        let messages: Vec<MessageRecord> = match serde_json::from_str(&payload_str) {
            Ok(m) => m,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid messages payload: {}", e))),
        };
        match ctx.db.save_messages_batch(&messages) {
            Ok((ins, upd)) => to_c_string(Ok(ins + upd)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to import messages: {}", e))),
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_import_messages_batch".to_string()))
    })
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_import_contacts_batch(
    payload_ptr: *const c_char,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let payload_str = unsafe { parse_c_str(payload_ptr) };
        let contacts: Vec<crate::storage::db::ImportedContactRecord> =
            match serde_json::from_str(&payload_str) {
                Ok(c) => c,
                Err(e) => {
                    return to_c_string::<()>(Err(format!("Invalid contacts payload: {}", e)))
                }
            };
        match ctx.db.save_contacts_batch(&contacts) {
            Ok(saved) => to_c_string(Ok(saved)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to import contacts: {}", e))),
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_import_contacts_batch".to_string()))
    })
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_get_account_token(account_id_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let account_id = unsafe { parse_c_str(account_id_ptr) };
        let acc = match ctx.db.get_account(&account_id) {
            Ok(Some(a)) => a,
            Ok(None) => return to_c_string::<()>(Err(format!("Account {} not found", account_id))),
            Err(e) => return to_c_string::<()>(Err(e.to_string())),
        };
        let stored_secret = match CredentialVault::get_secret(&account_id) {
            Ok(s) if !s.trim().is_empty() => s,
            _ => return to_c_string::<()>(Err(format!("Missing credentials for {}", acc.email))),
        };
        let rt = get_runtime();
        let resolved = rt.block_on(
            crate::authentication::oauth::OAuthTokenManager::resolve_secret(
                Some(&account_id),
                &acc.auth_mode,
                &stored_secret,
            ),
        );
        match resolved {
            Ok((secret, _)) => to_c_string(Ok(secret)),
            Err(e) => to_c_string::<()>(Err(e)),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_get_account_token".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_create_folder(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let raw = unsafe { parse_c_str(payload_ptr) };
        #[derive(Deserialize)]
        struct Req {
            account_id: String,
            name: String,
            #[serde(default)]
            parent_id: Option<String>,
        }
        let req: Req = match serde_json::from_str(&raw) {
            Ok(r) => r,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid create_folder payload: {e}"))),
        };
        let is_local_only = match ctx.db.get_account(&req.account_id) {
            Ok(Some(acc)) => {
                acc.incoming_protocol.eq_ignore_ascii_case("pop3")
                    || acc.provider_type.eq_ignore_ascii_case("local_archive")
            }
            _ => true,
        };
        match ctx.db.create_folder(
            &req.account_id,
            &req.name,
            req.parent_id.as_deref(),
            is_local_only,
        ) {
            Ok(folder) => to_c_string(Ok(folder)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to create folder: {e}"))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_create_folder".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_rename_folder(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let raw = unsafe { parse_c_str(payload_ptr) };
        #[derive(Deserialize)]
        struct Req {
            folder_id: String,
            new_name: String,
        }
        let req: Req = match serde_json::from_str(&raw) {
            Ok(r) => r,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid rename_folder payload: {e}"))),
        };
        match ctx.db.rename_folder(&req.folder_id, &req.new_name) {
            Ok(_) => to_c_string(Ok(true)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to rename folder: {e}"))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_rename_folder".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_delete_folder(folder_id_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let folder_id = unsafe { parse_c_str(folder_id_ptr) };
        match ctx.db.delete_folder(&folder_id) {
            Ok(_) => to_c_string(Ok(true)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to delete folder: {e}"))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_delete_folder".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_move_folder(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let raw = unsafe { parse_c_str(payload_ptr) };
        #[derive(Deserialize)]
        struct Req {
            folder_id: String,
            #[serde(default)]
            new_parent_id: Option<String>,
        }
        let req: Req = match serde_json::from_str(&raw) {
            Ok(r) => r,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid move_folder payload: {e}"))),
        };
        match ctx
            .db
            .move_folder(&req.folder_id, req.new_parent_id.as_deref())
        {
            Ok(_) => to_c_string(Ok(true)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to move folder: {e}"))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_move_folder".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_set_folder_favorite(
    folder_id_ptr: *const c_char,
    is_favorite: i32,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let folder_id = unsafe { parse_c_str(folder_id_ptr) };
        match ctx.db.set_folder_favorite(&folder_id, is_favorite != 0) {
            Ok(_) => to_c_string(Ok(true)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to update favorite: {e}"))),
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_set_folder_favorite".to_string()))
    })
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_copy_message(
    message_id_ptr: *const c_char,
    target_folder_id_ptr: *const c_char,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let message_id = unsafe { parse_c_str(message_id_ptr) };
        let target_folder_id = unsafe { parse_c_str(target_folder_id_ptr) };
        match ctx.db.copy_message(&message_id, &target_folder_id) {
            Ok(new_id) => to_c_string(Ok(new_id)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to copy message: {e}"))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_copy_message".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_move_messages_batch(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let raw = unsafe { parse_c_str(payload_ptr) };
        #[derive(Deserialize)]
        struct Req {
            message_ids: Vec<String>,
            target_folder_id: String,
        }
        let req: Req = match serde_json::from_str(&raw) {
            Ok(r) => r,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid batch move payload: {e}"))),
        };
        match ctx
            .db
            .move_messages_batch(&req.message_ids, &req.target_folder_id)
        {
            Ok(count) => to_c_string(Ok(count)),
            Err(e) => to_c_string::<()>(Err(format!("Batch move failed: {e}"))),
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_move_messages_batch".to_string()))
    })
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_copy_messages_batch(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let raw = unsafe { parse_c_str(payload_ptr) };
        #[derive(Deserialize)]
        struct Req {
            message_ids: Vec<String>,
            target_folder_id: String,
        }
        let req: Req = match serde_json::from_str(&raw) {
            Ok(r) => r,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid batch copy payload: {e}"))),
        };
        match ctx
            .db
            .copy_messages_batch(&req.message_ids, &req.target_folder_id)
        {
            Ok(count) => to_c_string(Ok(count)),
            Err(e) => to_c_string::<()>(Err(format!("Batch copy failed: {e}"))),
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_copy_messages_batch".to_string()))
    })
}

#[no_mangle]
pub extern "C" fn celestial_get_rules() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        match ctx.db.get_mail_rules() {
            Ok(rules) => to_c_string(Ok(rules)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to load rules: {e}"))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_get_rules".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_save_rule(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let raw = unsafe { parse_c_str(payload_ptr) };
        let rule: crate::storage::rules::MailRuleRecord = match serde_json::from_str(&raw) {
            Ok(r) => r,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid rule payload: {e}"))),
        };
        if let Err(err) = crate::storage::rules::validate_rule(&rule) {
            return to_c_string::<()>(Err(err));
        }
        match ctx.db.save_mail_rule(&rule) {
            Ok(_) => to_c_string(Ok(true)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to save rule: {e}"))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_save_rule".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_delete_rule(rule_id_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let rule_id = unsafe { parse_c_str(rule_id_ptr) };
        match ctx.db.delete_mail_rule(&rule_id) {
            Ok(_) => to_c_string(Ok(true)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to delete rule: {e}"))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_delete_rule".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_reorder_rules(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let raw = unsafe { parse_c_str(payload_ptr) };
        let ids: Vec<String> = match serde_json::from_str(&raw) {
            Ok(v) => v,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid reorder payload: {e}"))),
        };
        match ctx.db.reorder_mail_rules(&ids) {
            Ok(_) => to_c_string(Ok(true)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to reorder rules: {e}"))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_reorder_rules".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_apply_rules(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let raw = unsafe { parse_c_str(payload_ptr) };
        #[derive(Deserialize)]
        struct Req {
            scope: String, // "selected" | "folder" | "all"
            #[serde(default)]
            folder_id: Option<String>,
            #[serde(default)]
            account_id: Option<String>,
            #[serde(default)]
            message_ids: Vec<String>,
        }
        let req: Req = match serde_json::from_str(&raw) {
            Ok(r) => r,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid apply_rules payload: {e}"))),
        };
        let messages = match ctx.db.get_messages_for_rules_scope(
            &req.scope,
            req.folder_id.as_deref(),
            req.account_id.as_deref(),
            &req.message_ids,
        ) {
            Ok(m) => m,
            Err(e) => return to_c_string::<()>(Err(format!("Failed to load messages: {e}"))),
        };
        match crate::storage::rules::apply_rules_to_messages(&ctx.db, &messages, false) {
            Ok(res) => to_c_string(Ok(res)),
            Err(e) => to_c_string::<()>(Err(format!("Failed to apply rules: {e}"))),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_apply_rules".to_string())))
}

// =============================================================================
// .cst Storage, Security, Categories/Pin/Snooze, Search, Rules Debug & Workflows
// =============================================================================

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_export_cst_store(destination_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let raw = unsafe { parse_c_str(destination_ptr) };
        let dest = PathBuf::from(raw.trim());
        let master_key = match crate::storage::cst_format::get_or_create_cst_master_key() {
            Ok(k) => k,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        match crate::storage::cst_format::build_cst_payload_from_db(&ctx.db).and_then(
            |(payload, saved)| {
                crate::storage::cst_format::write_cst_file(
                    &dest,
                    &payload,
                    saved,
                    &master_key,
                    crate::storage::cst_format::CST_MASTER_KEY_VAULT_ID,
                )
            },
        ) {
            Ok(summary) => to_c_string(Ok(summary)),
            Err(e) => to_c_string::<()>(Err(e)),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_export_cst_store".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_validate_cst_store(path_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let raw = unsafe { parse_c_str(path_ptr) };
        let master_key = match crate::storage::cst_format::get_or_create_cst_master_key() {
            Ok(k) => k,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        match crate::storage::cst_format::validate_cst_file(Path::new(raw.trim()), &master_key) {
            Ok(report) => to_c_string(Ok(report)),
            Err(e) => to_c_string::<()>(Err(e)),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_validate_cst_store".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_restore_cst_store(path_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let raw = unsafe { parse_c_str(path_ptr) };
        let master_key = match crate::storage::cst_format::get_or_create_cst_master_key() {
            Ok(k) => k,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        match crate::storage::cst_format::restore_cst_to_db(
            &ctx.db,
            Path::new(raw.trim()),
            &master_key,
        ) {
            Ok(summary) => to_c_string(Ok(summary)),
            Err(e) => to_c_string::<()>(Err(e)),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_restore_cst_store".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_migrate_to_cst(destination_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let raw = unsafe { parse_c_str(destination_ptr) };
        let dest = if raw.trim().is_empty() {
            ctx.db.active_cst_path().unwrap_or_else(|| {
                ctx.db
                    .effective_storage_dir()
                    .join("Data")
                    .join("celestial_mail.cst")
            })
        } else {
            PathBuf::from(raw.trim())
        };
        let master_key = match crate::storage::cst_format::get_or_create_cst_master_key() {
            Ok(k) => k,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        match crate::storage::cst_format::migrate_sqlite_to_cst(
            &ctx.db,
            &dest,
            &master_key,
            crate::storage::cst_format::CST_MASTER_KEY_VAULT_ID,
        ) {
            Ok(report) => to_c_string(Ok(report)),
            Err(e) => to_c_string::<()>(Err(e)),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_migrate_to_cst".to_string())))
}

#[no_mangle]
pub extern "C" fn celestial_get_storage_info() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        to_c_string(Ok(ctx.db.cst_runtime_info()))
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_get_storage_info".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_create_cst_store(path_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let raw = unsafe { parse_c_str(path_ptr) };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return to_c_string::<()>(Err(
                "A target .cst file or directory path is required.".to_string()
            ));
        }
        let candidate = PathBuf::from(trimmed);
        let (target_dir_override, cst_path) = if candidate
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("cst"))
        {
            (None, candidate)
        } else {
            let root = candidate;
            (
                Some(root.clone()),
                root.join("Data").join("celestial_mail.cst"),
            )
        };
        let master_key = match crate::storage::cst_format::get_or_create_cst_master_key() {
            Ok(k) => k,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        match ctx.db.switch_active_cst_store(
            target_dir_override.as_deref(),
            &cst_path,
            master_key,
            crate::storage::cst_format::CST_MASTER_KEY_VAULT_ID,
            true,
        ) {
            Ok(info) => {
                let effective_root = ctx.db.effective_storage_dir();
                let _ = save_active_cst_path(&effective_root, &cst_path);
                let _ = save_active_cst_path(ctx.db.storage_dir(), &cst_path);
                to_c_string(Ok(info))
            }
            Err(e) => to_c_string::<()>(Err(e)),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_create_cst_store".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_open_cst_store(path_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let raw = unsafe { parse_c_str(path_ptr) };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return to_c_string::<()>(Err("A .cst file path is required.".to_string()));
        }
        let cst_path = PathBuf::from(trimmed);
        if !cst_path.is_file() {
            return to_c_string::<()>(Err(format!(
                "Selected .cst storage file does not exist: {}",
                cst_path.display()
            )));
        }
        let master_key = match crate::storage::cst_format::get_or_create_cst_master_key() {
            Ok(k) => k,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        match ctx.db.switch_active_cst_store(
            None,
            &cst_path,
            master_key,
            crate::storage::cst_format::CST_MASTER_KEY_VAULT_ID,
            false,
        ) {
            Ok(info) => {
                let _ = save_active_cst_path(ctx.db.storage_dir(), &cst_path);
                if let Ok(Some(limit_str)) = ctx.db.get_setting("download_speed_limit") {
                    if let Ok(limit) = limit_str.parse::<u64>() {
                        ctx.sync_engine.set_download_speed_limit(limit);
                    }
                }
                to_c_string(Ok(info))
            }
            Err(e) => to_c_string::<()>(Err(e)),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_open_cst_store".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_backup_cst_store(destination_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let raw = unsafe { parse_c_str(destination_ptr) };
        let dest = if raw.trim().is_empty() {
            ctx.db.effective_storage_dir().join("Backups").join(format!(
                "celestial_mail_backup_{}.cst",
                chrono::Utc::now().format("%Y%m%d-%H%M%S-%3f")
            ))
        } else {
            PathBuf::from(raw.trim())
        };
        if dest.exists() {
            return to_c_string::<()>(Err(
                "Backup destination already exists; existing file was preserved.".to_string(),
            ));
        }
        let master_key = match crate::storage::cst_format::get_or_create_cst_master_key() {
            Ok(k) => k,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        match crate::storage::cst_format::build_cst_payload_from_db(&ctx.db).and_then(
            |(payload, saved)| {
                let summary = crate::storage::cst_format::write_cst_file(
                    &dest,
                    &payload,
                    saved,
                    &master_key,
                    crate::storage::cst_format::CST_MASTER_KEY_VAULT_ID,
                )?;
                let rep = crate::storage::cst_format::validate_cst_file(&dest, &master_key)?;
                if !rep.valid {
                    return Err("Created .cst backup failed post-write validation.".to_string());
                }
                Ok(summary)
            },
        ) {
            Ok(summary) => to_c_string(Ok(summary)),
            Err(e) => to_c_string::<()>(Err(e)),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_backup_cst_store".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_read_cst_attachment(
    attachment_id_ptr: *const c_char,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let id = unsafe { parse_c_str(attachment_id_ptr) };
        match ctx.db.read_attachment_bytes(&id) {
            Ok((filename, content_type, bytes)) => to_c_string(Ok(serde_json::json!({
                "filename": filename,
                "content_type": content_type,
                "size_bytes": bytes.len(),
                "data_base64": BASE64.encode(bytes),
            }))),
            Err(e) => to_c_string::<()>(Err(e)),
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_read_cst_attachment".to_string()))
    })
}

#[no_mangle]
pub extern "C" fn celestial_get_storage_diagnostics() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        match crate::storage::cst_format::compute_storage_diagnostics(&ctx.db) {
            Ok(report) => to_c_string(Ok(report)),
            Err(e) => to_c_string::<()>(Err(e)),
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_get_storage_diagnostics".to_string()))
    })
}

#[no_mangle]
pub extern "C" fn celestial_cleanup_orphaned_files() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        match crate::storage::cst_format::cleanup_orphaned_attachments(&ctx.db) {
            Ok((removed, freed_bytes)) => to_c_string(Ok(serde_json::json!({
                "removed_files": removed,
                "freed_bytes": freed_bytes,
            }))),
            Err(e) => to_c_string::<()>(Err(e)),
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_cleanup_orphaned_files".to_string()))
    })
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_set_pinned(
    message_id_ptr: *const c_char,
    is_pinned: i32,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let id = unsafe { parse_c_str(message_id_ptr) };
        match ctx.db.set_message_pinned(&id, is_pinned != 0) {
            Ok(_) => to_c_string(Ok(true)),
            Err(e) => to_c_string::<()>(Err(e.to_string())),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_set_pinned".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_set_snoozed(
    message_id_ptr: *const c_char,
    snoozed_until_ms: i64,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let id = unsafe { parse_c_str(message_id_ptr) };
        let val = if snoozed_until_ms <= 0 {
            None
        } else {
            Some(snoozed_until_ms)
        };
        match ctx.db.set_message_snoozed(&id, val) {
            Ok(_) => to_c_string(Ok(true)),
            Err(e) => to_c_string::<()>(Err(e.to_string())),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_set_snoozed".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_set_category(
    message_id_ptr: *const c_char,
    category_ptr: *const c_char,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let id = unsafe { parse_c_str(message_id_ptr) };
        let cat = unsafe { parse_c_str(category_ptr) };
        match ctx.db.set_message_category(&id, &cat) {
            Ok(_) => to_c_string(Ok(true)),
            Err(e) => to_c_string::<()>(Err(e.to_string())),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_set_category".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_analyze_message_security(
    message_id_ptr: *const c_char,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let id = unsafe { parse_c_str(message_id_ptr) };
        let msg = match ctx.db.get_message_by_id(&id) {
            Ok(Some(m)) => m,
            Ok(None) => return to_c_string::<()>(Err("Message not found".to_string())),
            Err(e) => return to_c_string::<()>(Err(e.to_string())),
        };
        let atts: Vec<(String, String)> = msg
            .attachments
            .iter()
            .map(|a| (a.filename.clone(), a.content_type.clone()))
            .collect();
        let report = crate::security::analyze_email_security(
            &msg.sender_address,
            &msg.sender_name,
            &msg.subject,
            &msg.body_text,
            msg.body_html.as_deref(),
            &atts,
        );
        to_c_string(Ok(report))
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err(
            "Panic in celestial_analyze_message_security".to_string()
        ))
    })
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_get_message_headers(
    message_id_ptr: *const c_char,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let id = unsafe { parse_c_str(message_id_ptr) };
        let msg = match ctx.db.get_message_by_id(&id) {
            Ok(Some(m)) => m,
            Ok(None) => return to_c_string::<()>(Err("Message not found".to_string())),
            Err(e) => return to_c_string::<()>(Err(e.to_string())),
        };
        let meta = ctx.db.get_message_extended_meta(&id).ok().flatten();
        to_c_string(Ok(serde_json::json!({
            "message_id": msg.id,
            "subject": msg.subject,
            "from": format!("{} <{}>", msg.sender_name, msg.sender_address),
            "to": msg.to_recipients,
            "cc": msg.cc_recipients,
            "bcc": msg.bcc_recipients,
            "timestamp": msg.timestamp,
            "category": meta.as_ref().map(|m| m.category.clone()).unwrap_or_else(|| "primary".to_string()),
            "list_id": meta.as_ref().and_then(|m| m.list_id.clone()),
            "spam_status": meta.as_ref().map(|m| m.spam_status.clone()).unwrap_or_else(|| "clean".to_string()),
            "raw_headers": meta.as_ref().and_then(|m| m.raw_headers.clone()).unwrap_or_else(|| format!(
                "From: {} <{}>\r\nTo: {}\r\nSubject: {}\r\nDate-Ms: {}",
                msg.sender_name,
                msg.sender_address,
                msg.to_recipients.join(", "),
                msg.subject,
                msg.timestamp
            )),
            "attachments": msg.attachments,
        })))
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_get_message_headers".to_string()))
    })
}

#[no_mangle]
pub extern "C" fn celestial_get_encryption_status() -> *mut c_char {
    std::panic::catch_unwind(|| to_c_string(Ok(crate::security::get_encryption_layer_status())))
        .unwrap_or_else(|_| {
            to_c_string::<()>(Err("Panic in celestial_get_encryption_status".to_string()))
        })
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_get_account_identities(
    account_id_ptr: *const c_char,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let acc_id = unsafe { parse_c_str(account_id_ptr) };
        match ctx.db.get_account_identities(&acc_id) {
            Ok(list) => to_c_string(Ok(list)),
            Err(e) => to_c_string::<()>(Err(e.to_string())),
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_get_account_identities".to_string()))
    })
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_save_account_identity(
    payload_ptr: *const c_char,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let raw = unsafe { parse_c_str(payload_ptr) };
        let mut rec: AccountIdentityRecord = match serde_json::from_str(&raw) {
            Ok(r) => r,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid identity payload: {e}"))),
        };
        if rec.id.trim().is_empty() {
            rec.id = format!("idn_{}", Uuid::new_v4().simple());
        }
        if rec.created_at == 0 {
            rec.created_at = chrono::Utc::now().timestamp_millis();
        }
        match ctx.db.save_account_identity(&rec) {
            Ok(_) => to_c_string(Ok(rec)),
            Err(e) => to_c_string::<()>(Err(e.to_string())),
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_save_account_identity".to_string()))
    })
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_delete_account_identity(id_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let id = unsafe { parse_c_str(id_ptr) };
        match ctx.db.delete_account_identity(&id) {
            Ok(_) => to_c_string(Ok(true)),
            Err(e) => to_c_string::<()>(Err(e.to_string())),
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_delete_account_identity".to_string()))
    })
}

#[no_mangle]
pub extern "C" fn celestial_get_saved_searches() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        match ctx.db.get_saved_searches() {
            Ok(list) => to_c_string(Ok(list)),
            Err(e) => to_c_string::<()>(Err(e.to_string())),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_get_saved_searches".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_save_saved_search(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let raw = unsafe { parse_c_str(payload_ptr) };
        let mut rec: SavedSearchRecord = match serde_json::from_str(&raw) {
            Ok(r) => r,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid saved search payload: {e}"))),
        };
        let now = chrono::Utc::now().timestamp_millis();
        if rec.id.trim().is_empty() {
            rec.id = format!("ss_{}", Uuid::new_v4().simple());
        }
        if rec.created_at == 0 {
            rec.created_at = now;
        }
        rec.updated_at = now;
        match ctx.db.save_saved_search(&rec) {
            Ok(_) => to_c_string(Ok(rec)),
            Err(e) => to_c_string::<()>(Err(e.to_string())),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_save_saved_search".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_delete_saved_search(id_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let id = unsafe { parse_c_str(id_ptr) };
        match ctx.db.delete_saved_search(&id) {
            Ok(_) => to_c_string(Ok(true)),
            Err(e) => to_c_string::<()>(Err(e.to_string())),
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_delete_saved_search".to_string()))
    })
}

#[no_mangle]
pub extern "C" fn celestial_get_search_diagnostics() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        match ctx.db.get_search_diagnostics() {
            Ok(diag) => to_c_string(Ok(diag)),
            Err(e) => to_c_string::<()>(Err(e.to_string())),
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_get_search_diagnostics".to_string()))
    })
}

#[no_mangle]
pub extern "C" fn celestial_rebuild_search_index() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        match ctx.db.rebuild_fts_index() {
            Ok(count) => to_c_string(Ok(count)),
            Err(e) => to_c_string::<()>(Err(e.to_string())),
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_rebuild_search_index".to_string()))
    })
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_test_rule_preview(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let raw = unsafe { parse_c_str(payload_ptr) };
        let rule: crate::storage::rules::MailRuleRecord = match serde_json::from_str(&raw) {
            Ok(r) => r,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid rule payload: {e}"))),
        };
        let messages = match ctx.db.get_messages_for_rules_scope("all", None, None, &[]) {
            Ok(m) => m,
            Err(e) => return to_c_string::<()>(Err(e.to_string())),
        };
        let preview = crate::storage::rules::test_rule_preview(&ctx.db, &rule, &messages);
        to_c_string(Ok(preview))
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_test_rule_preview".to_string())))
}

#[no_mangle]
pub extern "C" fn celestial_detect_rule_conflicts() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let rules = match ctx.db.get_mail_rules() {
            Ok(r) => r,
            Err(e) => return to_c_string::<()>(Err(e.to_string())),
        };
        let conflicts = crate::storage::rules::detect_rule_conflicts(&rules);
        to_c_string(Ok(conflicts))
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_detect_rule_conflicts".to_string()))
    })
}

#[no_mangle]
pub extern "C" fn celestial_get_rule_execution_logs(limit: u32) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        match ctx.db.get_rule_execution_logs(limit.max(1)) {
            Ok(logs) => to_c_string(Ok(logs)),
            Err(e) => to_c_string::<()>(Err(e.to_string())),
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_get_rule_execution_logs".to_string()))
    })
}

#[no_mangle]
pub extern "C" fn celestial_export_rules() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        match ctx.db.get_mail_rules() {
            Ok(rules) => to_c_string(Ok(rules)),
            Err(e) => to_c_string::<()>(Err(e.to_string())),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_export_rules".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_import_rules(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let raw = unsafe { parse_c_str(payload_ptr) };
        let rules: Vec<crate::storage::rules::MailRuleRecord> = match serde_json::from_str(&raw) {
            Ok(r) => r,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid rules JSON: {e}"))),
        };
        let mut imported = 0usize;
        for mut r in rules {
            if r.id.trim().is_empty() {
                r.id = format!("rule_{}", Uuid::new_v4().simple());
            }
            if crate::storage::rules::validate_rule(&r).is_ok() && ctx.db.save_mail_rule(&r).is_ok()
            {
                imported += 1;
            }
        }
        to_c_string(Ok(imported))
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_import_rules".to_string())))
}

#[no_mangle]
pub extern "C" fn celestial_get_workflows() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        match ctx.db.get_workflows() {
            Ok(wfs) => to_c_string(Ok(wfs)),
            Err(e) => to_c_string::<()>(Err(e.to_string())),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_get_workflows".to_string())))
}

#[no_mangle]
pub extern "C" fn celestial_get_workflow_templates() -> *mut c_char {
    std::panic::catch_unwind(|| {
        to_c_string(Ok(crate::storage::workflows::builtin_workflow_templates()))
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_get_workflow_templates".to_string()))
    })
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_save_workflow(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let raw = unsafe { parse_c_str(payload_ptr) };
        let mut wf: crate::storage::workflows::WorkflowRecord = match serde_json::from_str(&raw) {
            Ok(w) => w,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid workflow payload: {e}"))),
        };
        if wf.id.trim().is_empty() {
            wf.id = format!("wf_{}", Uuid::new_v4().simple());
        }
        match ctx.db.save_workflow(&wf) {
            Ok(_) => to_c_string(Ok(wf)),
            Err(e) => to_c_string::<()>(Err(e.to_string())),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_save_workflow".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_delete_workflow(id_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let id = unsafe { parse_c_str(id_ptr) };
        match ctx.db.delete_workflow(&id) {
            Ok(_) => to_c_string(Ok(true)),
            Err(e) => to_c_string::<()>(Err(e.to_string())),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_delete_workflow".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_run_workflow(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        #[derive(Deserialize)]
        struct Req {
            workflow_id: String,
            message_id: String,
        }
        let raw = unsafe { parse_c_str(payload_ptr) };
        let req: Req = match serde_json::from_str(&raw) {
            Ok(r) => r,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid run_workflow payload: {e}"))),
        };
        let workflows = match ctx.db.get_workflows() {
            Ok(w) => w,
            Err(e) => return to_c_string::<()>(Err(e.to_string())),
        };
        let Some(wf) = workflows.into_iter().find(|w| w.id == req.workflow_id) else {
            return to_c_string::<()>(Err("Workflow not found".to_string()));
        };
        let msg = match ctx.db.get_message_by_id(&req.message_id) {
            Ok(Some(m)) => m,
            Ok(None) => return to_c_string::<()>(Err("Message not found".to_string())),
            Err(e) => return to_c_string::<()>(Err(e.to_string())),
        };
        let exports_dir = ctx.db.storage_dir().join("WorkflowExports");
        match crate::storage::workflows::execute_workflow(&ctx.db, &wf, &msg, &exports_dir) {
            Ok(exec) => to_c_string(Ok(exec)),
            Err(e) => to_c_string::<()>(Err(e)),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_run_workflow".to_string())))
}

#[no_mangle]
pub extern "C" fn celestial_get_workflow_executions(limit: u32) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        match ctx.db.get_workflow_executions(limit.max(1)) {
            Ok(list) => to_c_string(Ok(list)),
            Err(e) => to_c_string::<()>(Err(e.to_string())),
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_get_workflow_executions".to_string()))
    })
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_approve_workflow_execution(
    exec_id_ptr: *const c_char,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let exec_id = unsafe { parse_c_str(exec_id_ptr) };
        let execs = match ctx.db.get_workflow_executions(200) {
            Ok(e) => e,
            Err(e) => return to_c_string::<()>(Err(e.to_string())),
        };
        let Some(exec) = execs.into_iter().find(|e| e.id == exec_id) else {
            return to_c_string::<()>(Err("Workflow execution not found".to_string()));
        };
        let workflows = match ctx.db.get_workflows() {
            Ok(w) => w,
            Err(e) => return to_c_string::<()>(Err(e.to_string())),
        };
        let Some(wf) = workflows.into_iter().find(|w| w.id == exec.workflow_id) else {
            return to_c_string::<()>(Err("Workflow not found".to_string()));
        };
        let msg = match ctx.db.get_message_by_id(&exec.message_id) {
            Ok(Some(m)) => m,
            Ok(None) => return to_c_string::<()>(Err("Message not found".to_string())),
            Err(e) => return to_c_string::<()>(Err(e.to_string())),
        };
        let exports_dir = ctx.db.storage_dir().join("WorkflowExports");
        match crate::storage::workflows::execute_workflow_from_step(
            &ctx.db,
            &wf,
            &msg,
            &exports_dir,
            exec.current_step,
            Some(&exec.id),
        ) {
            Ok(res) => to_c_string(Ok(res)),
            Err(e) => to_c_string::<()>(Err(e)),
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err(
            "Panic in celestial_approve_workflow_execution".to_string()
        ))
    })
}

#[no_mangle]
pub extern "C" fn celestial_get_email_templates() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        match ctx.db.get_email_templates() {
            Ok(list) => to_c_string(Ok(list)),
            Err(e) => to_c_string::<()>(Err(e.to_string())),
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_get_email_templates".to_string()))
    })
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_save_email_template(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let raw = unsafe { parse_c_str(payload_ptr) };
        let mut tpl: EmailTemplateRecord = match serde_json::from_str(&raw) {
            Ok(t) => t,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid template payload: {e}"))),
        };
        if tpl.id.trim().is_empty() {
            tpl.id = format!("tpl_{}", Uuid::new_v4().simple());
        }
        match ctx.db.save_email_template(&tpl) {
            Ok(_) => to_c_string(Ok(tpl)),
            Err(e) => to_c_string::<()>(Err(e.to_string())),
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_save_email_template".to_string()))
    })
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_delete_email_template(id_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let id = unsafe { parse_c_str(id_ptr) };
        match ctx.db.delete_email_template(&id) {
            Ok(_) => to_c_string(Ok(true)),
            Err(e) => to_c_string::<()>(Err(e.to_string())),
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_delete_email_template".to_string()))
    })
}

#[no_mangle]
pub extern "C" fn celestial_get_email_signatures() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        match ctx.db.get_email_signatures() {
            Ok(list) => to_c_string(Ok(list)),
            Err(e) => to_c_string::<()>(Err(e.to_string())),
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_get_email_signatures".to_string()))
    })
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_save_email_signature(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let raw = unsafe { parse_c_str(payload_ptr) };
        let mut sig: EmailSignatureRecord = match serde_json::from_str(&raw) {
            Ok(s) => s,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid signature payload: {e}"))),
        };
        if sig.id.trim().is_empty() {
            sig.id = format!("sig_{}", Uuid::new_v4().simple());
        }
        if sig.created_at == 0 {
            sig.created_at = chrono::Utc::now().timestamp_millis();
        }
        match ctx.db.save_email_signature(&sig) {
            Ok(_) => to_c_string(Ok(sig)),
            Err(e) => to_c_string::<()>(Err(e.to_string())),
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_save_email_signature".to_string()))
    })
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_delete_email_signature(id_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let id = unsafe { parse_c_str(id_ptr) };
        match ctx.db.delete_email_signature(&id) {
            Ok(_) => to_c_string(Ok(true)),
            Err(e) => to_c_string::<()>(Err(e.to_string())),
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_delete_email_signature".to_string()))
    })
}

#[no_mangle]
pub extern "C" fn celestial_get_contact_groups() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        match ctx.db.get_contact_groups() {
            Ok(list) => to_c_string(Ok(list)),
            Err(e) => to_c_string::<()>(Err(e.to_string())),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_get_contact_groups".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_save_contact_group(payload_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let raw = unsafe { parse_c_str(payload_ptr) };
        let mut grp: ContactGroupRecord = match serde_json::from_str(&raw) {
            Ok(g) => g,
            Err(e) => return to_c_string::<()>(Err(format!("Invalid contact group payload: {e}"))),
        };
        if grp.id.trim().is_empty() {
            grp.id = format!("grp_{}", Uuid::new_v4().simple());
        }
        if grp.created_at == 0 {
            grp.created_at = chrono::Utc::now().timestamp_millis();
        }
        match ctx.db.save_contact_group(&grp) {
            Ok(_) => to_c_string(Ok(grp)),
            Err(e) => to_c_string::<()>(Err(e.to_string())),
        }
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_save_contact_group".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_delete_contact_group(id_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let id = unsafe { parse_c_str(id_ptr) };
        match ctx.db.delete_contact_group(&id) {
            Ok(_) => to_c_string(Ok(true)),
            Err(e) => to_c_string::<()>(Err(e.to_string())),
        }
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_delete_contact_group".to_string()))
    })
}

#[no_mangle]
pub extern "C" fn celestial_extract_contacts_from_mail() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let existing = ctx.db.get_contacts().unwrap_or_default();
        let mut known_emails: std::collections::HashSet<String> = existing
            .iter()
            .map(|c| c.email.trim().to_ascii_lowercase())
            .collect();
        let messages = ctx
            .db
            .get_messages_for_rules_scope("all", None, None, &[])
            .unwrap_or_default();
        let now = chrono::Utc::now().timestamp_millis();
        let mut to_save = Vec::new();
        for msg in messages {
            let addr = msg.sender_address.trim().to_string();
            let lower = addr.to_ascii_lowercase();
            if addr.contains('@')
                && !lower.contains("noreply")
                && !lower.contains("no-reply")
                && known_emails.insert(lower)
            {
                to_save.push(crate::storage::db::ImportedContactRecord {
                    id: format!("cnt_{}", Uuid::new_v4().simple()),
                    account_id: Some(msg.account_id),
                    remote_id: None,
                    etag: None,
                    display_name: if msg.sender_name.trim().is_empty() {
                        addr.clone()
                    } else {
                        msg.sender_name
                    },
                    email: addr,
                    phone: None,
                    company: None,
                    notes: Some("Auto-extracted from mail".to_string()),
                    photo_path: None,
                    created_at: now,
                    updated_at: now,
                });
            }
        }
        let count = if to_save.is_empty() {
            0
        } else {
            ctx.db.save_contacts_batch(&to_save).unwrap_or(0)
        };
        to_c_string(Ok(count))
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err(
            "Panic in celestial_extract_contacts_from_mail".to_string()
        ))
    })
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_redact_diagnostic_text(text_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let raw = unsafe { parse_c_str(text_ptr) };
        to_c_string(Ok(crate::security::redact_sensitive_text(&raw)))
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_redact_diagnostic_text".to_string()))
    })
}

// ---------------------------------------------------------------------------
// SERVERLESS OTA UPDATE MANAGER FFI
// ---------------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn celestial_get_update_status() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        to_c_string(Ok(ctx.update_manager.status()))
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_get_update_status".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_set_update_channel(channel_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let raw = match unsafe { parse_c_str_utf8_bounded(channel_ptr, 64) } {
            Ok(s) => s,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let channel = match UpdateChannel::parse_strict(&raw) {
            Ok(ch) => ch,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        to_c_string(ctx.update_manager.set_channel(channel))
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_set_update_channel".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_set_update_auto_check(
    enabled_ptr: *const c_char,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let raw = match unsafe { parse_c_str_utf8_bounded(enabled_ptr, 16) } {
            Ok(s) => s,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let enabled = match parse_ffi_bool(&raw, "auto_check") {
            Ok(b) => b,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        to_c_string(ctx.update_manager.set_auto_check(enabled))
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_set_update_auto_check".to_string()))
    })
}

#[no_mangle]
pub extern "C" fn celestial_check_for_updates() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        if let Err(err) = ctx
            .update_manager
            .check_operation_allowed("check for updates")
        {
            return to_c_string::<()>(Err(err));
        }
        let current = ctx.update_manager.status();
        if current.phase == "checking"
            || current.phase == "downloading"
            || current.phase == "verifying"
        {
            return to_c_string(Ok(current));
        }
        let mgr = ctx.update_manager.clone();
        get_runtime().spawn(async move {
            let _ = mgr.check_for_updates().await;
        });
        let mut starting = current;
        starting.phase = "checking".to_string();
        starting.last_error = None;
        starting.message = format!("Checking {} channel for updates...", starting.channel);
        to_c_string(Ok(starting))
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_check_for_updates".to_string())))
}

#[no_mangle]
pub extern "C" fn celestial_download_update() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        if let Err(err) = ctx
            .update_manager
            .check_operation_allowed("download update")
        {
            return to_c_string::<()>(Err(err));
        }
        let current = ctx.update_manager.status();
        if current.phase == "downloading" || current.phase == "verifying" {
            return to_c_string(Ok(current));
        }
        if current.phase == "checking" {
            return to_c_string::<()>(Err(
                "Wait for update check to finish before downloading.".to_string()
            ));
        }
        if current.available_version.is_none() {
            return to_c_string::<()>(Err(
                "No update available to download. Check for updates first.".to_string(),
            ));
        }
        let mgr = ctx.update_manager.clone();
        get_runtime().spawn(async move {
            let _ = mgr.download_and_verify().await;
        });
        let mut starting = current;
        starting.phase = "downloading".to_string();
        starting.last_error = None;
        starting.message = "Starting verified update download...".to_string();
        to_c_string(Ok(starting))
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_download_update".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_authorize_update_recovery(
    payload_ptr: *const c_char,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let raw = match unsafe { parse_c_str_utf8_bounded(payload_ptr, 4 * 1024 * 1024) } {
            Ok(s) => s,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let auth: crate::updates::RecoveryAuthorization = match serde_json::from_str(&raw) {
            Ok(a) => a,
            Err(e) => {
                return to_c_string::<()>(Err(format!(
                    "Invalid OTA recovery authorization payload: {e}"
                )))
            }
        };
        to_c_string(ctx.update_manager.authorize_state_recovery(&auth))
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err(
            "Panic in celestial_authorize_update_recovery".to_string()
        ))
    })
}

#[no_mangle]
pub extern "C" fn celestial_cancel_update_download() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        ctx.update_manager.cancel_download();
        to_c_string(Ok(ctx.update_manager.status()))
    })
    .unwrap_or_else(|_| {
        to_c_string::<()>(Err("Panic in celestial_cancel_update_download".to_string()))
    })
}

#[no_mangle]
pub extern "C" fn celestial_defer_update() -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        to_c_string(ctx.update_manager.defer_update())
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_defer_update".to_string())))
}

/// # Safety
/// Caller must ensure every non-null raw pointer argument points to a valid,
/// properly initialized, NUL-terminated C string (or buffer owned by this crate
/// for `celestial_free_string`) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn celestial_install_update(restart_after_ptr: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let ctx = match get_engine() {
            Ok(c) => c,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let raw = match unsafe { parse_c_str_utf8_bounded(restart_after_ptr, 16) } {
            Ok(s) => s,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let restart_after = match parse_ffi_bool(&raw, "restart_after") {
            Ok(b) => b,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        let msg = match ctx.update_manager.install_staged_update(restart_after) {
            Ok(m) => m,
            Err(e) => return to_c_string::<()>(Err(e)),
        };
        to_c_string(Ok(serde_json::json!({
            "message": msg,
            "status": ctx.update_manager.status(),
        })))
    })
    .unwrap_or_else(|_| to_c_string::<()>(Err("Panic in celestial_install_update".to_string())))
}

#[cfg(test)]
mod storage_migration_tests {
    use super::*;

    fn test_root(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("celestial-{name}-{}", Uuid::new_v4().simple()))
    }

    #[test]
    fn database_fingerprinting_fits_a_small_thread_stack() {
        let root = test_root("small-stack-fingerprint");
        std::fs::create_dir_all(&root).unwrap();
        let database_path = root.join("large.db");
        std::fs::write(&database_path, vec![0_u8; 1024 * 1024]).unwrap();
        let thread = std::thread::Builder::new()
            .stack_size(256 * 1024)
            .spawn(move || fingerprint_file(&database_path))
            .unwrap();

        assert!(thread.join().unwrap().is_ok());
        std::fs::remove_dir_all(root).unwrap();
    }

    fn create_database(root: &Path, id: &str) -> PathBuf {
        let database_path = root.join("Data").join("celestial_mail.db");
        let attachment_path = root.join("attachments").join("kept.bin");
        std::fs::create_dir_all(database_path.parent().unwrap()).unwrap();
        std::fs::create_dir_all(attachment_path.parent().unwrap()).unwrap();
        std::fs::write(&attachment_path, format!("attachment-{id}")).unwrap();

        let db = MailDatabase::new(&database_path).unwrap();
        db.insert_account(&AccountRecord {
            id: format!("account-{id}"),
            email: format!("{id}@example.test"),
            display_name: format!("Account {id}"),
            provider_type: "generic_imap".to_string(),
            incoming_protocol: "imap".to_string(),
            auth_mode: "password".to_string(),
            imap_host: "imap.example.test".to_string(),
            imap_port: 993,
            imap_ssl: true,
            smtp_host: "smtp.example.test".to_string(),
            smtp_port: 465,
            smtp_ssl: true,
            is_active: true,
            created_at: 1,
            incoming_username: Some(format!("{id}@example.test")),
            incoming_security: "ssl_tls".to_string(),
            smtp_username: Some(format!("{id}@example.test")),
            smtp_security: "ssl_tls".to_string(),
            smtp_auth_mode: "password".to_string(),
            leave_on_server: true,
            oauth_config_json: None,
        })
        .unwrap();
        db.insert_folder(&FolderRecord {
            id: format!("inbox-{id}"),
            account_id: format!("account-{id}"),
            name: "Inbox".to_string(),
            server_path: "INBOX".to_string(),
            folder_type: "inbox".to_string(),
            total_count: 0,
            unread_count: 0,
            parent_id: None,
            is_favorite: false,
            is_local_only: false,
            sort_order: 0,
        })
        .unwrap();
        db.save_messages_batch(&[MessageRecord {
            id: format!("message-{id}"),
            account_id: format!("account-{id}"),
            folder_id: format!("inbox-{id}"),
            server_uid: 1,
            server_uidl: None,
            sender_name: "Sender".to_string(),
            sender_address: "sender@example.test".to_string(),
            to_recipients: vec![format!("{id}@example.test")],
            cc_recipients: vec![],
            bcc_recipients: vec![],
            subject: format!("Message {id}"),
            snippet: "Migration test".to_string(),
            body_text: "Migration test message".to_string(),
            body_html: None,
            timestamp: 1,
            is_read: false,
            is_starred: false,
            is_important: false,
            is_draft: false,
            has_attachments: true,
            size_bytes: 32,
            attachments: vec![AttachmentRecord {
                id: format!("attachment-{id}"),
                message_id: format!("message-{id}"),
                filename: "kept.bin".to_string(),
                content_type: "application/octet-stream".to_string(),
                size_bytes: 32,
                local_path: Some(attachment_path.to_string_lossy().to_string()),
                is_downloaded: true,
            }],
            tag_ids: vec![],
        }])
        .unwrap();
        drop(db);
        database_path
    }

    #[test]
    fn migration_preserves_existing_destination_files_and_is_idempotent() {
        let source_root = test_root("source");
        let destination_root = test_root("destination");
        let source_database = create_database(&source_root, "source");
        std::fs::create_dir_all(destination_root.join("attachments")).unwrap();
        std::fs::create_dir_all(destination_root.join("Data")).unwrap();
        std::fs::write(
            destination_root.join("Data").join("keep.txt"),
            "existing Data file",
        )
        .unwrap();
        std::fs::write(
            destination_root.join("attachments").join("user-file.txt"),
            "user data",
        )
        .unwrap();
        std::fs::write(destination_root.join("celestial-mail.db"), "older database").unwrap();
        std::fs::write(
            destination_root.join(".celestial-mail-migration-v1"),
            "existing marker",
        )
        .unwrap();

        migrate_database_snapshot(&source_database, &source_root, &destination_root).unwrap();
        migrate_database_snapshot(&source_database, &source_root, &destination_root).unwrap();

        let installed_database = destination_root.join("Data").join("celestial_mail.db");
        let installed_db = MailDatabase::new(&installed_database).unwrap();
        assert_eq!(installed_db.message_count().unwrap(), 1);
        installed_db.verify_downloaded_attachments().unwrap();
        let attachment_path: String = Connection::open(&installed_database)
            .unwrap()
            .query_row(
                "SELECT local_path FROM attachments WHERE id = 'attachment-source'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            PathBuf::from(attachment_path),
            canonical_path(&destination_root)
                .unwrap()
                .join("Attachments")
                .join("LegacyAppData")
                .join("kept.bin")
        );
        assert_eq!(
            std::fs::read_to_string(destination_root.join("attachments").join("user-file.txt"))
                .unwrap(),
            "user data"
        );
        assert_eq!(
            std::fs::read_to_string(destination_root.join("celestial-mail.db")).unwrap(),
            "older database"
        );
        assert_eq!(
            std::fs::read_to_string(destination_root.join("Data").join("keep.txt")).unwrap(),
            "existing Data file"
        );
        assert!(source_database.is_file());

        drop(installed_db);
        std::fs::remove_dir_all(source_root).unwrap();
        std::fs::remove_dir_all(destination_root).unwrap();
    }

    #[test]
    fn migration_refuses_to_replace_a_different_valid_destination_database() {
        let source_root = test_root("conflict-source");
        let destination_root = test_root("conflict-destination");
        let source_database = create_database(&source_root, "source");
        let destination_database = create_database(&destination_root, "destination");
        let before = fingerprint_file(&destination_database).unwrap();

        let error = migrate_database_snapshot(&source_database, &source_root, &destination_root)
            .unwrap_err();
        assert!(error.contains("different valid mail databases"));
        assert_eq!(fingerprint_file(&destination_database).unwrap(), before);
        assert_eq!(
            MailDatabase::new(&destination_database)
                .unwrap()
                .message_count()
                .unwrap(),
            1
        );
        assert!(source_database.is_file());

        std::fs::remove_dir_all(source_root).unwrap();
        std::fs::remove_dir_all(destination_root).unwrap();
    }

    #[test]
    fn migration_resumes_partial_staging_and_handles_identical_storage() {
        let source_root = test_root("resume-source");
        let destination_root = test_root("resume-destination");
        let source_database = create_database(&source_root, "resume");
        let stage_root = destination_root.join(".celestial-mail-storage-migration-v2.stage");
        let manifest = source_manifest(&source_database, &source_root).unwrap();
        let staged_attachment = stage_root
            .join("Attachments")
            .join("LegacyAppData")
            .join("kept.bin");
        std::fs::create_dir_all(staged_attachment.parent().unwrap()).unwrap();
        write_migration_manifest(&stage_root.join("manifest.json"), &manifest).unwrap();
        std::fs::copy(
            source_root.join("attachments").join("kept.bin"),
            &staged_attachment,
        )
        .unwrap();

        migrate_database_snapshot(&source_database, &source_root, &destination_root).unwrap();
        migrate_database_snapshot(&source_database, &source_root, &source_root).unwrap();

        let installed_database = destination_root.join("Data").join("celestial_mail.db");
        let installed_db = MailDatabase::new(&installed_database).unwrap();
        assert_eq!(installed_db.message_count().unwrap(), 1);
        installed_db.verify_downloaded_attachments().unwrap();

        drop(installed_db);
        std::fs::remove_dir_all(source_root).unwrap();
        std::fs::remove_dir_all(destination_root).unwrap();
    }

    #[test]
    fn migration_preserves_a_corrupt_existing_destination_database() {
        let source_root = test_root("corrupt-source");
        let destination_root = test_root("corrupt-destination");
        let source_database = create_database(&source_root, "source");
        let destination_database = destination_root.join("Data").join("celestial_mail.db");
        std::fs::create_dir_all(destination_database.parent().unwrap()).unwrap();
        std::fs::write(&destination_database, "not a database").unwrap();

        let error = migrate_database_snapshot(&source_database, &source_root, &destination_root)
            .unwrap_err();
        assert!(
            error.contains("Could not check database integrity"),
            "{error}"
        );
        assert_eq!(
            std::fs::read_to_string(&destination_database).unwrap(),
            "not a database"
        );
        assert!(source_database.is_file());

        std::fs::remove_dir_all(source_root).unwrap();
        std::fs::remove_dir_all(destination_root).unwrap();
    }
}

#[cfg(test)]
mod ota_ffi_validation_tests {
    use super::*;
    use std::ffi::CString;

    #[test]
    fn parse_ffi_bool_accepts_only_explicit_booleans() {
        for truthy in ["true", "TRUE", " True ", "1", "yes", "on"] {
            assert!(parse_ffi_bool(truthy, "restart_after").unwrap());
        }
        for falsy in ["false", "FALSE", " false ", "0", "no", "off"] {
            assert!(!parse_ffi_bool(falsy, "restart_after").unwrap());
        }
        for invalid in ["", "   ", "maybe", "2", "true\n", "true\x00", "yep", "nope"] {
            assert!(
                parse_ffi_bool(invalid, "restart_after").is_err(),
                "Expected invalid boolean '{invalid:?}' to be rejected"
            );
        }
    }

    #[test]
    fn parse_c_str_utf8_bounded_rejects_null_oversized_and_invalid_utf8() {
        assert!(unsafe { parse_c_str_utf8_bounded(std::ptr::null(), 16) }.is_err());

        let valid = CString::new("stable").unwrap();
        assert_eq!(
            unsafe { parse_c_str_utf8_bounded(valid.as_ptr(), 16) }.unwrap(),
            "stable"
        );
        assert!(unsafe { parse_c_str_utf8_bounded(valid.as_ptr(), 4) }.is_err());

        let bad_utf8: [u8; 3] = [0xFF, 0xFE, 0x00];
        assert!(
            unsafe { parse_c_str_utf8_bounded(bad_utf8.as_ptr() as *const c_char, 16) }.is_err()
        );
    }

    #[test]
    fn ffi_ota_entry_points_reject_null_and_invalid_inputs_safely() {
        let null_ch = unsafe { celestial_set_update_channel(std::ptr::null()) };
        assert!(!null_ch.is_null());
        unsafe { celestial_free_string(null_ch) };

        let bad_init = unsafe { celestial_init(std::ptr::null()) };
        let body = unsafe { CStr::from_ptr(bad_init).to_string_lossy().into_owned() };
        unsafe { celestial_free_string(bad_init) };
        assert!(body.contains("\"success\":false") || body.contains("error"));
    }
}
