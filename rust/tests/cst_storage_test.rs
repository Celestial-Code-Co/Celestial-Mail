//! Mandatory end-to-end filesystem tests for Celestial Storage Technology (`.cst`).
//!
//! Every test exercises real disk files, reloads from a fresh `MailDatabase` instance
//! to simulate application restarts, and validates integrity, concurrency, recovery,
//! attachments, metadata, multi-account isolation, folder trees, and SQLite migration.

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use celestial_mail_engine::account_engine::account_config::{
    AccountConfig, AuthMethod, IncomingProtocol, IncomingServerConfig, OutgoingServerConfig,
    SocketSecurity,
};
use celestial_mail_engine::account_engine::account_persistence;
use celestial_mail_engine::storage::cst_format::{
    create_empty_cst_payload, cst_backup_path, migrate_sqlite_to_cst, read_cst_attachment_bytes,
    read_cst_file, recover_cst_from_backup, recover_interrupted_cst_writes, search_cst_file,
    sha256_hex, validate_cst_file, write_cst_file, CstBlobRecord, CST_FORMAT_VERSION,
};
use celestial_mail_engine::storage::db::MailDatabase;
use celestial_mail_engine::storage::models::{
    AccountRecord, AttachmentRecord, MessageRecord, TagRecord,
};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use uuid::Uuid;

fn temp_workspace(label: &str) -> (PathBuf, PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("cst-e2e-{label}-{}", Uuid::new_v4().simple()));
    let data = root.join("Data");
    let att = root.join("Attachments");
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(&att).unwrap();
    let cst = data.join("celestial_mail.cst");
    (root, data, cst)
}

fn make_account(id: &str, email: &str, proto: &str) -> AccountRecord {
    let in_port = if proto == "pop3" { 995 } else { 993 };
    AccountRecord {
        id: id.to_string(),
        email: email.to_string(),
        display_name: id.to_string(),
        provider_type: if proto == "pop3" { "POP3" } else { "IMAP" }.to_string(),
        incoming_protocol: proto.to_string(),
        auth_mode: "password".to_string(),
        imap_host: format!("{proto}.example.test"),
        imap_port: in_port,
        imap_ssl: true,
        smtp_host: "smtp.example.test".to_string(),
        smtp_port: 465,
        smtp_ssl: true,
        is_active: true,
        created_at: 1_700_000_000_000,
        incoming_username: Some(email.to_string()),
        incoming_security: "ssl_tls".to_string(),
        smtp_username: Some(email.to_string()),
        smtp_security: "ssl_tls".to_string(),
        smtp_auth_mode: "password".to_string(),
        leave_on_server: true,
        oauth_config_json: None,
    }
}

fn make_message(
    id: &str,
    account_id: &str,
    folder_id: &str,
    subject: &str,
    body_text: &str,
    body_html: Option<&str>,
    is_draft: bool,
    attachments: Vec<AttachmentRecord>,
) -> MessageRecord {
    MessageRecord {
        id: id.to_string(),
        account_id: account_id.to_string(),
        folder_id: folder_id.to_string(),
        server_uid: 42,
        server_uidl: None,
        sender_name: "Alice".to_string(),
        sender_address: "alice@example.test".to_string(),
        to_recipients: vec!["bob@example.test".to_string()],
        cc_recipients: vec!["carol@example.test".to_string()],
        bcc_recipients: vec!["audit@example.test".to_string()],
        subject: subject.to_string(),
        snippet: body_text.chars().take(60).collect(),
        body_text: body_text.to_string(),
        body_html: body_html.map(|s| s.to_string()),
        timestamp: 1_700_000_123_000,
        is_read: false,
        is_starred: false,
        is_important: false,
        is_draft,
        has_attachments: !attachments.is_empty(),
        size_bytes: body_text.len() as u64,
        attachments,
        tag_ids: Vec::new(),
    }
}

#[test]
fn cst_01_02_03_creation_serialization_and_deserialization_on_disk() {
    let (root, data, cst) = temp_workspace("create-ser");
    let key = [11u8; 32];
    let db = MailDatabase::open_cst_store(&root, &cst, key, "key-v1").unwrap();
    assert!(cst.is_file());
    assert!(!data.join("celestial_mail.db").exists());
    db.insert_account(&make_account("a1", "a1@example.test", "imap"))
        .unwrap();
    let inbox = db
        .ensure_account_folder("a1", "inbox", "Inbox", "INBOX")
        .unwrap();
    db.save_messages_batch(&[make_message(
        "m1",
        "a1",
        &inbox,
        "Hello CST",
        "Plain body content",
        Some("<p>HTML <b>body</b> content</p>"),
        false,
        vec![],
    )])
    .unwrap();
    drop(db);

    let (header, payload) = read_cst_file(&cst, &key).unwrap();
    assert_eq!(header.format_version, CST_FORMAT_VERSION);
    assert_eq!(header.message_count, 1);
    assert_eq!(payload.messages[0].message.subject, "Hello CST");
    assert_eq!(
        payload.messages[0].message.body_html.as_deref(),
        Some("<p>HTML <b>body</b> content</p>")
    );
    assert_eq!(
        payload.messages[0].message.cc_recipients,
        vec!["carol@example.test"]
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cst_04_05_update_and_delete_persist_across_restart() {
    let (root, _data, cst) = temp_workspace("upd-del");
    let key = [22u8; 32];
    {
        let db = MailDatabase::open_cst_store(&root, &cst, key, "key-v1").unwrap();
        db.insert_account(&make_account("a1", "a1@example.test", "imap"))
            .unwrap();
        let drafts = db
            .ensure_account_folder("a1", "drafts", "Drafts", "Drafts")
            .unwrap();
        db.save_messages_batch(&[make_message(
            "d1",
            "a1",
            &drafts,
            "Draft v1",
            "Initial draft text",
            None,
            true,
            vec![],
        )])
        .unwrap();

        // Update draft content + flags + important + headers
        let mut updated = make_message(
            "d1",
            "a1",
            &drafts,
            "Draft v2",
            "Updated draft body",
            Some("<p>Updated HTML</p>"),
            true,
            vec![],
        );
        updated.is_important = true;
        updated.is_starred = true;
        updated.is_read = true;
        db.save_messages_batch(&[updated]).unwrap();
        db.set_message_headers_meta(
            "d1",
            Some("thread-99"),
            Some("<m1@example.test>"),
            None,
            Some("<list.example.test>"),
            "clean",
            Some("From: alice@example.test\r\nSubject: Draft v2"),
        )
        .unwrap();
    }

    let reopened = MailDatabase::open_cst_store(&root, &cst, key, "key-v1").unwrap();
    let msg = reopened.get_message_by_id("d1").unwrap().unwrap();
    assert_eq!(msg.subject, "Draft v2");
    assert_eq!(msg.body_text, "Updated draft body");
    assert!(msg.is_draft);
    assert!(msg.is_important);
    assert!(msg.is_starred);
    assert!(msg.is_read);
    let meta = reopened.get_message_extended_meta("d1").unwrap().unwrap();
    assert_eq!(meta.thread_id.as_deref(), Some("thread-99"));
    assert!(meta.raw_headers.unwrap().contains("Subject: Draft v2"));

    reopened.delete_message("d1").unwrap();
    drop(reopened);

    let after_del = MailDatabase::open_cst_store(&root, &cst, key, "key-v1").unwrap();
    assert!(after_del.get_message_by_id("d1").unwrap().is_none());
    assert_eq!(after_del.message_count().unwrap(), 0);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cst_06_07_attachments_survive_loose_file_deletion_and_multiple_commits() {
    let (root, _data, cst) = temp_workspace("att");
    let key = [33u8; 32];
    let pdf_bytes = b"%PDF-1.7\nCELESTIAL_ATTACHMENT_PAYLOAD_9876543210";
    let loose_path = root.join("Attachments").join("contract.pdf");
    fs::write(&loose_path, pdf_bytes).unwrap();

    {
        let db = MailDatabase::open_cst_store(&root, &cst, key, "key-v1").unwrap();
        db.insert_account(&make_account("a1", "a1@example.test", "imap"))
            .unwrap();
        let inbox = db
            .ensure_account_folder("a1", "inbox", "Inbox", "INBOX")
            .unwrap();
        db.save_messages_batch(&[make_message(
            "m_att",
            "a1",
            &inbox,
            "Signed Contract",
            "Please review attachment",
            None,
            false,
            vec![AttachmentRecord {
                id: "att_pdf".to_string(),
                message_id: "m_att".to_string(),
                filename: "contract.pdf".to_string(),
                content_type: "application/pdf".to_string(),
                size_bytes: pdf_bytes.len() as u64,
                local_path: Some(loose_path.to_string_lossy().to_string()),
                is_downloaded: true,
            }],
        )])
        .unwrap();

        // Remove the loose file BEFORE triggering another mutation commit!
        // Previously, because `attachments.sha256` wasn't backfilled, the next commit dropped the blob.
        fs::remove_file(&loose_path).unwrap();
        db.set_read("m_att", true).unwrap();
        db.set_starred("m_att", true).unwrap();
    }

    // Confirm blob is still inside .cst on disk
    let (meta, bytes) = read_cst_attachment_bytes(&cst, &key, "m_att", "att_pdf")
        .unwrap()
        .expect("attachment blob must remain inside .cst after subsequent commits");
    assert_eq!(meta.filename, "contract.pdf");
    assert_eq!(bytes, pdf_bytes);

    // Reopen across simulated restart and confirm DB attachment retrieval works
    let reopened = MailDatabase::open_cst_store(&root, &cst, key, "key-v1").unwrap();
    let (fname, ctype, retrieved) = reopened.read_attachment_bytes("att_pdf").unwrap();
    assert_eq!(fname, "contract.pdf");
    assert_eq!(ctype, "application/pdf");
    assert_eq!(retrieved, pdf_bytes);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cst_08_09_10_11_metadata_multi_account_folders_and_restart() {
    let (root, _data, cst) = temp_workspace("multi");
    let key = [44u8; 32];
    {
        let db = MailDatabase::open_cst_store(&root, &cst, key, "key-v1").unwrap();
        // Save full account_engine config with distinct username & STARTTLS
        let cfg = AccountConfig {
            id: "acc_imap".to_string(),
            email: "alice@company.example".to_string(),
            display_name: "Alice Work".to_string(),
            provider_name: "Company Mail".to_string(),
            incoming: IncomingServerConfig {
                protocol: IncomingProtocol::Imap,
                hostname: "imap.company.example".to_string(),
                port: 143,
                security: SocketSecurity::StartTls,
                auth_method: AuthMethod::PasswordCleartext,
                username: "alice.work".to_string(),
                leave_on_server: true,
            },
            outgoing: OutgoingServerConfig {
                hostname: "smtp.company.example".to_string(),
                port: 587,
                security: SocketSecurity::StartTls,
                auth_method: AuthMethod::AppPassword,
                username: "smtp.alice".to_string(),
            },
            oauth2: None,
            is_active: true,
            created_at: 100,
        };
        account_persistence::save_account(&db, &cfg).unwrap();
        db.insert_account(&make_account("acc_pop", "bob@pop.example", "pop3"))
            .unwrap();

        let parent = db
            .create_folder("acc_imap", "Clients", None, false)
            .unwrap();
        db.set_folder_favorite(&parent.id, true).unwrap();
        let child = db
            .create_folder("acc_imap", "Acme Corp", Some(&parent.id), false)
            .unwrap();
        let pop_inbox = db
            .ensure_account_folder("acc_pop", "inbox", "Inbox", "INBOX")
            .unwrap();

        db.save_messages_batch(&[
            make_message(
                "m_imap",
                "acc_imap",
                &child.id,
                "Acme Order",
                "Order #1",
                None,
                false,
                vec![],
            ),
            make_message(
                "m_pop",
                "acc_pop",
                &pop_inbox,
                "POP Notice",
                "Welcome POP3",
                None,
                false,
                vec![],
            ),
        ])
        .unwrap();
        db.set_message_category_with_override("m_imap", "finance", true)
            .unwrap();
        db.set_message_pinned("m_imap", true).unwrap();
        db.save_tag(&TagRecord {
            id: "t_urgent".to_string(),
            name: "Urgent".to_string(),
            color: "#EF4444".to_string(),
            is_system: false,
        })
        .unwrap();
        db.toggle_message_tag("m_imap", "t_urgent").unwrap();
    }

    let reopened = MailDatabase::open_cst_store(&root, &cst, key, "key-v1").unwrap();
    let accounts = account_persistence::list_accounts(&reopened).unwrap();
    assert_eq!(accounts.len(), 2);
    let imap_acc = accounts.iter().find(|a| a.id == "acc_imap").unwrap();
    assert_eq!(imap_acc.incoming.username, "alice.work");
    assert_eq!(imap_acc.incoming.security, SocketSecurity::StartTls);
    assert_eq!(imap_acc.outgoing.username, "smtp.alice");
    assert_eq!(imap_acc.outgoing.auth_method, AuthMethod::AppPassword);

    let folders = reopened.get_folders("acc_imap").unwrap();
    let parent = folders.iter().find(|f| f.name == "Clients").unwrap();
    let child = folders.iter().find(|f| f.name == "Acme Corp").unwrap();
    assert!(parent.is_favorite);
    assert_eq!(child.parent_id.as_deref(), Some(parent.id.as_str()));

    let m = reopened.get_message_by_id("m_imap").unwrap().unwrap();
    assert_eq!(m.folder_id, child.id);
    assert_eq!(m.tag_ids, vec!["t_urgent"]);
    let ext = reopened
        .get_message_extended_meta("m_imap")
        .unwrap()
        .unwrap();
    assert_eq!(ext.category, "finance");
    assert!(ext.is_pinned);
    assert_eq!(
        search_cst_file(&cst, &key, "welcome pop3").unwrap().len(),
        1
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cst_12_corrupted_file_detection_and_safe_quarantine_recovery() {
    let (root, _data, cst) = temp_workspace("corrupt");
    let key = [55u8; 32];
    {
        let db = MailDatabase::open_cst_store(&root, &cst, key, "key-v1").unwrap();
        db.insert_account(&make_account("a1", "a1@example.test", "imap"))
            .unwrap();
        let inbox = db
            .ensure_account_folder("a1", "inbox", "Inbox", "INBOX")
            .unwrap();
        db.save_messages_batch(&[make_message(
            "m1",
            "a1",
            &inbox,
            "Safe Mail",
            "Keep me",
            None,
            false,
            vec![],
        )])
        .unwrap();
        // Flush so the first committed snapshot contains m1 before the second mutation rotates .cst.bak
        db.flush_cst().unwrap();
        // Second mutation ensures a verified .cst.bak exists with m1
        db.set_read("m1", true).unwrap();
    }

    assert!(cst_backup_path(&cst).is_file());
    // Corrupt primary .cst on disk
    let mut raw = fs::read(&cst).unwrap();
    let idx = raw.len() - 4;
    raw[idx] ^= 0xAA;
    fs::write(&cst, &raw).unwrap();

    // Must fail explicitly instead of silently wiping data
    assert!(MailDatabase::open_cst_store(&root, &cst, key, "key-v1").is_err());
    assert!(validate_cst_file(&cst, &key).is_err());

    // Recover from .cst.bak while quarantining the corrupted file
    let quarantined = recover_cst_from_backup(&cst, &key).unwrap();
    assert!(quarantined.is_file());
    assert!(validate_cst_file(&cst, &key).unwrap().valid);

    let reopened = MailDatabase::open_cst_store(&root, &cst, key, "key-v1").unwrap();
    assert_eq!(reopened.message_count().unwrap(), 1);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cst_13_concurrent_access_remains_consistent() {
    let (root, _data, cst) = temp_workspace("concurrent");
    let key = [66u8; 32];
    let db = Arc::new(MailDatabase::open_cst_store(&root, &cst, key, "key-v1").unwrap());
    db.insert_account(&make_account("a1", "a1@example.test", "imap"))
        .unwrap();
    let inbox = db
        .ensure_account_folder("a1", "inbox", "Inbox", "INBOX")
        .unwrap();

    let mut handles = Vec::new();
    for i in 0..8 {
        let db_clone = db.clone();
        let inbox_clone = inbox.clone();
        handles.push(thread::spawn(move || {
            for j in 0..3 {
                let id = format!("cm_{i}_{j}");
                let mut msg = make_message(
                    &id,
                    "a1",
                    &inbox_clone,
                    &format!("Concurrent {i}-{j}"),
                    "Thread-safe write",
                    None,
                    false,
                    vec![],
                );
                msg.server_uid = (i * 100 + j + 1) as u32;
                db_clone.save_messages_batch(&[msg]).unwrap();
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }
    drop(db);

    assert!(validate_cst_file(&cst, &key).unwrap().valid);
    let reopened = MailDatabase::open_cst_store(&root, &cst, key, "key-v1").unwrap();
    assert_eq!(reopened.message_count().unwrap(), 24);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cst_14_sqlite_migration_preserves_source_and_creates_rollback_backup() {
    let (root, data, cst) = temp_workspace("migrate");
    let key = [77u8; 32];
    let legacy_db_path = data.join("celestial_mail.db");
    let legacy = MailDatabase::new(&legacy_db_path).unwrap();
    legacy
        .insert_account(&make_account("leg1", "leg@example.test", "imap"))
        .unwrap();
    let inbox = legacy
        .ensure_account_folder("leg1", "inbox", "Inbox", "INBOX")
        .unwrap();
    let att_file = root.join("Attachments").join("note.txt");
    fs::write(&att_file, b"legacy attachment bytes").unwrap();
    legacy
        .save_messages_batch(&[make_message(
            "lm1",
            "leg1",
            &inbox,
            "Legacy Email",
            "Old SQLite mail",
            None,
            false,
            vec![AttachmentRecord {
                id: "la1".to_string(),
                message_id: "lm1".to_string(),
                filename: "note.txt".to_string(),
                content_type: "text/plain".to_string(),
                size_bytes: 23,
                local_path: Some(att_file.to_string_lossy().to_string()),
                is_downloaded: true,
            }],
        )])
        .unwrap();

    let report = migrate_sqlite_to_cst(&legacy, &cst, &key, "key-v1").unwrap();
    assert!(report.verified);
    assert!(report.source_preserved);
    assert!(legacy_db_path.is_file());
    assert!(PathBuf::from(&report.backup_sqlite_path).is_file());

    // Delete original loose file and verify migrated .cst holds everything
    fs::remove_file(&att_file).unwrap();
    let reopened = MailDatabase::open_cst_store(&root, &cst, key, "key-v1").unwrap();
    assert_eq!(reopened.message_count().unwrap(), 1);
    let (_, _, bytes) = reopened.read_attachment_bytes("la1").unwrap();
    assert_eq!(bytes, b"legacy attachment bytes");

    // Also test stale tmp cleanup + missing-primary recovery from .cst.bak
    let mut payload = create_empty_cst_payload();
    let blob_data = b"dedup-check";
    let sha = sha256_hex(blob_data);
    payload.blobs.insert(
        sha.clone(),
        CstBlobRecord {
            sha256: sha,
            size_bytes: blob_data.len() as u64,
            content_type: "application/octet-stream".to_string(),
            data_base64: BASE64.encode(blob_data),
        },
    );
    write_cst_file(&cst, &payload, 0, &key, "key-v1").unwrap();
    let tmp = data.join(".celestial_mail.cst.tmp-crash");
    fs::write(&tmp, b"incomplete").unwrap();
    fs::remove_file(&cst).unwrap();
    assert!(recover_interrupted_cst_writes(&cst, &key).unwrap());
    assert!(!tmp.exists());
    assert!(cst.is_file());
    let _ = fs::remove_dir_all(&root);
}
