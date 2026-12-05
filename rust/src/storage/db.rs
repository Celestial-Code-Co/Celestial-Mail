use crate::storage::models::*;
use rusqlite::{backup::Progress, params, Connection, DatabaseName, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct MailDatabase {
    conn: Arc<Mutex<Connection>>,
    storage_dir: PathBuf,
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

        // Performance tuning for massive mail volume
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA cache_size = -64000;
             PRAGMA temp_store = MEMORY;",
        )?;

        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
            storage_dir,
        };
        db.run_migrations()?;
        Ok(db)
    }

    pub fn storage_dir(&self) -> &Path {
        &self.storage_dir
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
        let mut conn = self.conn.lock().unwrap();
        conn.restore(DatabaseName::Main, source, None::<fn(Progress)>)
    }

    pub fn integrity_check(&self) -> Result<String> {
        let conn = self.conn.lock().unwrap();
        conn.query_row("PRAGMA integrity_check", [], |row| row.get(0))
    }

    pub fn message_count(&self) -> Result<u64> {
        let conn = self.conn.lock().unwrap();
        conn.query_row("SELECT COUNT(*) FROM messages", [], |row| row.get(0))
    }

    pub fn message_exists(&self, message_id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM messages WHERE id = ?1)",
            params![message_id],
            |row| row.get(0),
        )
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

        // Indexes on messages & attachments (safe after migration)
        conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_messages_folder_time ON messages(folder_id, timestamp DESC);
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
        conn.execute_batch("PRAGMA user_version = 4;")?;

        Ok(())
    }

    pub fn insert_account(&self, acc: &AccountRecord) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO accounts (
                id, email, display_name, provider_type, incoming_protocol, auth_mode,
                imap_host, imap_port, imap_ssl, smtp_host, smtp_port, smtp_ssl,
                is_active, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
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
                acc.created_at
            ],
        )?;
        conn.execute(
            "INSERT OR IGNORE INTO account_sync_status (account_id, last_sync_time, sync_status)
             VALUES (?1, 0, 'not_connected')",
            params![acc.id],
        )?;
        Ok(())
    }

    pub fn get_accounts(&self) -> Result<Vec<AccountRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, email, display_name, provider_type, incoming_protocol, auth_mode,
                    imap_host, imap_port, imap_ssl, smtp_host, smtp_port, smtp_ssl,
                    is_active, created_at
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
                    is_active, created_at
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
            })
        })?;

        match iter.next() {
            Some(res) => Ok(Some(res?)),
            None => Ok(None),
        }
    }

    pub fn delete_account(&self, account_id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM settings WHERE key = ?1",
            params![format!("account_auto_sync.{}", account_id)],
        )?;
        conn.execute("DELETE FROM accounts WHERE id = ?1", params![account_id])?;
        Ok(())
    }

    pub fn update_account_sync_status(&self, status: &AccountSyncStatusRecord) -> Result<()> {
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
        Ok(())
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
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO folders (id, account_id, name, server_path, folder_type, total_count, unread_count)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET
               name = excluded.name,
               server_path = excluded.server_path,
               folder_type = excluded.folder_type",
            params![
                folder.id, folder.account_id, folder.name, folder.server_path,
                folder.folder_type, folder.total_count, folder.unread_count
            ],
        )?;
        Ok(())
    }

    pub fn ensure_account_folder(
        &self,
        account_id: &str,
        folder_type: &str,
        default_name: &str,
        default_server_path: &str,
    ) -> Result<String> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT id FROM folders WHERE account_id = ?1 AND folder_type = ?2 LIMIT 1")?;
        let existing: Option<String> = stmt
            .query_row(params![account_id, folder_type], |r| r.get(0))
            .ok();
        if let Some(id) = existing {
            return Ok(id);
        }

        let new_id = format!("fld_{}_{}", account_id, folder_type);
        conn.execute(
            "INSERT OR IGNORE INTO folders (id, account_id, name, server_path, folder_type, total_count, unread_count)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, 0)",
            params![new_id, account_id, default_name, default_server_path, folder_type],
        )?;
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
        if messages.is_empty() {
            return Ok((0, 0));
        }

        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;

        let mut inserted: u32 = 0;
        let mut updated: u32 = 0;

        {
            let mut exists_stmt = tx.prepare_cached("SELECT 1 FROM messages WHERE id = ?1")?;
            let mut upsert_stmt = tx.prepare_cached(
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
                    has_attachments = excluded.has_attachments,
                    size_bytes = excluded.size_bytes"
            )?;

            let mut att_stmt = tx.prepare_cached(
                "INSERT OR IGNORE INTO attachments (id, message_id, filename, content_type, size_bytes, local_path, is_downloaded)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)"
            )?;

            let mut fts_del = tx.prepare_cached("DELETE FROM messages_fts WHERE id = ?1")?;
            let mut fts_ins = tx.prepare_cached(
                "INSERT INTO messages_fts (id, subject, snippet, body_text, sender_name, sender_address)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)"
            )?;

            for msg in messages {
                let already_exists = exists_stmt.exists(params![msg.id])?;
                let to_json = serde_json::to_string(&msg.to_recipients).unwrap_or_default();
                let cc_json = serde_json::to_string(&msg.cc_recipients).unwrap_or_default();
                let bcc_json = serde_json::to_string(&msg.bcc_recipients).unwrap_or_default();

                upsert_stmt.execute(params![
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
                ])?;

                for att in &msg.attachments {
                    att_stmt.execute(params![
                        att.id,
                        att.message_id,
                        att.filename,
                        att.content_type,
                        att.size_bytes as i64,
                        att.local_path,
                        att.is_downloaded as i32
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
        }

        tx.commit()?;
        Ok((inserted, updated))
    }

    pub fn save_attachments_batch(&self, attachments: &[AttachmentRecord]) -> Result<()> {
        if attachments.is_empty() {
            return Ok(());
        }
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

    pub fn get_messages(
        &self,
        filter_id: &str,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<MessageRecord>> {
        let conn = self.conn.lock().unwrap();

        let base_select = "SELECT m.id, m.account_id, m.folder_id, m.server_uid, m.server_uidl, m.sender_name, m.sender_address,
                                  m.to_recipients, m.cc_recipients, m.bcc_recipients, m.subject, m.snippet,
                                  m.body_text, m.body_html, m.timestamp, m.is_read, m.is_starred, m.is_important,
                                  m.is_draft, m.has_attachments, m.size_bytes
                           FROM messages m
                           LEFT JOIN folders f ON f.id = m.folder_id ";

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
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE messages SET is_read = ?1 WHERE id = ?2",
            params![is_read as i32, message_id],
        )?;
        Ok(())
    }

    pub fn set_starred(&self, message_id: &str, is_starred: bool) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE messages SET is_starred = ?1 WHERE id = ?2",
            params![is_starred as i32, message_id],
        )?;
        Ok(())
    }

    pub fn set_important(&self, message_id: &str, is_important: bool) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE messages SET is_important = ?1 WHERE id = ?2",
            params![is_important as i32, message_id],
        )?;
        Ok(())
    }

    /// Moves a message to either an explicit folder ID or a unified folder token (e.g. `uf_trash`, `uf_archive`).
    pub fn move_message(&self, message_id: &str, target_folder_id: &str) -> Result<String> {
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

        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE messages SET folder_id = ?1 WHERE id = ?2",
            params![resolved_folder, message_id],
        )?;
        Ok(resolved_folder)
    }

    pub fn delete_message(&self, message_id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM messages WHERE id = ?1", params![message_id])?;
        let _ = conn.execute(
            "DELETE FROM messages_fts WHERE id = ?1",
            params![message_id],
        );
        Ok(())
    }

    pub fn delete_folder_messages(&self, account_id: &str, folder_id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let _ = conn.execute(
            "DELETE FROM messages_fts WHERE id IN (SELECT id FROM messages WHERE account_id = ?1 AND folder_id = ?2)",
            params![account_id, folder_id],
        );
        conn.execute(
            "DELETE FROM messages WHERE account_id = ?1 AND folder_id = ?2",
            params![account_id, folder_id],
        )?;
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
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO tags (id, name, color, is_system) VALUES (?1, ?2, ?3, ?4)",
            params![tag.id, tag.name, tag.color, tag.is_system as i32],
        )?;
        Ok(())
    }

    pub fn toggle_message_tag(&self, message_id: &str, tag_id: &str) -> Result<bool> {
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
            Ok(false)
        } else {
            conn.execute(
                "INSERT INTO message_tags (message_id, tag_id) VALUES (?1, ?2)",
                params![message_id, tag_id],
            )?;
            Ok(true)
        }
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
        Ok(())
    }

    pub fn enqueue_outbox(&self, msg: &OutboxMessageRecord) -> Result<()> {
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
        Ok(())
    }

    pub fn get_pending_outbox(&self) -> Result<Vec<OutboxMessageRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, account_id, to_recipients, cc_recipients, bcc_recipients, subject, body_text, body_html, attachments_json, status, error_message, created_at, scheduled_at
             FROM outbox WHERE status = 'pending' ORDER BY created_at ASC"
        )?;

        let iter = stmt.query_map([], |row| {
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
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE outbox SET status = ?1, error_message = ?2 WHERE id = ?3",
            params![status, error, id],
        )?;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Account Management
    // -----------------------------------------------------------------------
    pub fn update_account(&self, acc: &AccountRecord) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE accounts SET display_name = ?1, provider_type = ?2, incoming_protocol = ?3,
                                auth_mode = ?4, imap_host = ?5, imap_port = ?6, imap_ssl = ?7,
                                smtp_host = ?8, smtp_port = ?9, smtp_ssl = ?10, is_active = ?11
             WHERE id = ?12",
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
                acc.id
            ],
        )?;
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
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
            params![key, value],
        )?;
        Ok(())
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
        Ok(())
    }

    pub fn delete_task(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM tasks WHERE id = ?1", params![id])?;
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
        Ok(())
    }

    pub fn delete_calendar(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM calendars WHERE id = ?1", params![id])?;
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
        Ok(())
    }

    pub fn delete_event(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM calendar_events WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn save_contacts_batch(&self, contacts: &[ImportedContactRecord]) -> Result<u32> {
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
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM contacts WHERE id = ?1", params![id])?;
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
        let conn = self.conn.lock().unwrap();
        let parent_path: Option<String> = if let Some(pid) = parent_id.filter(|s| !s.is_empty()) {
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
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE folders SET name = ?1 WHERE id = ?2",
            params![trimmed, folder_id],
        )?;
        Ok(())
    }

    pub fn delete_folder(&self, folder_id: &str) -> Result<()> {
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
        Ok(())
    }

    pub fn move_folder(&self, folder_id: &str, new_parent_id: Option<&str>) -> Result<()> {
        let clean_parent = new_parent_id.filter(|s| !s.is_empty());
        if clean_parent == Some(folder_id) {
            return Err(rusqlite::Error::InvalidParameterName(
                "A folder cannot be moved into itself".to_string(),
            ));
        }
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
        Ok(())
    }

    pub fn set_folder_favorite(&self, folder_id: &str, is_favorite: bool) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE folders SET is_favorite = ?1 WHERE id = ?2",
            params![is_favorite as i32, folder_id],
        )?;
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
        Ok(new_id)
    }

    pub fn move_messages_batch(
        &self,
        message_ids: &[String],
        target_folder_id: &str,
    ) -> Result<usize> {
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
            "SELECT id, name, enabled, priority, match_mode, conditions_json, actions_json,
                    stop_processing, created_at, updated_at
             FROM mail_rules
             ORDER BY priority ASC, created_at ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            let cond_raw: String = row.get(5)?;
            let act_raw: String = row.get(6)?;
            let conditions = serde_json::from_str(&cond_raw).unwrap_or_default();
            let actions = serde_json::from_str(&act_raw).unwrap_or_default();
            Ok(crate::storage::rules::MailRuleRecord {
                id: row.get(0)?,
                name: row.get(1)?,
                enabled: row.get::<_, i32>(2)? != 0,
                priority: row.get(3)?,
                match_mode: row.get(4)?,
                conditions,
                actions,
                stop_processing: row.get::<_, i32>(7)? != 0,
                created_at: row.get(8)?,
                updated_at: row.get(9)?,
            })
        })?;
        rows.collect()
    }

    pub fn save_mail_rule(&self, rule: &crate::storage::rules::MailRuleRecord) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let now = chrono::Utc::now().timestamp();
        let cond_json =
            serde_json::to_string(&rule.conditions).unwrap_or_else(|_| "[]".to_string());
        let act_json = serde_json::to_string(&rule.actions).unwrap_or_else(|_| "[]".to_string());
        let created = if rule.created_at > 0 {
            rule.created_at
        } else {
            now
        };
        conn.execute(
            "INSERT OR REPLACE INTO mail_rules (
                id, name, enabled, priority, match_mode, conditions_json, actions_json,
                stop_processing, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                rule.id,
                rule.name,
                rule.enabled as i32,
                rule.priority,
                rule.match_mode,
                cond_json,
                act_json,
                rule.stop_processing as i32,
                created,
                now
            ],
        )?;
        Ok(())
    }

    pub fn delete_mail_rule(&self, rule_id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM mail_rules WHERE id = ?1", params![rule_id])?;
        conn.execute(
            "DELETE FROM rule_executions WHERE rule_id = ?1",
            params![rule_id],
        )?;
        Ok(())
    }

    pub fn reorder_mail_rules(&self, ordered_ids: &[String]) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        for (idx, id) in ordered_ids.iter().enumerate() {
            tx.execute(
                "UPDATE mail_rules SET priority = ?1 WHERE id = ?2",
                params![idx as i32, id],
            )?;
        }
        tx.commit()?;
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
        let conn = self.conn.lock().unwrap();
        let now = chrono::Utc::now().timestamp();
        conn.execute(
            "INSERT OR IGNORE INTO rule_executions (message_id, rule_id, applied_at) VALUES (?1, ?2, ?3)",
            params![message_id, rule_id, now],
        )?;
        Ok(())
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
            Ok(Some(row?))
        } else {
            Ok(None)
        }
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
                    let mut stmt = conn.prepare(
                        "SELECT id FROM messages WHERE folder_id = ?1 ORDER BY timestamp DESC LIMIT 2000",
                    )?;
                    let rows = stmt
                        .query_map(params![fid], |r| r.get::<_, String>(0))?
                        .filter_map(|r| r.ok())
                        .collect();
                    rows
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
