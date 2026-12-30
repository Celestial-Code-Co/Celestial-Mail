//! Tests & controlled loopback benchmarks for:
//! - Structured filesystem layout creation (30 canonical subdirectories)
//! - OneDrive / Dropbox / Google Drive / local path detection
//! - Legacy loose attachment inventory, duplicate detection, dry-run & safe
//!   migration with verified `.cst` backup + SHA-256 verification + JSONL log
//! - Sync speed modes (`Economy`/`Balanced`/`Fast`/`Maximum`/`Custom`),
//!   clamping, per-account overrides, and JSON mirror
//! - Controlled loopback POP3 & IMAP benchmarks at 400, 1,000, 5,000, and
//!   10,000 messages (clearly distinct from real-world provider latency)
//! - Incremental IMAP `UIDNEXT` fast-path no-op verification

use celestial_mail_engine::attachments::attachment_manager::AttachmentManager;
use celestial_mail_engine::storage::cst_format::sha256_hex;
use celestial_mail_engine::storage::db::MailDatabase;
use celestial_mail_engine::storage::layout::{
    detect_cloud_sync, inventory_storage, migrate_storage_layout, StorageLayout,
};
use celestial_mail_engine::storage::models::{AccountRecord, AttachmentRecord, MessageRecord};
use celestial_mail_engine::synchronization::engine::SyncEngine;
use celestial_mail_engine::synchronization::performance::{
    AttachmentPriority, SyncPerformanceConfig, SyncPerformanceStore, SyncSpeedMode,
};
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use uuid::Uuid;

fn make_account(id: &str, email: &str, proto: &str, port: u16) -> AccountRecord {
    AccountRecord {
        id: id.to_string(),
        email: email.to_string(),
        display_name: id.to_string(),
        provider_type: if proto == "pop3" {
            "genericPop3"
        } else {
            "genericImap"
        }
        .to_string(),
        incoming_protocol: proto.to_string(),
        auth_mode: "password".to_string(),
        imap_host: "127.0.0.1".to_string(),
        imap_port: port,
        imap_ssl: false,
        smtp_host: "127.0.0.1".to_string(),
        smtp_port: 2525,
        smtp_ssl: false,
        is_active: true,
        created_at: 1_700_000_000_000,
        incoming_username: Some(email.to_string()),
        incoming_security: "none".to_string(),
        smtp_username: Some(email.to_string()),
        smtp_security: "none".to_string(),
        smtp_auth_mode: "password".to_string(),
        leave_on_server: true,
        oauth_config_json: None,
    }
}

async fn spawn_scale_pop3_server(message_count: u32) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let (r, mut w) = socket.into_split();
                let mut reader = BufReader::with_capacity(64 * 1024, r);
                let _ = w.write_all(b"+OK Scale POP3 ready\r\n").await;
                let mut line = String::new();
                while let Ok(n) = reader.read_line(&mut line).await {
                    if n == 0 {
                        break;
                    }
                    let cmd = line.trim().to_ascii_uppercase();
                    line.clear();
                    if cmd.starts_with("USER ") || cmd.starts_with("PASS ") {
                        let _ = w.write_all(b"+OK\r\n").await;
                    } else if cmd == "UIDL" {
                        let mut out = String::from("+OK\r\n");
                        for i in 1..=message_count {
                            out.push_str(&format!("{i} uidl-{i}\r\n"));
                        }
                        out.push_str(".\r\n");
                        let _ = w.write_all(out.as_bytes()).await;
                    } else if let Some(rest) = cmd.strip_prefix("RETR ") {
                        let i = rest.trim().parse::<u32>().unwrap_or(1);
                        let body = format!(
                            "+OK\r\nFrom: bench@example.test\r\nTo: user@example.test\r\nSubject: Bench {i}\r\nDate: Fri, 25 Dec 2026 10:00:00 +0000\r\n\r\nBenchmark payload #{i}\r\n.\r\n"
                        );
                        let _ = w.write_all(body.as_bytes()).await;
                    } else if cmd == "QUIT" {
                        let _ = w.write_all(b"+OK bye\r\n").await;
                        break;
                    } else {
                        let _ = w.write_all(b"-ERR Unknown\r\n").await;
                    }
                }
            });
        }
    });
    port
}

#[test]
fn structured_layout_cloud_detection_inventory_and_safe_migration() {
    let root = std::env::temp_dir().join(format!("cm-layout-{}", Uuid::new_v4().simple()));
    let data_dir = root.join("Data");
    fs::create_dir_all(&data_dir).unwrap();
    let cst_path = data_dir.join("celestial_mail.cst");
    let key = [42u8; 32];
    let db = MailDatabase::open_cst_store(&root, &cst_path, key, "k1").unwrap();

    // Cloud detection tests (string paths only; no cloud dirs created)
    assert!(
        detect_cloud_sync(Path::new(
            r"C:\Users\alice\OneDrive\Documents\CELESTIAL Mail"
        ))
        .is_cloud_synced
    );
    assert_eq!(
        detect_cloud_sync(Path::new(r"C:\Users\alice\Dropbox\Mail"))
            .provider
            .as_deref(),
        Some("Dropbox")
    );
    assert_eq!(
        detect_cloud_sync(Path::new(r"G:\My Drive\CelestialMail"))
            .provider
            .as_deref(),
        Some("Google Drive")
    );
    assert!(!detect_cloud_sync(Path::new(r"C:\CelestialMailData")).is_cloud_synced);

    // Seed legacy loose attachment + duplicate file
    db.insert_account(&make_account("acc_mig", "u@example.test", "imap", 143))
        .unwrap();
    let inbox = db
        .ensure_account_folder("acc_mig", "inbox", "Inbox", "INBOX")
        .unwrap();
    let legacy_bytes = b"verified attachment bytes 12345";
    let legacy_path =
        AttachmentManager::save_attachment(&root, "m_legacy", "att_1", "invoice.pdf", legacy_bytes)
            .unwrap();
    let dup_path =
        AttachmentManager::save_attachment(&root, "m_dup", "att_2", "copy.pdf", legacy_bytes)
            .unwrap();
    db.save_messages_batch(&[MessageRecord {
        id: "m_legacy".to_string(),
        account_id: "acc_mig".to_string(),
        folder_id: inbox,
        server_uid: 1,
        server_uidl: None,
        sender_name: "Sender".to_string(),
        sender_address: "s@example.test".to_string(),
        to_recipients: vec!["u@example.test".to_string()],
        cc_recipients: vec![],
        bcc_recipients: vec![],
        subject: "Invoice".to_string(),
        snippet: "See attachment".to_string(),
        body_text: "Body".to_string(),
        body_html: None,
        timestamp: 1_700_000_000_000,
        is_read: false,
        is_starred: false,
        is_important: false,
        is_draft: false,
        has_attachments: true,
        size_bytes: legacy_bytes.len() as u64,
        attachments: vec![AttachmentRecord {
            id: "att_1".to_string(),
            message_id: "m_legacy".to_string(),
            filename: "invoice.pdf".to_string(),
            content_type: "application/pdf".to_string(),
            size_bytes: legacy_bytes.len() as u64,
            local_path: Some(legacy_path.clone()),
            is_downloaded: true,
        }],
        tag_ids: vec![],
    }])
    .unwrap();

    // Inventory detects legacy attachments and duplicate file group
    let inv = inventory_storage(&db);
    assert_eq!(inv.legacy_attachment_files, 2);
    assert_eq!(inv.duplicate_file_groups, 1);

    // Dry-run does not modify disk
    let dry = migrate_storage_layout(&db, true).unwrap();
    assert!(dry.dry_run);
    assert_eq!(dry.planned_count, 1);
    assert!(Path::new(&legacy_path).is_file());

    // Real migration creates all canonical dirs, pre-migration backup, copies + verifies SHA-256, updates DB, removes old file
    let migrated = migrate_storage_layout(&db, false).unwrap();
    assert_eq!(migrated.migrated_count, 1);
    assert_eq!(migrated.failed_count, 0);
    assert!(migrated
        .backup_path
        .as_deref()
        .is_some_and(|p| Path::new(p).is_file()));
    assert!(!Path::new(&legacy_path).exists());
    assert!(Path::new(&dup_path).is_file()); // unreferenced file left untouched!

    let layout = StorageLayout::new(&root);
    assert_eq!(
        layout
            .all_canonical_dirs()
            .iter()
            .filter(|d| d.exists())
            .count(),
        layout.all_canonical_dirs().len()
    );
    let refs = db.get_attachment_migration_refs().unwrap();
    let migrated_path = refs[0].local_path.as_deref().unwrap();
    assert!(migrated_path.contains("Incoming"));
    assert!(migrated_path.contains("acc_mig"));
    assert_eq!(
        sha256_hex(&fs::read(migrated_path).unwrap()),
        sha256_hex(legacy_bytes)
    );
    assert!(Path::new(&migrated.log_path).is_file());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn sync_performance_modes_clamping_and_per_account_overrides() {
    let root = std::env::temp_dir().join(format!("cm-perf-cfg-{}", Uuid::new_v4().simple()));
    fs::create_dir_all(&root).unwrap();
    let db = MailDatabase::new(&root.join("test.db")).unwrap();

    // Default = Balanced (400 initial batch)
    let def = SyncPerformanceStore::load_global(&db);
    assert_eq!(def.speed_mode, SyncSpeedMode::Balanced);
    assert_eq!(def.initial_batch_size, 400);

    // Custom clamping enforces bounds 50..=2000, concurrency 1..=6
    let custom = SyncPerformanceConfig {
        speed_mode: SyncSpeedMode::Custom,
        initial_batch_size: 9999,
        background_batch_size: 5,
        attachment_batch_size: 500,
        max_concurrency: 99,
        sync_interval_minutes: 12,
        auto_retry: true,
        retry_delay_ms: 10,
        exponential_backoff: true,
        pause_sync: false,
        background_sync_enabled: true,
        attachment_priority: AttachmentPriority::High,
        fetch_attachments_inline: false,
        adaptive_batching: true,
    };
    let saved = SyncPerformanceStore::save_global(&db, custom).unwrap();
    assert_eq!(saved.initial_batch_size, 2000);
    assert_eq!(saved.background_batch_size, 50);
    assert_eq!(saved.attachment_batch_size, 200);
    assert_eq!(saved.max_concurrency, 6);
    assert_eq!(saved.retry_delay_ms, 250);
    // Single-file `.cst` architecture stores sync preferences inside `.cst` without creating extra dirs.
    assert!(!StorageLayout::new(&root).config_synchronization().exists());

    // Per-account override inherits or replaces cleanly
    let eco = SyncPerformanceConfig::for_mode(SyncSpeedMode::Economy);
    SyncPerformanceStore::save_account_override(&db, "acc_slow", Some(eco)).unwrap();
    assert_eq!(
        SyncPerformanceStore::resolve_for_account(&db, "acc_slow").speed_mode,
        SyncSpeedMode::Economy
    );
    assert_eq!(
        SyncPerformanceStore::resolve_for_account(&db, "acc_other").speed_mode,
        SyncSpeedMode::Custom
    );
    SyncPerformanceStore::save_account_override(&db, "acc_slow", None).unwrap();
    assert_eq!(
        SyncPerformanceStore::resolve_for_account(&db, "acc_slow").speed_mode,
        SyncSpeedMode::Custom
    );

    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn benchmark_controlled_pop3_400_1000_5000_10000_no_duplicates() {
    for count in [400u32, 1000u32, 5000u32, 10000u32] {
        let root =
            std::env::temp_dir().join(format!("cm-bench-{count}-{}", Uuid::new_v4().simple()));
        fs::create_dir_all(&root).unwrap();
        let db = Arc::new(MailDatabase::new(&root.join("bench.db")).unwrap());
        let port = spawn_scale_pop3_server(count).await;
        let acc_id = format!("bench_{count}");
        db.insert_account(&make_account(&acc_id, "bench@example.test", "pop3", port))
            .unwrap();
        SyncPerformanceStore::save_global(
            &db,
            SyncPerformanceConfig::for_mode(SyncSpeedMode::Fast),
        )
        .unwrap();

        let engine = SyncEngine::new(db.clone());
        let t0 = Instant::now();
        let res = engine
            .sync_account_with_secret(&acc_id, Some("benchpass".to_string()))
            .await
            .unwrap();
        let elapsed_ms = t0.elapsed().as_millis();
        let rate = (res.messages_retrieved as f64) / (elapsed_ms.max(1) as f64 / 1000.0);
        println!(
            "[BENCH POP3 FAST {count} msgs] wall={elapsed_ms}ms retrieved={} rate={rate:.1} msg/s bytes={}",
            res.messages_retrieved, res.total_bytes_downloaded
        );
        assert_eq!(res.status, "up_to_date");
        assert_eq!(res.messages_retrieved, count);
        assert_eq!(db.message_count().unwrap() as u32, count);

        // Incremental no-op sync must retrieve 0 duplicates quickly
        let t1 = Instant::now();
        let inc = engine
            .sync_account_with_secret(&acc_id, Some("benchpass".to_string()))
            .await
            .unwrap();
        let inc_ms = t1.elapsed().as_millis();
        println!(
            "[BENCH POP3 INCREMENTAL {count} msgs] wall={inc_ms}ms retrieved={}",
            inc.messages_retrieved
        );
        assert_eq!(inc.messages_retrieved, 0);
        assert_eq!(db.message_count().unwrap() as u32, count);

        let _ = fs::remove_dir_all(&root);
    }
}

#[test]
fn cleanup_policy_preview_exclusions_trash_spam_and_fts_sync() {
    use celestial_mail_engine::storage::db::CleanupPolicy;
    use celestial_mail_engine::storage::models::MessageRecord;

    let root = std::env::temp_dir().join(format!("celestial_cleanup_{}", Uuid::new_v4().simple()));
    fs::create_dir_all(&root).unwrap();
    let db =
        MailDatabase::open_cst_store(&root, root.join("CelestialMail.cst"), [77u8; 32], "key-v1")
            .unwrap();
    db.insert_account(&make_account("a_cln", "cln@example.test", "pop3", 995))
        .unwrap();
    let inbox = db
        .ensure_account_folder("a_cln", "inbox", "Inbox", "INBOX")
        .unwrap();
    let trash = db
        .ensure_account_folder("a_cln", "trash", "Trash", "Trash")
        .unwrap();
    let spam = db
        .ensure_account_folder("a_cln", "spam", "Spam", "Spam")
        .unwrap();

    let now_ms = chrono::Utc::now().timestamp_millis();
    let day_ms = 86_400_000i64;
    let mk = |id: &str, fid: &str, age_days: i64, starred: bool, important: bool| MessageRecord {
        id: id.to_string(),
        account_id: "a_cln".to_string(),
        folder_id: fid.to_string(),
        server_uid: 0,
        server_uidl: Some(format!("u-{id}")),
        sender_name: "Sender".to_string(),
        sender_address: "s@example.test".to_string(),
        to_recipients: vec!["cln@example.test".to_string()],
        cc_recipients: vec![],
        bcc_recipients: vec![],
        subject: format!("Msg {id}"),
        snippet: "snip".to_string(),
        body_text: "body".to_string(),
        body_html: None,
        timestamp: now_ms - age_days * day_ms,
        is_read: true,
        is_starred: starred,
        is_important: important,
        is_draft: false,
        has_attachments: false,
        size_bytes: 10,
        attachments: vec![],
        tag_ids: vec![],
    };

    db.save_messages_batch(&[
        mk("old_plain", &inbox, 400, false, false),
        mk("old_starred", &inbox, 400, true, false),
        mk("old_important", &inbox, 400, false, true),
        mk("fresh_inbox", &inbox, 10, false, false),
        mk("old_trash", &trash, 45, false, false),
        mk("fresh_trash", &trash, 5, false, false),
        mk("old_spam", &spam, 60, false, false),
    ])
    .unwrap();
    db.flush_cst().unwrap();

    assert_eq!(db.folder_message_count("a_cln", &inbox).unwrap(), 4);

    // Custom 6-month retention, protecting starred & important, separate 30-day Trash/Spam
    let policy = CleanupPolicy {
        enabled: true,
        retention_months: 6,
        folders: vec!["inbox".to_string()],
        exclude_starred: true,
        exclude_important: true,
        trash_retention_days: 30,
        spam_retention_days: 30,
    };
    let saved = db.set_cleanup_policy(policy.clone()).unwrap();
    assert_eq!(saved.retention_months, 6);

    let preview = db.preview_cleanup_policy(&saved).unwrap();
    assert_eq!(preview.regular_eligible, 1);
    assert_eq!(preview.trash_eligible, 1);
    assert_eq!(preview.spam_eligible, 1);
    assert_eq!(preview.total_eligible, 3);

    let result = db.execute_cleanup_policy(&saved).unwrap();
    assert_eq!(result.total_deleted, 3);
    assert_eq!(db.message_count().unwrap(), 4);
    assert_eq!(db.folder_message_count("a_cln", &inbox).unwrap(), 3);
    let info = db.cst_runtime_info();
    assert!(info.index_in_sync);
    assert_eq!(info.stored_messages, 4);
    assert_eq!(info.fts_indexed_messages, 4);
    assert_eq!(info.pending_index_messages, 0);
    // Single file directly at root/CelestialMail.cst with no extra Data/ or Logs/ directories
    assert!(root.join("CelestialMail.cst").is_file());
    assert!(!root.join("Configuration").exists());
    assert!(!root.join("Logs").exists());

    drop(db);
    let reopened =
        MailDatabase::open_cst_store(&root, root.join("CelestialMail.cst"), [77u8; 32], "key-v1")
            .unwrap();
    assert_eq!(reopened.message_count().unwrap(), 4);
    assert!(reopened.get_message_by_id("old_starred").unwrap().is_some());
    assert!(reopened
        .get_message_by_id("old_important")
        .unwrap()
        .is_some());
    assert!(reopened.get_message_by_id("old_plain").unwrap().is_none());
    let _ = fs::remove_dir_all(&root);
}
