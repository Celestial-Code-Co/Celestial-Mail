//! Version 1 of the native CELESTIAL Mail archive.
//!
//! A `.cma` file is a POSIX USTAR container with a versioned JSON manifest,
//! an online SQLite snapshot, and the downloaded attachment files. Each
//! payload entry is listed in the manifest with its byte length and CRC-32.
//! The archive is not encrypted. Creation uses a sibling temporary file,
//! validates it, then renames it into place so interrupted writes never look
//! like completed archives.

use crate::storage::db::MailDatabase;
use crate::storage::models::{AccountRecord, FolderRecord, TagRecord};
use chrono::{SecondsFormat, Utc};
use crc32fast::Hasher;
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use uuid::Uuid;

const BLOCK: usize = 512;
const MANIFEST_PATH: &str = "manifest.json";
const MANIFEST_CRC_PATH: &str = "manifest.crc32";
const DATABASE_PATH: &str = "Data/celestial_mail.db";
const ATTACHMENTS_PREFIX: &str = "Attachments/";
const FORMAT_ID: &str = "CELESTIAL-MAIL-ARCHIVE";
const FORMAT_VERSION: u32 = 1;
const MAX_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CmaFileRecord {
    pub path: String,
    pub size_bytes: u64,
    pub crc32: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CmaManifest {
    pub format: String,
    pub format_version: u32,
    pub created_at_utc: String,
    pub database_path: String,
    pub message_count: u64,
    pub files: Vec<CmaFileRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CmaArchiveSummary {
    pub format_version: u32,
    pub created_at_utc: String,
    pub message_count: u64,
    pub file_count: usize,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CmaImportSummary {
    pub format_version: u32,
    pub created_at_utc: String,
    pub folders_imported: u32,
    pub messages_imported: u64,
    pub messages_skipped: u64,
    pub attachments_imported: u64,
}

struct TemporaryDatabaseFile(PathBuf);

struct TemporaryDirectory(PathBuf);

#[derive(Default)]
struct CreatedFilesGuard {
    paths: Vec<PathBuf>,
    committed: bool,
}

impl Drop for TemporaryDatabaseFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

impl Drop for TemporaryDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl CreatedFilesGuard {
    fn push(&mut self, path: PathBuf) {
        self.paths.push(path);
    }

    fn commit(mut self) {
        self.committed = true;
    }
}

impl Drop for CreatedFilesGuard {
    fn drop(&mut self) {
        if !self.committed {
            for path in &self.paths {
                let _ = fs::remove_file(path);
            }
        }
    }
}

impl CmaManifest {
    fn summary(&self) -> CmaArchiveSummary {
        CmaArchiveSummary {
            format_version: self.format_version,
            created_at_utc: self.created_at_utc.clone(),
            message_count: self.message_count,
            file_count: self.files.len(),
            total_bytes: self
                .files
                .iter()
                .fold(0u64, |total, entry| total.saturating_add(entry.size_bytes)),
        }
    }
}

/// Creates a self-contained `.cma` snapshot from the live mail database and
/// its downloaded attachments. Existing destinations are never overwritten.
pub fn create_cma_archive(
    database: &MailDatabase,
    destination: &Path,
) -> Result<CmaArchiveSummary, String> {
    if !destination
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| value.eq_ignore_ascii_case("cma"))
    {
        return Err("A native archive must use the .cma extension.".to_string());
    }
    if destination.exists() {
        return Err("The archive destination already exists; it was not overwritten.".to_string());
    }

    let parent = destination
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .map_err(|error| format!("Could not create archive folder: {error}"))?;
    let stage = parent.join(format!(".cma-stage-{}", Uuid::new_v4().simple()));
    fs::create_dir(&stage)
        .map_err(|error| format!("Could not create archive staging folder: {error}"))?;
    let temporary_archive = parent.join(format!(
        ".{}.tmp-{}",
        destination
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("archive.cma"),
        Uuid::new_v4().simple()
    ));

    let result = create_staged_archive(database, destination, &stage, &temporary_archive);
    let _ = fs::remove_dir_all(&stage);
    if result.is_err() {
        let _ = fs::remove_file(&temporary_archive);
    }
    result
}

fn create_staged_archive(
    database: &MailDatabase,
    destination: &Path,
    stage: &Path,
    temporary_archive: &Path,
) -> Result<CmaArchiveSummary, String> {
    let staged_database = stage.join(DATABASE_PATH);
    fs::create_dir_all(
        staged_database
            .parent()
            .ok_or_else(|| "Invalid staged database path.".to_string())?,
    )
    .map_err(|error| format!("Could not prepare database snapshot: {error}"))?;
    database
        .backup_to(&staged_database)
        .map_err(|error| format!("Could not snapshot the mail database: {error}"))?;

    let staged_mail_database = MailDatabase::new(&staged_database)
        .map_err(|error| format!("Could not open the staged database snapshot: {error}"))?;
    staged_mail_database.make_attachment_paths_relative_for_archive(database.storage_dir())?;
    drop(staged_mail_database);

    let integrity = Connection::open_with_flags(&staged_database, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .and_then(|connection| {
            connection.query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0))
        })
        .map_err(|error| format!("Could not validate the database snapshot: {error}"))?;
    if integrity != "ok" {
        return Err(format!(
            "Database snapshot integrity check failed: {integrity}"
        ));
    }

    let mut sources = vec![(DATABASE_PATH.to_string(), staged_database)];
    let attachment_root = database.storage_dir().join("Attachments");
    if attachment_root.exists() {
        let metadata = fs::symlink_metadata(&attachment_root)
            .map_err(|error| format!("Could not inspect attachments folder: {error}"))?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(
                "The attachments folder must be a real directory for archive export.".to_string(),
            );
        }
        collect_attachment_files(&attachment_root, &attachment_root, &mut sources)?;
    }
    sources.sort_by(|a, b| a.0.cmp(&b.0));

    let mut records = Vec::with_capacity(sources.len());
    for (archive_path, source_path) in &sources {
        validate_archive_path(archive_path)?;
        let metadata = fs::metadata(source_path)
            .map_err(|error| format!("Could not inspect {}: {error}", source_path.display()))?;
        if !metadata.is_file() {
            return Err(format!(
                "Archive payload is not a regular file: {archive_path}"
            ));
        }
        records.push(CmaFileRecord {
            path: archive_path.clone(),
            size_bytes: metadata.len(),
            crc32: crc32_file(source_path)?,
        });
    }

    let manifest = CmaManifest {
        format: FORMAT_ID.to_string(),
        format_version: FORMAT_VERSION,
        created_at_utc: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
        database_path: DATABASE_PATH.to_string(),
        message_count: database
            .message_count()
            .map_err(|error| format!("Could not count messages for archive: {error}"))?,
        files: records.clone(),
    };
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|error| format!("Could not encode archive manifest: {error}"))?;
    if manifest_bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err("Archive manifest exceeds the supported size limit.".to_string());
    }
    let manifest_crc = crc32_bytes(&manifest_bytes);

    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(temporary_archive)
        .map_err(|error| format!("Could not create temporary archive: {error}"))?;
    write_tar_bytes(&mut output, MANIFEST_PATH, &manifest_bytes)?;
    write_tar_bytes(
        &mut output,
        MANIFEST_CRC_PATH,
        format!("{manifest_crc:08x}\n").as_bytes(),
    )?;
    for ((archive_path, source_path), record) in sources.iter().zip(records.iter()) {
        write_tar_file(&mut output, archive_path, source_path, record)?;
    }
    output
        .write_all(&[0; BLOCK * 2])
        .and_then(|_| output.sync_all())
        .map_err(|error| format!("Could not finalize temporary archive: {error}"))?;
    drop(output);

    let verified = validate_cma_archive(temporary_archive)?;
    if verified.message_count != manifest.message_count
        || verified.file_count != manifest.files.len()
    {
        return Err("Temporary archive validation returned inconsistent metadata.".to_string());
    }
    if destination.exists() {
        return Err(
            "The archive destination appeared during export; it was not overwritten.".to_string(),
        );
    }
    fs::rename(temporary_archive, destination)
        .map_err(|error| format!("Could not finalize native archive: {error}"))?;
    Ok(verified)
}

/// Validates a `.cma` container, its manifest, every payload checksum, and the
/// integrity of its embedded SQLite snapshot without importing its contents.
pub fn validate_cma_archive(path: &Path) -> Result<CmaArchiveSummary, String> {
    let mut input = File::open(path).map_err(|error| format!("Could not open archive: {error}"))?;
    let mut manifest_bytes = None;
    let mut manifest_crc_sidecar = None;
    let mut entries: HashMap<String, (u64, String)> = HashMap::new();
    let mut first_entry = true;
    let mut database_temp: Option<TemporaryDatabaseFile> = None;

    loop {
        let mut header = [0u8; BLOCK];
        match input.read_exact(&mut header) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                return Err("Archive is truncated before its end marker.".to_string());
            }
            Err(error) => return Err(format!("Could not read archive header: {error}")),
        }
        if header.iter().all(|byte| *byte == 0) {
            let mut second = [0u8; BLOCK];
            input
                .read_exact(&mut second)
                .map_err(|_| "Archive is truncated at its end marker.".to_string())?;
            if second.iter().any(|byte| *byte != 0) {
                return Err("Archive has an invalid end marker.".to_string());
            }
            break;
        }
        validate_tar_header(&header)?;
        let archive_path = tar_path(&header)?;
        validate_archive_path(&archive_path)?;
        if first_entry && archive_path != MANIFEST_PATH {
            return Err("The archive manifest must be the first entry.".to_string());
        }
        first_entry = false;
        if entries.contains_key(&archive_path)
            || archive_path == MANIFEST_PATH && manifest_bytes.is_some()
            || archive_path == MANIFEST_CRC_PATH && manifest_crc_sidecar.is_some()
        {
            return Err(format!(
                "Archive contains a duplicate entry: {archive_path}"
            ));
        }
        let size = parse_octal(&header[124..136])?;
        if archive_path == MANIFEST_PATH && size > MAX_MANIFEST_BYTES {
            return Err("Archive manifest exceeds the supported size limit.".to_string());
        }
        if archive_path == MANIFEST_CRC_PATH && size > 64 {
            return Err("Archive manifest checksum entry is too large.".to_string());
        }
        let mut manifest_buffer =
            (archive_path == MANIFEST_PATH || archive_path == MANIFEST_CRC_PATH).then(Vec::new);
        let mut staged_database = if archive_path == DATABASE_PATH {
            let temp = TemporaryDatabaseFile(
                std::env::temp_dir().join(format!("cma-verify-{}.db", Uuid::new_v4())),
            );
            database_temp = Some(temp);
            Some(
                OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&database_temp.as_ref().unwrap().0)
                    .map_err(|error| {
                        format!("Could not stage archive database for checking: {error}")
                    })?,
            )
        } else {
            None
        };

        if archive_path != MANIFEST_PATH
            && archive_path != MANIFEST_CRC_PATH
            && archive_path != DATABASE_PATH
            && !archive_path.starts_with(ATTACHMENTS_PREFIX)
        {
            return Err(format!(
                "Archive contains an unsupported payload path: {archive_path}"
            ));
        }

        let mut hasher = Hasher::new();
        let mut remaining = size;
        let mut buffer = [0u8; 64 * 1024];
        while remaining > 0 {
            let count = remaining.min(buffer.len() as u64) as usize;
            input
                .read_exact(&mut buffer[..count])
                .map_err(|error| format!("Archive payload is truncated: {error}"))?;
            hasher.update(&buffer[..count]);
            if let Some(bytes) = manifest_buffer.as_mut() {
                bytes.extend_from_slice(&buffer[..count]);
            }
            if let Some(database) = staged_database.as_mut() {
                database
                    .write_all(&buffer[..count])
                    .map_err(|error| format!("Could not stage archive database: {error}"))?;
            }
            remaining -= count as u64;
        }
        if let Some(database) = staged_database.as_mut() {
            database
                .flush()
                .map_err(|error| format!("Could not flush staged database: {error}"))?;
        }
        let actual_crc = format!("{:08x}", hasher.finalize());
        match archive_path.as_str() {
            MANIFEST_PATH => manifest_bytes = manifest_buffer,
            MANIFEST_CRC_PATH => manifest_crc_sidecar = manifest_buffer,
            _ => {
                entries.insert(archive_path, (size, actual_crc));
            }
        }
        let padding = ((BLOCK as u64 - (size % BLOCK as u64)) % BLOCK as u64) as usize;
        if padding > 0 {
            let mut padding_bytes = vec![0; padding];
            input
                .read_exact(&mut padding_bytes)
                .map_err(|error| format!("Archive payload padding is truncated: {error}"))?;
            if padding_bytes.iter().any(|byte| *byte != 0) {
                return Err("Archive contains invalid nonzero padding.".to_string());
            }
        }
    }

    let manifest_bytes =
        manifest_bytes.ok_or_else(|| "Archive manifest is missing.".to_string())?;
    let expected_manifest_crc =
        manifest_crc_sidecar.ok_or_else(|| "Archive manifest checksum is missing.".to_string())?;
    let expected_manifest_crc = std::str::from_utf8(&expected_manifest_crc)
        .map_err(|_| "Archive manifest checksum is not UTF-8.".to_string())?
        .trim()
        .to_ascii_lowercase();
    if expected_manifest_crc != format!("{:08x}", crc32_bytes(&manifest_bytes)) {
        return Err("Archive manifest checksum does not match.".to_string());
    }

    let manifest: CmaManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|error| format!("Archive manifest is invalid: {error}"))?;
    validate_manifest(&manifest)?;
    let expected: HashMap<_, _> = manifest
        .files
        .iter()
        .map(|record| {
            (
                record.path.clone(),
                (record.size_bytes, record.crc32.to_ascii_lowercase()),
            )
        })
        .collect();
    if entries != expected {
        return Err("Archive payload entries do not match the manifest.".to_string());
    }
    let database_path = database_temp
        .take()
        .ok_or_else(|| "Archive database snapshot is missing.".to_string())?;
    let integrity = Connection::open_with_flags(&database_path.0, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .and_then(|connection| {
            connection.query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0))
        })
        .map_err(|error| format!("Embedded database failed integrity verification: {error}"))?;
    if integrity != "ok" {
        return Err(format!(
            "Embedded database integrity check failed: {integrity}"
        ));
    }
    validate_database_message_count(&database_path.0, manifest.message_count)?;
    let payload_paths = expected.keys().cloned().collect::<HashSet<_>>();
    validate_database_attachment_references(&database_path.0, &payload_paths)?;
    drop(database_path);
    Ok(manifest.summary())
}

fn validate_database_message_count(
    database_path: &Path,
    expected_count: u64,
) -> Result<(), String> {
    let connection =
        Connection::open_with_flags(database_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|error| format!("Could not inspect archive message count: {error}"))?;
    let actual_count = connection
        .query_row("SELECT COUNT(*) FROM messages", [], |row| {
            row.get::<_, i64>(0)
        })
        .map_err(|error| format!("Could not inspect archive message count: {error}"))?;
    if actual_count < 0 || actual_count as u64 != expected_count {
        return Err(format!(
            "Archive manifest reports {expected_count} messages, but its database contains {actual_count}."
        ));
    }
    Ok(())
}

fn validate_database_attachment_references(
    database_path: &Path,
    payload_paths: &HashSet<String>,
) -> Result<(), String> {
    let connection =
        Connection::open_with_flags(database_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|error| format!("Could not inspect archive attachment references: {error}"))?;
    let mut stmt = connection
        .prepare("SELECT id, local_path, is_downloaded FROM attachments")
        .map_err(|error| format!("Could not inspect archive attachment references: {error}"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, i32>(2)? != 0,
            ))
        })
        .map_err(|error| format!("Could not inspect archive attachment references: {error}"))?;
    for row in rows {
        let (id, local_path, is_downloaded) = row
            .map_err(|error| format!("Could not inspect archive attachment references: {error}"))?;
        let Some(local_path) = local_path.filter(|path| !path.trim().is_empty()) else {
            if is_downloaded {
                return Err(format!(
                    "Downloaded archive attachment {id} has no stored path."
                ));
            }
            continue;
        };
        validate_archive_path(&local_path)?;
        if !local_path.starts_with(ATTACHMENTS_PREFIX) {
            return Err(format!(
                "Archive attachment {id} does not use a portable Attachments/ path."
            ));
        }
        if !payload_paths.contains(&local_path) {
            return Err(format!(
                "Archive attachment {id} points to a missing payload: {local_path}"
            ));
        }
    }
    Ok(())
}

/// Imports a validated archive additively into a disabled local archive
/// account. Source account credentials and app settings are never imported.
/// Deterministic message IDs make retries safe after an interrupted import.
pub fn import_cma_archive(
    database: &MailDatabase,
    archive_path: &Path,
) -> Result<CmaImportSummary, String> {
    let archive_summary = validate_cma_archive(archive_path)?;
    let staging_root = std::env::temp_dir().join(format!("cma-import-{}", Uuid::new_v4()));
    fs::create_dir(&staging_root)
        .map_err(|error| format!("Could not prepare archive import staging: {error}"))?;
    let _staging_guard = TemporaryDirectory(staging_root.clone());
    let manifest = extract_cma_archive(archive_path, &staging_root)?;
    if manifest.message_count != archive_summary.message_count {
        return Err("Archive message count changed while it was being imported.".to_string());
    }

    let source_database_path = staging_root.join(DATABASE_PATH);
    let source_database = MailDatabase::new(&source_database_path)
        .map_err(|error| format!("Could not open archived mail database: {error}"))?;
    let live_accounts = database
        .get_accounts()
        .map_err(|error| format!("Could not inspect destination accounts: {error}"))?;
    let archive_account = if let Some(account) = live_accounts
        .iter()
        .find(|account| account.provider_type == "local_archive")
    {
        account.clone()
    } else {
        let archive_id = Uuid::new_v4().to_string();
        let archive_email = if live_accounts
            .iter()
            .any(|account| account.email.trim().is_empty())
        {
            format!("local-archive-{}@invalid", Uuid::new_v4().simple())
        } else {
            String::new()
        };
        let account = AccountRecord {
            id: archive_id,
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
            created_at: Utc::now().timestamp_millis(),
        };
        database
            .insert_account(&account)
            .map_err(|error| format!("Could not create local archive account: {error}"))?;
        account
    };

    let source_tags = source_database
        .get_tags()
        .map_err(|error| format!("Could not inspect archive tags: {error}"))?;
    let destination_tags = database
        .get_tags()
        .map_err(|error| format!("Could not inspect destination tags: {error}"))?;
    let destination_tag_ids = destination_tags
        .iter()
        .map(|tag| tag.id.as_str())
        .collect::<HashSet<_>>();
    let mut tags_by_name: HashMap<String, String> = destination_tags
        .iter()
        .map(|tag| (tag.name.to_lowercase(), tag.id.clone()))
        .collect();
    let mut tag_id_map = HashMap::new();
    for tag in source_tags {
        let destination_id = if let Some(existing_id) = tags_by_name.get(&tag.name.to_lowercase()) {
            existing_id.clone()
        } else {
            let candidate_id = format!("cma-tag:{}", hex::encode(tag.id.as_bytes()));
            let imported_id = if destination_tag_ids.contains(candidate_id.as_str()) {
                format!("{candidate_id}:{}", Uuid::new_v4().simple())
            } else {
                candidate_id
            };
            let imported = TagRecord {
                id: imported_id,
                name: tag.name.clone(),
                color: tag.color.clone(),
                is_system: false,
            };
            database
                .save_tag(&imported)
                .map_err(|error| format!("Could not import archive tag {}: {error}", tag.name))?;
            tags_by_name.insert(tag.name.to_lowercase(), imported.id.clone());
            imported.id
        };
        tag_id_map.insert(tag.id, destination_id);
    }

    let mut destination_folders = database
        .get_folders(&archive_account.id)
        .map_err(|error| format!("Could not inspect local archive folders: {error}"))?;
    let mut folders_by_server_path: HashMap<String, String> = destination_folders
        .iter()
        .map(|folder| (folder.server_path.clone(), folder.id.clone()))
        .collect();
    let mut folder_id_map = HashMap::new();
    let source_accounts = source_database
        .get_accounts()
        .map_err(|error| format!("Could not inspect archived accounts: {error}"))?;
    let mut folders_imported = 0u32;
    for source_account in &source_accounts {
        let source_folders = source_database
            .get_folders(&source_account.id)
            .map_err(|error| format!("Could not read folders for archived account: {error}"))?;
        let source_label = if source_account.email.trim().is_empty() {
            source_account.display_name.trim()
        } else {
            source_account.email.trim()
        };
        let source_label = if source_label.is_empty() {
            "Archived account"
        } else {
            source_label
        };
        for source_folder in source_folders {
            let original_path = if source_folder.server_path.trim().is_empty() {
                source_folder.id.as_str()
            } else {
                source_folder.server_path.trim_matches('/')
            };
            let destination_path = format!(
                "cma/{}/{}",
                hex::encode(source_account.id.as_bytes()),
                original_path
            );
            let destination_id =
                if let Some(existing_id) = folders_by_server_path.get(&destination_path) {
                    existing_id.clone()
                } else {
                    let folder = FolderRecord {
                        id: Uuid::new_v4().to_string(),
                        account_id: archive_account.id.clone(),
                        name: format!("{source_label} / {}", source_folder.name),
                        server_path: destination_path.clone(),
                        folder_type: match source_folder.folder_type.as_str() {
                            "inbox" | "sent" | "drafts" | "archive" | "trash" | "spam" => {
                                source_folder.folder_type.clone()
                            }
                            _ => "custom".to_string(),
                        },
                        total_count: 0,
                        unread_count: 0,
                        parent_id: None,
                        is_favorite: false,
                        is_local_only: true,
                        sort_order: 0,
                    };
                    database
                        .insert_folder(&folder)
                        .map_err(|error| format!("Could not import archive folder: {error}"))?;
                    folders_by_server_path.insert(destination_path, folder.id.clone());
                    destination_folders.push(folder.clone());
                    folders_imported += 1;
                    folder.id
                };
            folder_id_map.insert(
                source_folder_key(&source_account.id, &source_folder.id),
                destination_id,
            );
        }
    }

    const PAGE_SIZE: u32 = 200;
    let mut messages_imported = 0u64;
    let mut messages_skipped = 0u64;
    let mut attachments_imported = 0u64;
    let import_id = Uuid::new_v4().simple().to_string();
    let final_attachment_root = database
        .storage_dir()
        .join("Attachments")
        .join("Archives")
        .join(&import_id);

    for source_account in &source_accounts {
        for source_folder in source_database
            .get_folders(&source_account.id)
            .map_err(|error| format!("Could not read archived folders: {error}"))?
        {
            let Some(destination_folder_id) =
                folder_id_map.get(&source_folder_key(&source_account.id, &source_folder.id))
            else {
                continue;
            };
            let mut offset = 0u32;
            loop {
                let mut page = source_database
                    .get_messages(&source_folder.id, PAGE_SIZE, offset)
                    .map_err(|error| format!("Could not read archived messages: {error}"))?;
                if page.is_empty() {
                    break;
                }
                offset = offset.saturating_add(page.len() as u32);
                let mut new_messages = Vec::with_capacity(page.len());
                let mut message_tags = Vec::new();
                let mut batch_created_files = CreatedFilesGuard::default();
                let mut batch_attachment_count = 0u64;

                for mut message in page.drain(..) {
                    let source_message_id = message.id.clone();
                    let destination_message_id = format!(
                        "cma:{}:{}",
                        hex::encode(source_account.id.as_bytes()),
                        hex::encode(source_message_id.as_bytes())
                    );
                    if database
                        .message_exists(&destination_message_id)
                        .map_err(|error| {
                            format!("Could not check for imported message duplicates: {error}")
                        })?
                    {
                        messages_skipped += 1;
                        continue;
                    }

                    let mapped_tags = message
                        .tag_ids
                        .iter()
                        .filter_map(|tag_id| tag_id_map.get(tag_id).cloned())
                        .collect::<Vec<_>>();
                    message.id = destination_message_id.clone();
                    message.account_id = archive_account.id.clone();
                    message.folder_id = destination_folder_id.clone();
                    message.server_uidl = None;
                    for attachment in &mut message.attachments {
                        let original_attachment_id = attachment.id.clone();
                        attachment.id = format!(
                            "cma-att:{}:{}:{}",
                            hex::encode(source_account.id.as_bytes()),
                            hex::encode(source_message_id.as_bytes()),
                            hex::encode(original_attachment_id.as_bytes())
                        );
                        attachment.message_id = destination_message_id.clone();
                        if let Some(stored_path) = attachment.local_path.as_deref() {
                            validate_archive_path(stored_path)?;
                            if !stored_path.starts_with(ATTACHMENTS_PREFIX) {
                                return Err(format!(
                                    "Archived attachment {} has a non-portable path.",
                                    attachment.id
                                ));
                            }
                            let source_path = staging_root.join(stored_path);
                            let source_path = fs::canonicalize(&source_path).map_err(|error| {
                                format!("Could not resolve archived attachment: {error}")
                            })?;
                            let staged_attachments = fs::canonicalize(
                                staging_root.join("Attachments"),
                            )
                            .map_err(|error| {
                                format!("Could not resolve staged attachments: {error}")
                            })?;
                            if !source_path.starts_with(&staged_attachments) {
                                return Err(
                                    "Archived attachment resolves outside its payload folder."
                                        .to_string(),
                                );
                            }
                            let relative_target =
                                PathBuf::from(hex::encode(source_account.id.as_bytes()))
                                    .join(hex::encode(source_message_id.as_bytes()))
                                    .join(format!(
                                        "{}.bin",
                                        hex::encode(original_attachment_id.as_bytes())
                                    ));
                            let destination_path = final_attachment_root.join(&relative_target);
                            let destination_parent =
                                destination_path.parent().ok_or_else(|| {
                                    "Invalid imported attachment destination.".to_string()
                                })?;
                            fs::create_dir_all(destination_parent).map_err(|error| {
                                format!("Could not prepare imported attachment: {error}")
                            })?;
                            let mut input = File::open(&source_path).map_err(|error| {
                                format!("Could not open archived attachment: {error}")
                            })?;
                            let mut output = OpenOptions::new()
                                .write(true)
                                .create_new(true)
                                .open(&destination_path)
                                .map_err(|error| {
                                    format!("Could not save imported attachment: {error}")
                                })?;
                            batch_created_files.push(destination_path.clone());
                            std::io::copy(&mut input, &mut output)
                                .and_then(|_| output.sync_all())
                                .map_err(|error| {
                                    format!("Could not copy imported attachment: {error}")
                                })?;
                            attachment.local_path =
                                Some(destination_path.to_string_lossy().to_string());
                            if attachment.is_downloaded {
                                batch_attachment_count += 1;
                            }
                        } else if attachment.is_downloaded {
                            return Err(format!(
                                "Downloaded archived attachment {} is missing its payload path.",
                                attachment.id
                            ));
                        }
                    }
                    message_tags.push((destination_message_id, mapped_tags));
                    message.tag_ids.clear();
                    new_messages.push(message);
                }

                if !new_messages.is_empty() {
                    database.save_messages_batch(&new_messages).map_err(|error| {
                        format!(
                            "Archive import stopped after {messages_imported} messages; retrying is safe: {error}"
                        )
                    })?;
                    batch_created_files.commit();
                    messages_imported += new_messages.len() as u64;
                    attachments_imported += batch_attachment_count;
                    for (message_id, tags) in message_tags {
                        for tag_id in tags {
                            database
                                .toggle_message_tag(&message_id, &tag_id)
                                .map_err(|error| {
                                    format!("Could not restore message tags: {error}")
                                })?;
                        }
                    }
                }
                if page_len_exhausted(offset, PAGE_SIZE) {
                    break;
                }
            }
        }
    }

    Ok(CmaImportSummary {
        format_version: manifest.format_version,
        created_at_utc: manifest.created_at_utc,
        folders_imported,
        messages_imported,
        messages_skipped,
        attachments_imported,
    })
}

fn page_len_exhausted(offset: u32, page_size: u32) -> bool {
    offset == 0 || offset % page_size != 0
}

fn source_folder_key(account_id: &str, folder_id: &str) -> String {
    format!("{account_id}\0{folder_id}")
}

fn extract_cma_archive(archive_path: &Path, root: &Path) -> Result<CmaManifest, String> {
    let mut input = File::open(archive_path)
        .map_err(|error| format!("Could not reopen archive for import: {error}"))?;
    let mut manifest_bytes = None;
    let mut manifest_crc = None;
    let mut manifest: Option<CmaManifest> = None;
    let mut expected_files = HashMap::new();
    let mut extracted_files = HashSet::new();
    let mut first_entry = true;

    loop {
        let mut header = [0u8; BLOCK];
        input
            .read_exact(&mut header)
            .map_err(|error| format!("Archive was truncated during import: {error}"))?;
        if header.iter().all(|byte| *byte == 0) {
            let mut second = [0u8; BLOCK];
            input
                .read_exact(&mut second)
                .map_err(|_| "Archive has an incomplete end marker.".to_string())?;
            if second.iter().any(|byte| *byte != 0) {
                return Err("Archive has an invalid end marker.".to_string());
            }
            break;
        }
        validate_tar_header(&header)?;
        let archive_entry = tar_path(&header)?;
        validate_archive_path(&archive_entry)?;
        if first_entry && archive_entry != MANIFEST_PATH {
            return Err("The archive manifest must be the first entry.".to_string());
        }
        first_entry = false;
        if extracted_files.contains(&archive_entry)
            || archive_entry == MANIFEST_PATH && manifest_bytes.is_some()
            || archive_entry == MANIFEST_CRC_PATH && manifest_crc.is_some()
        {
            return Err(format!(
                "Archive contains a duplicate entry: {archive_entry}"
            ));
        }
        let size = parse_octal(&header[124..136])?;
        if archive_entry == MANIFEST_PATH && size > MAX_MANIFEST_BYTES {
            return Err("Archive manifest exceeds the supported size limit.".to_string());
        }
        if archive_entry == MANIFEST_CRC_PATH && size > 64 {
            return Err("Archive manifest checksum entry is too large.".to_string());
        }

        let mut manifest_buffer =
            if archive_entry == MANIFEST_PATH || archive_entry == MANIFEST_CRC_PATH {
                Some(Vec::with_capacity(size as usize))
            } else {
                None
            };
        let mut output = if manifest_buffer.is_none() {
            let manifest = manifest
                .as_ref()
                .ok_or_else(|| "Archive manifest is missing.".to_string())?;
            let record = manifest
                .files
                .iter()
                .find(|record| record.path == archive_entry)
                .ok_or_else(|| format!("Archive contains an unlisted payload: {archive_entry}"))?;
            if record.size_bytes != size {
                return Err(format!("Archive payload size changed: {archive_entry}"));
            }
            let target = root.join(&archive_entry);
            fs::create_dir_all(
                target
                    .parent()
                    .ok_or_else(|| "Invalid archive payload path.".to_string())?,
            )
            .map_err(|error| format!("Could not create archive staging folder: {error}"))?;
            Some((
                record.crc32.to_ascii_lowercase(),
                OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(target)
                    .map_err(|error| {
                        format!("Could not stage archive payload {archive_entry}: {error}")
                    })?,
            ))
        } else {
            None
        };

        if archive_entry != MANIFEST_PATH
            && archive_entry != MANIFEST_CRC_PATH
            && archive_entry != DATABASE_PATH
            && !archive_entry.starts_with(ATTACHMENTS_PREFIX)
        {
            return Err(format!(
                "Archive contains an unsupported payload path: {archive_entry}"
            ));
        }

        let mut hasher = Hasher::new();
        let mut remaining = size;
        let mut buffer = [0u8; 64 * 1024];
        while remaining > 0 {
            let count = remaining.min(buffer.len() as u64) as usize;
            input
                .read_exact(&mut buffer[..count])
                .map_err(|error| format!("Archive payload is truncated: {error}"))?;
            hasher.update(&buffer[..count]);
            if let Some(bytes) = manifest_buffer.as_mut() {
                bytes.extend_from_slice(&buffer[..count]);
            }
            if let Some((_, file)) = output.as_mut() {
                file.write_all(&buffer[..count])
                    .map_err(|error| format!("Could not write staged archive payload: {error}"))?;
            }
            remaining -= count as u64;
        }
        let actual_crc = format!("{:08x}", hasher.finalize());
        if let Some((expected_crc, file)) = output.as_mut() {
            file.flush()
                .and_then(|_| file.sync_all())
                .map_err(|error| format!("Could not finalize staged archive payload: {error}"))?;
            if actual_crc != *expected_crc {
                return Err(format!(
                    "Archive payload checksum does not match: {archive_entry}"
                ));
            }
            extracted_files.insert(archive_entry.clone());
        }
        match archive_entry.as_str() {
            MANIFEST_PATH => {
                let bytes = manifest_buffer.take().unwrap_or_default();
                let parsed: CmaManifest = serde_json::from_slice(&bytes)
                    .map_err(|error| format!("Archive manifest is invalid: {error}"))?;
                validate_manifest(&parsed)?;
                expected_files = parsed
                    .files
                    .iter()
                    .map(|record| (record.path.clone(), record.clone()))
                    .collect();
                manifest = Some(parsed);
                manifest_bytes = Some(bytes);
            }
            MANIFEST_CRC_PATH => manifest_crc = manifest_buffer,
            _ => {}
        }

        let padding = ((BLOCK as u64 - (size % BLOCK as u64)) % BLOCK as u64) as usize;
        if padding > 0 {
            let mut padding_bytes = vec![0u8; padding];
            input
                .read_exact(&mut padding_bytes)
                .map_err(|error| format!("Archive payload padding is truncated: {error}"))?;
            if padding_bytes.iter().any(|byte| *byte != 0) {
                return Err("Archive contains invalid nonzero padding.".to_string());
            }
        }
    }

    let manifest_bytes =
        manifest_bytes.ok_or_else(|| "Archive manifest is missing.".to_string())?;
    let manifest_crc =
        manifest_crc.ok_or_else(|| "Archive manifest checksum is missing.".to_string())?;
    let manifest_crc = std::str::from_utf8(&manifest_crc)
        .map_err(|_| "Archive manifest checksum is not UTF-8.".to_string())?
        .trim()
        .to_ascii_lowercase();
    if manifest_crc != format!("{:08x}", crc32_bytes(&manifest_bytes)) {
        return Err("Archive manifest checksum does not match.".to_string());
    }
    let expected_paths = expected_files.keys().cloned().collect::<HashSet<_>>();
    if extracted_files != expected_paths {
        return Err("Archive payload entries do not match the manifest.".to_string());
    }
    let manifest = manifest.ok_or_else(|| "Archive manifest is missing.".to_string())?;
    let database_path = root.join(DATABASE_PATH);
    let integrity = Connection::open_with_flags(&database_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .and_then(|connection| {
            connection.query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0))
        })
        .map_err(|error| {
            format!("Imported archive database failed integrity verification: {error}")
        })?;
    if integrity != "ok" {
        return Err(format!(
            "Imported archive database integrity check failed: {integrity}"
        ));
    }
    validate_database_message_count(&database_path, manifest.message_count)?;
    validate_database_attachment_references(&database_path, &expected_paths)?;
    Ok(manifest)
}

fn validate_manifest(manifest: &CmaManifest) -> Result<(), String> {
    if manifest.format != FORMAT_ID || manifest.format_version != FORMAT_VERSION {
        return Err(format!(
            "Unsupported archive format or version: {} v{}",
            manifest.format, manifest.format_version
        ));
    }
    if manifest.database_path != DATABASE_PATH {
        return Err("Archive manifest points to an unexpected database path.".to_string());
    }
    let mut paths = HashSet::new();
    for record in &manifest.files {
        validate_archive_path(&record.path)?;
        if record.path != DATABASE_PATH && !record.path.starts_with(ATTACHMENTS_PREFIX) {
            return Err(format!(
                "Manifest contains an unsupported path: {}",
                record.path
            ));
        }
        if record.crc32.len() != 8 || !record.crc32.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(format!(
                "Manifest contains an invalid CRC-32 for {}.",
                record.path
            ));
        }
        if !paths.insert(record.path.as_str()) {
            return Err(format!(
                "Manifest contains a duplicate path: {}",
                record.path
            ));
        }
    }
    if !paths.contains(DATABASE_PATH) {
        return Err("Archive manifest does not list the database snapshot.".to_string());
    }
    Ok(())
}

fn collect_attachment_files(
    root: &Path,
    current: &Path,
    output: &mut Vec<(String, PathBuf)>,
) -> Result<(), String> {
    let mut entries = fs::read_dir(current)
        .map_err(|error| format!("Could not read attachments folder: {error}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("Could not list attachments folder: {error}"))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| format!("Could not inspect attachment {}: {error}", path.display()))?;
        if metadata.file_type().is_symlink() {
            return Err(format!(
                "Symbolic links are not included in archives: {}",
                path.display()
            ));
        }
        if metadata.is_dir() {
            collect_attachment_files(root, &path, output)?;
        } else if metadata.is_file() {
            let relative = path
                .strip_prefix(root)
                .map_err(|error| format!("Invalid attachment path: {error}"))?;
            let relative = relative
                .to_str()
                .ok_or_else(|| format!("Attachment path is not valid Unicode: {}", path.display()))?
                .replace('\\', "/");
            output.push((format!("{ATTACHMENTS_PREFIX}{relative}"), path));
        }
    }
    Ok(())
}

fn crc32_file(path: &Path) -> Result<String, String> {
    let mut file = File::open(path)
        .map_err(|error| format!("Could not read archive payload {}: {error}", path.display()))?;
    let mut hasher = Hasher::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|error| format!("Could not checksum {}: {error}", path.display()))?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(format!("{:08x}", hasher.finalize()))
}

fn crc32_bytes(bytes: &[u8]) -> u32 {
    let mut hasher = Hasher::new();
    hasher.update(bytes);
    hasher.finalize()
}

fn write_tar_file(
    output: &mut File,
    archive_path: &str,
    source: &Path,
    expected: &CmaFileRecord,
) -> Result<(), String> {
    let metadata = fs::metadata(source)
        .map_err(|error| format!("Could not inspect {}: {error}", source.display()))?;
    if metadata.len() != expected.size_bytes {
        return Err(format!(
            "Archive payload changed during export: {archive_path}"
        ));
    }
    let header = tar_header(archive_path, expected.size_bytes)?;
    output
        .write_all(&header)
        .map_err(|error| format!("Could not write archive header: {error}"))?;
    let mut input = File::open(source)
        .map_err(|error| format!("Could not open {}: {error}", source.display()))?;
    let mut hasher = Hasher::new();
    let mut written = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = input
            .read(&mut buffer)
            .map_err(|error| format!("Could not read {}: {error}", source.display()))?;
        if count == 0 {
            break;
        }
        written += count as u64;
        hasher.update(&buffer[..count]);
        output
            .write_all(&buffer[..count])
            .map_err(|error| format!("Could not write {archive_path}: {error}"))?;
    }
    if written != expected.size_bytes || format!("{:08x}", hasher.finalize()) != expected.crc32 {
        return Err(format!(
            "Archive payload changed during export: {archive_path}"
        ));
    }
    write_padding(output, expected.size_bytes)
}

fn write_tar_bytes(output: &mut File, archive_path: &str, bytes: &[u8]) -> Result<(), String> {
    output
        .write_all(&tar_header(archive_path, bytes.len() as u64)?)
        .and_then(|_| output.write_all(bytes))
        .map_err(|error| format!("Could not write archive entry {archive_path}: {error}"))?;
    write_padding(output, bytes.len() as u64)
}

fn write_padding(output: &mut File, size: u64) -> Result<(), String> {
    let padding = ((BLOCK as u64 - (size % BLOCK as u64)) % BLOCK as u64) as usize;
    if padding > 0 {
        output
            .write_all(&[0u8; BLOCK][..padding])
            .map_err(|error| format!("Could not pad archive entry: {error}"))?;
    }
    Ok(())
}

fn tar_header(path: &str, size: u64) -> Result<[u8; BLOCK], String> {
    validate_archive_path(path)?;
    let mut header = [0u8; BLOCK];
    let (name, prefix) = split_tar_path(path)?;
    write_text(&mut header[0..100], name, "entry name")?;
    write_octal(&mut header[100..108], 0o644, "file mode")?;
    write_octal(&mut header[108..116], 0, "owner id")?;
    write_octal(&mut header[116..124], 0, "group id")?;
    write_octal(&mut header[124..136], size, "entry size")?;
    write_octal(&mut header[136..148], 0, "modified time")?;
    header[148..156].fill(b' ');
    header[156] = b'0';
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    if let Some(prefix) = prefix {
        write_text(&mut header[345..500], prefix, "entry prefix")?;
    }
    let checksum: u64 = header.iter().map(|byte| *byte as u64).sum();
    let checksum_text = format!("{checksum:06o}");
    header[148..154].copy_from_slice(checksum_text.as_bytes());
    header[154] = 0;
    header[155] = b' ';
    Ok(header)
}

fn split_tar_path(path: &str) -> Result<(&str, Option<&str>), String> {
    if path.len() <= 100 {
        return Ok((path, None));
    }
    for (index, _) in path.char_indices().rev() {
        if path.as_bytes()[index] == b'/' && index <= 155 && path.len() - index - 1 <= 100 {
            let (prefix, name) = path.split_at(index);
            return Ok((&name[1..], Some(prefix)));
        }
    }
    Err(format!(
        "Archive path is too long for the version 1 format: {path}"
    ))
}

fn write_text(field: &mut [u8], text: &str, label: &str) -> Result<(), String> {
    if text.as_bytes().len() > field.len() {
        return Err(format!("Archive {label} is too long."));
    }
    field[..text.len()].copy_from_slice(text.as_bytes());
    Ok(())
}

fn write_octal(field: &mut [u8], value: u64, label: &str) -> Result<(), String> {
    let width = field.len() - 1;
    let encoded = format!("{value:0width$o}");
    if encoded.len() > width {
        return Err(format!("Archive {label} exceeds the version 1 size limit."));
    }
    field.fill(b'0');
    field[..encoded.len()].copy_from_slice(encoded.as_bytes());
    field[field.len() - 1] = 0;
    Ok(())
}

fn validate_tar_header(header: &[u8; BLOCK]) -> Result<(), String> {
    if &header[257..263] != b"ustar\0" || &header[263..265] != b"00" {
        return Err("Archive contains an unsupported TAR header format.".to_string());
    }
    if header[156] != b'0' && header[156] != 0 {
        return Err("Archive contains a non-file TAR entry.".to_string());
    }
    let expected = parse_octal(&header[148..154])?;
    let actual: u64 = header
        .iter()
        .enumerate()
        .map(|(index, byte)| {
            if (148..156).contains(&index) {
                b' ' as u64
            } else {
                *byte as u64
            }
        })
        .sum();
    if expected != actual {
        return Err("Archive TAR header checksum does not match.".to_string());
    }
    Ok(())
}

fn tar_path(header: &[u8; BLOCK]) -> Result<String, String> {
    let name = read_text_field(&header[0..100])?;
    let prefix = read_text_field(&header[345..500])?;
    let path = if prefix.is_empty() {
        name
    } else {
        format!("{prefix}/{name}")
    };
    if path.is_empty() {
        return Err("Archive contains an empty path.".to_string());
    }
    Ok(path)
}

fn read_text_field(field: &[u8]) -> Result<String, String> {
    let end = field
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(field.len());
    std::str::from_utf8(&field[..end])
        .map(str::to_string)
        .map_err(|_| "Archive path is not valid UTF-8.".to_string())
}

fn parse_octal(field: &[u8]) -> Result<u64, String> {
    let value = field
        .iter()
        .copied()
        .take_while(|byte| *byte != 0 && *byte != b' ')
        .filter(|byte| *byte != b' ')
        .collect::<Vec<_>>();
    if value.is_empty() {
        return Ok(0);
    }
    let text = std::str::from_utf8(&value)
        .map_err(|_| "Archive contains an invalid numeric header field.".to_string())?;
    u64::from_str_radix(text, 8)
        .map_err(|_| "Archive contains an invalid numeric header field.".to_string())
}

fn validate_archive_path(path: &str) -> Result<(), String> {
    if path.contains('\\') || path.starts_with('/') || path.contains(':') {
        return Err(format!("Archive contains an unsafe path: {path}"));
    }
    for component in Path::new(path).components() {
        match component {
            Component::Normal(_) => {}
            _ => return Err(format!("Archive contains an unsafe path: {path}")),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::models::{AttachmentRecord, MessageRecord};
    use std::io::{Seek, SeekFrom};

    fn temp_dir() -> PathBuf {
        let path = std::env::temp_dir().join(format!("cma-test-{}", Uuid::new_v4()));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn add_message_with_attachment(database: &MailDatabase, root: &Path, local_path: &Path) {
        let connection = Connection::open(root.join(DATABASE_PATH)).unwrap();
        connection
            .execute(
                "INSERT INTO accounts (
                id, email, display_name, provider_type, imap_host, imap_port, imap_ssl,
                smtp_host, smtp_port, smtp_ssl, created_at
             ) VALUES ('account-1', 'test@example.com', 'Test', 'imap', 'localhost', 993, 1,
                       'localhost', 465, 1, 0)",
                [],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO folders (id, account_id, name, server_path, folder_type)
             VALUES ('folder-1', 'account-1', 'Inbox', 'INBOX', 'inbox')",
                [],
            )
            .unwrap();
        drop(connection);

        database
            .save_messages_batch(&[MessageRecord {
                id: "message-1".to_string(),
                account_id: "account-1".to_string(),
                folder_id: "folder-1".to_string(),
                server_uid: 1,
                server_uidl: None,
                sender_name: "Sender".to_string(),
                sender_address: "sender@example.com".to_string(),
                to_recipients: vec!["test@example.com".to_string()],
                cc_recipients: vec![],
                bcc_recipients: vec![],
                subject: "Archive path test".to_string(),
                snippet: "Attachment path test".to_string(),
                body_text: "Test body".to_string(),
                body_html: None,
                timestamp: 1,
                is_read: false,
                is_starred: true,
                is_important: false,
                is_draft: false,
                has_attachments: true,
                size_bytes: 15,
                attachments: vec![],
                tag_ids: vec![],
            }])
            .unwrap();
        database
            .save_attachments_batch(&[AttachmentRecord {
                id: "attachment-1".to_string(),
                message_id: "message-1".to_string(),
                filename: "report.txt".to_string(),
                content_type: "text/plain".to_string(),
                size_bytes: 15,
                local_path: Some(local_path.to_string_lossy().to_string()),
                is_downloaded: true,
            }])
            .unwrap();
        database
            .save_tag(&TagRecord {
                id: "tag-vip".to_string(),
                name: "VIP".to_string(),
                color: "#6750A4".to_string(),
                is_system: false,
            })
            .unwrap();
        database.toggle_message_tag("message-1", "tag-vip").unwrap();
    }

    fn read_tar_payload(path: &Path, wanted: &str) -> Vec<u8> {
        let mut input = File::open(path).unwrap();
        loop {
            let mut header = [0u8; BLOCK];
            input.read_exact(&mut header).unwrap();
            if header.iter().all(|byte| *byte == 0) {
                panic!("payload {wanted} not found");
            }
            let entry_path = tar_path(&header).unwrap();
            let size = parse_octal(&header[124..136]).unwrap();
            if entry_path == wanted {
                let mut payload = vec![0; size as usize];
                input.read_exact(&mut payload).unwrap();
                return payload;
            }
            let padded_size = (size + BLOCK as u64 - 1) / BLOCK as u64 * BLOCK as u64;
            input.seek(SeekFrom::Current(padded_size as i64)).unwrap();
        }
    }

    #[test]
    fn creates_and_validates_a_versioned_archive_with_attachments() {
        let root = temp_dir();
        let database_path = root.join("Data/celestial_mail.db");
        fs::create_dir_all(database_path.parent().unwrap()).unwrap();
        let database = MailDatabase::new(&database_path).unwrap();
        fs::create_dir_all(root.join("Attachments/nested")).unwrap();
        fs::write(
            root.join("Attachments/nested/report.txt"),
            b"mail attachment",
        )
        .unwrap();
        add_message_with_attachment(
            &database,
            &root,
            &root.join("Attachments/nested/report.txt"),
        );
        let archive_path = root.join("Exports/mail.cma");

        let summary = create_cma_archive(&database, &archive_path).unwrap();
        assert!(archive_path.exists());
        assert_eq!(summary.format_version, FORMAT_VERSION);
        assert_eq!(summary.message_count, 1);
        assert_eq!(summary.file_count, 2);

        let validated = validate_cma_archive(&archive_path).unwrap();
        assert_eq!(validated.file_count, summary.file_count);
        assert_eq!(validated.total_bytes, summary.total_bytes);
        assert_eq!(validated.created_at_utc, summary.created_at_utc);
        let embedded_database = root.join("embedded.db");
        fs::write(
            &embedded_database,
            read_tar_payload(&archive_path, DATABASE_PATH),
        )
        .unwrap();
        let embedded = Connection::open(embedded_database).unwrap();
        let stored_path: String = embedded
            .query_row(
                "SELECT local_path FROM attachments WHERE id = 'attachment-1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(stored_path, "Attachments/nested/report.txt");
        assert!(!stored_path.contains(root.to_string_lossy().as_ref()));
        drop(embedded);

        let imported_root = temp_dir();
        let imported_database_path = imported_root.join("Data/celestial_mail.db");
        fs::create_dir_all(imported_database_path.parent().unwrap()).unwrap();
        let imported_database = MailDatabase::new(&imported_database_path).unwrap();
        let import_summary = import_cma_archive(&imported_database, &archive_path).unwrap();
        assert_eq!(import_summary.messages_imported, 1);
        assert_eq!(import_summary.messages_skipped, 0);
        assert_eq!(import_summary.folders_imported, 1);
        assert_eq!(import_summary.attachments_imported, 1);
        let archive_account = imported_database
            .get_accounts()
            .unwrap()
            .into_iter()
            .find(|account| account.provider_type == "local_archive")
            .unwrap();
        let imported_messages = imported_database.get_messages("ALL", 10, 0).unwrap();
        assert_eq!(imported_messages.len(), 1);
        assert_eq!(imported_messages[0].account_id, archive_account.id);
        assert_eq!(imported_messages[0].subject, "Archive path test");
        assert!(imported_messages[0].is_starred);
        assert_eq!(imported_messages[0].tag_ids.len(), 1);
        let imported_tag = imported_database.get_tags().unwrap();
        assert!(imported_tag.iter().any(|tag| tag.name == "VIP"));
        let imported_attachment = &imported_messages[0].attachments[0];
        let imported_attachment_path = imported_attachment.local_path.as_ref().unwrap();
        assert!(Path::new(imported_attachment_path).is_file());
        assert_eq!(
            fs::read(imported_attachment_path).unwrap(),
            b"mail attachment"
        );

        let retry_summary = import_cma_archive(&imported_database, &archive_path).unwrap();
        assert_eq!(retry_summary.messages_imported, 0);
        assert_eq!(retry_summary.messages_skipped, 1);
        assert_eq!(retry_summary.folders_imported, 0);

        drop(imported_database);
        fs::remove_dir_all(imported_root).unwrap();
        drop(database);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_corrupted_archive_payloads() {
        let root = temp_dir();
        let database_path = root.join("Data/celestial_mail.db");
        fs::create_dir_all(database_path.parent().unwrap()).unwrap();
        let database = MailDatabase::new(&database_path).unwrap();
        let archive_path = root.join("mail.cma");
        create_cma_archive(&database, &archive_path).unwrap();

        let mut bytes = fs::read(&archive_path).unwrap();
        let payload_position = bytes
            .windows(DATABASE_PATH.len())
            .position(|window| window == DATABASE_PATH.as_bytes())
            .unwrap();
        bytes[payload_position + DATABASE_PATH.len() + BLOCK] ^= 0x20;
        fs::write(&archive_path, bytes).unwrap();
        assert!(validate_cma_archive(&archive_path).is_err());
        drop(database);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_non_cma_destination_extensions() {
        let root = temp_dir();
        let database_path = root.join("Data/celestial_mail.db");
        fs::create_dir_all(database_path.parent().unwrap()).unwrap();
        let database = MailDatabase::new(&database_path).unwrap();
        assert!(create_cma_archive(&database, &root.join("mail.db")).is_err());
        drop(database);
        fs::remove_dir_all(root).unwrap();
    }
}
