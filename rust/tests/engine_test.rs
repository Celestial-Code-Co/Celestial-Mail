use std::env::temp_dir;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use uuid::Uuid;

use celestial_mail_engine::authentication::oauth::{OAuthTokenBundle, OAuthTokenManager};
use celestial_mail_engine::protocols::imap::{CelestialImapClient, ImapSessionConfig};
use celestial_mail_engine::protocols::pop3::{CelestialPop3Client, Pop3SessionConfig};
use celestial_mail_engine::protocols::smtp::{
    CelestialSmtpClient, SendEmailRequest, SmtpSessionConfig,
};
use celestial_mail_engine::storage::db::MailDatabase;
use celestial_mail_engine::storage::models::*;

#[test]
fn test_full_text_index_toggle_uses_indexed_and_broad_matching() {
    let mut db_path = temp_dir();
    db_path.push(format!("test_search_index_{}.db", Uuid::new_v4().simple()));
    let account_id = format!("search_{}", Uuid::new_v4().simple());
    let db = MailDatabase::new(&db_path).unwrap();
    db.insert_account(&AccountRecord {
        id: account_id.clone(),
        email: "search@example.org".to_string(),
        display_name: "Search Test".to_string(),
        provider_type: "genericImap".to_string(),
        incoming_protocol: "imap".to_string(),
        auth_mode: "password".to_string(),
        imap_host: "imap.example.org".to_string(),
        imap_port: 993,
        imap_ssl: true,
        smtp_host: "smtp.example.org".to_string(),
        smtp_port: 465,
        smtp_ssl: true,
        is_active: true,
        created_at: 1_700_000_000_000,

        incoming_username: Some("search@example.org".to_string()),
        incoming_security: "ssl_tls".to_string(),
        smtp_username: Some("search@example.org".to_string()),
        smtp_security: "ssl_tls".to_string(),
        smtp_auth_mode: "password".to_string(),
        leave_on_server: true,
        oauth_config_json: None,
    })
    .unwrap();
    let folder_id = db
        .ensure_account_folder(&account_id, "inbox", "Inbox", "INBOX")
        .unwrap();
    db.save_messages_batch(&[MessageRecord {
        id: "search_index_message".to_string(),
        account_id,
        folder_id,
        server_uid: 1,
        server_uidl: None,
        sender_name: "Lunar Research".to_string(),
        sender_address: "research@example.org".to_string(),
        to_recipients: vec!["search@example.org".to_string()],
        cc_recipients: Vec::new(),
        bcc_recipients: Vec::new(),
        subject: "Rocket launch update".to_string(),
        snippet: "Launch window confirmed".to_string(),
        body_text: "The rocket is ready for launch.".to_string(),
        body_html: None,
        timestamp: 1_700_000_000_000,
        is_read: false,
        is_starred: false,
        is_important: false,
        is_draft: false,
        has_attachments: false,
        size_bytes: 128,
        attachments: Vec::new(),
        tag_ids: Vec::new(),
    }])
    .unwrap();

    let make_query = |term: &str, use_index: bool| SearchQuery {
        sender: None,
        recipient: None,
        subject: None,
        body: None,
        account_id: None,
        tag_id: None,
        has_attachments: None,
        is_read: None,
        date_from_ms: None,
        date_to_ms: None,
        quick_query: Some(term.to_string()),
        use_index: Some(use_index),
        limit: Some(50),
    };

    assert_eq!(
        db.search_messages(&make_query("rocket", true))
            .unwrap()
            .len(),
        1
    );
    assert!(db
        .search_messages(&make_query("ock", true))
        .unwrap()
        .is_empty());
    assert_eq!(
        db.search_messages(&make_query("ock", false)).unwrap().len(),
        1
    );

    drop(db);
    let _ = std::fs::remove_file(&db_path);
}

#[test]
fn test_database_account_persistence_and_restart() {
    let mut db_path = temp_dir();
    db_path.push(format!("test_mail_{}.db", Uuid::new_v4().simple()));
    let account_id = format!("acc_{}", Uuid::new_v4().simple());

    {
        let db = MailDatabase::new(&db_path).unwrap();
        assert_eq!(db.get_accounts().unwrap().len(), 0);

        let account = AccountRecord {
            id: account_id.clone(),
            email: "test.user@example.org".to_string(),
            display_name: "Test User".to_string(),
            provider_type: "genericImap".to_string(),
            incoming_protocol: "imap".to_string(),
            auth_mode: "oauth2".to_string(),
            imap_host: "imap.example.org".to_string(),
            imap_port: 993,
            imap_ssl: true,
            smtp_host: "smtp.example.org".to_string(),
            smtp_port: 465,
            smtp_ssl: true,
            is_active: true,
            created_at: 1700000000000,

            incoming_username: Some("test.user@example.org".to_string()),
            incoming_security: "ssl_tls".to_string(),
            smtp_username: Some("test.user@example.org".to_string()),
            smtp_security: "ssl_tls".to_string(),
            smtp_auth_mode: "password".to_string(),
            leave_on_server: true,
            oauth_config_json: None,
        };
        db.insert_account(&account).unwrap();
    }

    // Simulate application restart by reopening the same SQLite database file
    {
        let db_reopened = MailDatabase::new(&db_path).unwrap();
        let accounts = db_reopened.get_accounts().unwrap();
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].email, "test.user@example.org");
        assert_eq!(accounts[0].display_name, "Test User");
        assert_eq!(accounts[0].incoming_protocol, "imap");
        assert_eq!(accounts[0].auth_mode, "oauth2");

        db_reopened.delete_account(&account_id).unwrap();
        assert_eq!(db_reopened.get_accounts().unwrap().len(), 0);
    }

    let _ = std::fs::remove_file(&db_path);
}

#[test]
fn test_sync_diagnostics_persist_exact_errors_and_cascade_with_account() {
    let mut db_path = temp_dir();
    db_path.push(format!(
        "test_sync_diagnostics_{}.db",
        Uuid::new_v4().simple()
    ));
    let account_id = format!("acc_{}", Uuid::new_v4().simple());
    let diagnostic = SyncDiagnosticRecord {
        id: 0,
        account_id: account_id.clone(),
        account_name: "Diagnostic Account".to_string(),
        account_email: "diagnostics@example.org".to_string(),
        started_at_ms: 1700000000000,
        completed_at_ms: 1700000001000,
        status: "auth_required".to_string(),
        messages_discovered: 4,
        messages_downloaded: 1,
        messages_skipped: 1,
        messages_failed: 2,
        failed_operation: Some("authentication".to_string()),
        errors: vec!["IMAP login rejected: invalid credentials".to_string()],
    };

    {
        let db = MailDatabase::new(&db_path).unwrap();
        db.insert_account(&AccountRecord {
            id: account_id.clone(),
            email: diagnostic.account_email.clone(),
            display_name: diagnostic.account_name.clone(),
            provider_type: "genericImap".to_string(),
            incoming_protocol: "imap".to_string(),
            auth_mode: "password".to_string(),
            imap_host: "imap.example.org".to_string(),
            imap_port: 993,
            imap_ssl: true,
            smtp_host: "smtp.example.org".to_string(),
            smtp_port: 465,
            smtp_ssl: true,
            is_active: true,
            created_at: diagnostic.started_at_ms,

            incoming_username: Some(diagnostic.account_email.clone()),
            incoming_security: "ssl_tls".to_string(),
            smtp_username: Some(diagnostic.account_email.clone()),
            smtp_security: "ssl_tls".to_string(),
            smtp_auth_mode: "password".to_string(),
            leave_on_server: true,
            oauth_config_json: None,
        })
        .unwrap();
        db.update_account_sync_status(&AccountSyncStatusRecord {
            account_id: account_id.clone(),
            last_sync_time: diagnostic.started_at_ms,
            sync_status: "up_to_date".to_string(),
            last_error: None,
            messages_retrieved: 3,
            messages_updated: 0,
        })
        .unwrap();
        db.update_account_sync_status(&AccountSyncStatusRecord {
            account_id: account_id.clone(),
            last_sync_time: diagnostic.completed_at_ms,
            sync_status: "partial".to_string(),
            last_error: Some("A message failed".to_string()),
            messages_retrieved: 1,
            messages_updated: 0,
        })
        .unwrap();
        db.insert_sync_diagnostic(&diagnostic).unwrap();
        let account_status = db.get_account_sync_status(&account_id).unwrap().unwrap();
        assert_eq!(account_status.last_sync_time, diagnostic.started_at_ms);
        assert_eq!(account_status.sync_status, "partial");
    }

    let db = MailDatabase::new(&db_path).unwrap();
    let records = db.get_sync_diagnostics(&account_id, 20).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].started_at_ms, diagnostic.started_at_ms);
    assert_eq!(records[0].completed_at_ms, diagnostic.completed_at_ms);
    assert_eq!(records[0].messages_failed, 2);
    assert_eq!(
        records[0].failed_operation.as_deref(),
        Some("authentication")
    );
    assert_eq!(records[0].errors, diagnostic.errors);

    db.delete_account(&account_id).unwrap();
    assert!(db.get_sync_diagnostics(&account_id, 20).unwrap().is_empty());
    let _ = std::fs::remove_file(&db_path);
}

#[test]
fn test_pagination_mailbox_counts_and_sent_no_collision() {
    let mut db_path = temp_dir();
    db_path.push(format!("test_counts_{}.db", Uuid::new_v4().simple()));
    let db = MailDatabase::new(&db_path).unwrap();

    let account_id = "acc_counts_test";
    db.insert_account(&AccountRecord {
        id: account_id.to_string(),
        email: "counts@example.org".to_string(),
        display_name: "Counts Tester".to_string(),
        provider_type: "genericImap".to_string(),
        incoming_protocol: "imap".to_string(),
        auth_mode: "password".to_string(),
        imap_host: "imap.example.org".to_string(),
        imap_port: 993,
        imap_ssl: true,
        smtp_host: "smtp.example.org".to_string(),
        smtp_port: 465,
        smtp_ssl: true,
        is_active: true,
        created_at: 1700000000000,

        incoming_username: Some("counts@example.org".to_string()),
        incoming_security: "ssl_tls".to_string(),
        smtp_username: Some("counts@example.org".to_string()),
        smtp_security: "ssl_tls".to_string(),
        smtp_auth_mode: "password".to_string(),
        leave_on_server: true,
        oauth_config_json: None,
    })
    .unwrap();

    let inbox_id = db
        .ensure_account_folder(account_id, "inbox", "Inbox", "INBOX")
        .unwrap();
    let sent_id = db
        .ensure_account_folder(account_id, "sent", "Sent", "Sent")
        .unwrap();

    let mut messages = Vec::new();
    for i in 1..=128 {
        messages.push(MessageRecord {
            id: format!("msg_{}_{}_{}", account_id, inbox_id, i),
            account_id: account_id.to_string(),
            folder_id: inbox_id.clone(),
            server_uid: i as u32,
            server_uidl: None,
            sender_name: format!("Sender {}", i),
            sender_address: format!("sender{}@example.org", i),
            to_recipients: vec!["counts@example.org".to_string()],
            cc_recipients: Vec::new(),
            bcc_recipients: Vec::new(),
            subject: format!("Test Message #{}", i),
            snippet: format!("Snippet #{}", i),
            body_text: format!("Body #{}", i),
            body_html: None,
            timestamp: 1700000000000 + (i as i64 * 1000),
            is_read: i % 2 == 0,
            is_starred: i <= 5,
            is_important: i <= 3,
            is_draft: false,
            has_attachments: false,
            size_bytes: 512,
            attachments: Vec::new(),
            tag_ids: Vec::new(),
        });
    }

    // Two sent messages with server_uid=0 must both persist without colliding
    for s in 1..=2 {
        messages.push(MessageRecord {
            id: format!("msg_sent_{}", s),
            account_id: account_id.to_string(),
            folder_id: sent_id.clone(),
            server_uid: 0,
            server_uidl: None,
            sender_name: "Counts Tester".to_string(),
            sender_address: "counts@example.org".to_string(),
            to_recipients: vec!["friend@example.org".to_string()],
            cc_recipients: Vec::new(),
            bcc_recipients: Vec::new(),
            subject: format!("Sent Email #{}", s),
            snippet: "Sent snippet".to_string(),
            body_text: "Sent body".to_string(),
            body_html: None,
            timestamp: 1700000900000 + (s as i64 * 1000),
            is_read: true,
            is_starred: false,
            is_important: false,
            is_draft: false,
            has_attachments: false,
            size_bytes: 128,
            attachments: Vec::new(),
            tag_ids: Vec::new(),
        });
    }

    db.save_messages_batch(&messages).unwrap();

    let page1 = db.get_messages(&inbox_id, 64, 0).unwrap();
    let page2 = db.get_messages(&inbox_id, 64, 64).unwrap();
    assert_eq!(page1.len(), 64);
    assert_eq!(page2.len(), 64);
    assert_ne!(page1[0].id, page2[0].id);

    let counts = db.get_mailbox_counts().unwrap();
    assert_eq!(counts.unified_inbox_total, 128);
    assert_eq!(counts.unified_inbox_unread, 64);
    assert_eq!(counts.sent_total, 2);
    assert_eq!(counts.starred_total, 5);
    assert_eq!(counts.important_total, 3);
    assert_eq!(counts.all_mail_total, 130);
    assert_eq!(counts.account_counts.len(), 1);
    assert_eq!(counts.account_counts[0].total_count, 130);
    assert_eq!(counts.account_counts[0].unread_count, 64);

    let _ = std::fs::remove_file(&db_path);
}

#[tokio::test]
async fn test_controlled_imap_pop3_smtp_end_to_end() {
    // 1. Start controlled local IMAP server
    let imap_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let imap_port = imap_listener.local_addr().unwrap().port();

    let raw_rfc822 = concat!(
        "From: \"Real Sender\" <sender@example.org>\r\n",
        "To: receiver@example.org\r\n",
        "Subject: Controlled IMAP Integration Test\r\n",
        "Date: Fri, 28 Nov 2026 09:00:00 +0000\r\n",
        "Content-Type: text/html; charset=utf-8\r\n",
        "\r\n",
        "<html><body><p>Hello from controlled IMAP server!</p></body></html>\r\n"
    );

    tokio::spawn(async move {
        for _ in 0..4 {
            let Ok((socket, _)) = imap_listener.accept().await else {
                break;
            };
            let raw_msg = raw_rfc822.to_string();
            tokio::spawn(async move {
                let (r, mut w) = socket.into_split();
                let mut reader = BufReader::new(r);
                let _ = w
                    .write_all(b"* OK [CAPABILITY IMAP4rev1] Controlled IMAP Ready\r\n")
                    .await;
                let mut line = String::new();
                while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                    let trimmed = line.trim().to_string();
                    let tag = trimmed.split_whitespace().next().unwrap_or("A0");
                    let upper = trimmed.to_uppercase();
                    if upper.contains(" LOGIN ") {
                        let _ = w
                            .write_all(format!("{} OK LOGIN completed\r\n", tag).as_bytes())
                            .await;
                    } else if upper.contains(" LIST ") {
                        let _ = w
                            .write_all(b"* LIST (\\HasNoChildren) \"/\" \"INBOX\"\r\n")
                            .await;
                        let _ = w
                            .write_all(b"* LIST (\\Noselect) \"/\" \"[Gmail]\"\r\n")
                            .await;
                        let _ = w.write_all(b"* LIST (\\Sent) \"/\" \"Sent\"\r\n").await;
                        let _ = w
                            .write_all(format!("{} OK LIST completed\r\n", tag).as_bytes())
                            .await;
                    } else if upper.contains(" SELECT ") {
                        let _ = w.write_all(b"* 1 EXISTS\r\n* OK [UIDVALIDITY 42] Ok\r\n* OK [UIDNEXT 2] Ok\r\n").await;
                        let _ = w
                            .write_all(
                                format!("{} OK [READ-WRITE] SELECT completed\r\n", tag).as_bytes(),
                            )
                            .await;
                    } else if upper.contains(" UID SEARCH ALL") {
                        let _ = w.write_all(b"* SEARCH 10\r\n").await;
                        let _ = w
                            .write_all(format!("{} OK SEARCH completed\r\n", tag).as_bytes())
                            .await;
                    } else if upper.contains(" UID SEARCH ") {
                        let _ = w.write_all(b"* SEARCH\r\n").await;
                        let _ = w
                            .write_all(format!("{} OK SEARCH completed\r\n", tag).as_bytes())
                            .await;
                    } else if upper.contains(" UID FETCH ") {
                        let resp = format!(
                            "* 1 FETCH (UID 10 FLAGS () INTERNALDATE \"28-Nov-2026 09:00:00 +0000\" RFC822.SIZE {} BODY[] {{{}}}\r\n{})\r\n{} OK FETCH completed\r\n",
                            raw_msg.len(),
                            raw_msg.len(),
                            raw_msg,
                            tag
                        );
                        let _ = w.write_all(resp.as_bytes()).await;
                    } else if upper.contains(" LOGOUT") {
                        let _ = w.write_all(b"* BYE Logging out\r\n").await;
                        let _ = w
                            .write_all(format!("{} OK LOGOUT completed\r\n", tag).as_bytes())
                            .await;
                        break;
                    } else {
                        let _ = w.write_all(format!("{} OK\r\n", tag).as_bytes()).await;
                    }
                    line.clear();
                }
            });
        }
    });

    // 2. Start controlled local POP3 server
    let pop_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let pop_port = pop_listener.local_addr().unwrap().port();
    let pop_raw = concat!(
        "From: POP Sender <pop@example.org>\r\n",
        "To: receiver@example.org\r\n",
        "Subject: Controlled POP3 Message\r\n",
        "\r\n",
        "POP3 plain text body\r\n"
    );

    tokio::spawn(async move {
        for _ in 0..3 {
            let Ok((socket, _)) = pop_listener.accept().await else {
                break;
            };
            let msg = pop_raw.to_string();
            tokio::spawn(async move {
                let (r, mut w) = socket.into_split();
                let mut reader = BufReader::new(r);
                let _ = w.write_all(b"+OK Controlled POP3 Ready\r\n").await;
                let mut line = String::new();
                while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                    let cmd = line.trim().to_uppercase();
                    if cmd.starts_with("USER ") || cmd.starts_with("PASS ") {
                        let _ = w.write_all(b"+OK\r\n").await;
                    } else if cmd == "UIDL" {
                        let _ = w.write_all(b"+OK\r\n1 uidl-abc-123\r\n.\r\n").await;
                    } else if cmd.starts_with("RETR ") {
                        let resp = format!("+OK {} octets\r\n{}.\r\n", msg.len(), msg);
                        let _ = w.write_all(resp.as_bytes()).await;
                    } else if cmd == "QUIT" {
                        let _ = w.write_all(b"+OK Bye\r\n").await;
                        break;
                    } else {
                        let _ = w.write_all(b"-ERR Unknown\r\n").await;
                    }
                    line.clear();
                }
            });
        }
    });

    // 3. Start controlled local SMTP server
    let smtp_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let smtp_port = smtp_listener.local_addr().unwrap().port();
    let smtp_received = Arc::new(Mutex::new(Vec::<String>::new()));
    let smtp_received_clone = smtp_received.clone();

    tokio::spawn(async move {
        for _ in 0..2 {
            let Ok((socket, _)) = smtp_listener.accept().await else {
                break;
            };
            let store = smtp_received_clone.clone();
            tokio::spawn(async move {
                let (r, mut w) = socket.into_split();
                let mut reader = BufReader::new(r);
                let _ = w.write_all(b"220 localhost ESMTP Controlled\r\n").await;
                let mut line = String::new();
                let mut in_data = false;
                let mut data_buf = String::new();
                while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                    let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
                    if in_data {
                        if trimmed == "." {
                            in_data = false;
                            store.lock().unwrap().push(data_buf.clone());
                            data_buf.clear();
                            let _ = w.write_all(b"250 2.0.0 Ok: queued\r\n").await;
                        } else {
                            data_buf.push_str(&line);
                        }
                    } else {
                        let upper = trimmed.to_uppercase();
                        if upper.starts_with("EHLO") || upper.starts_with("HELO") {
                            let _ = w
                                .write_all(b"250-localhost\r\n250 AUTH PLAIN LOGIN\r\n")
                                .await;
                        } else if upper.starts_with("AUTH PLAIN") {
                            let _ = w
                                .write_all(b"235 2.7.0 Authentication successful\r\n")
                                .await;
                        } else if upper.starts_with("MAIL FROM:") || upper.starts_with("RCPT TO:") {
                            let _ = w.write_all(b"250 2.1.0 Ok\r\n").await;
                        } else if upper == "DATA" {
                            in_data = true;
                            let _ = w
                                .write_all(b"354 End data with <CR><LF>.<CR><LF>\r\n")
                                .await;
                        } else if upper == "QUIT" {
                            let _ = w.write_all(b"221 2.0.0 Bye\r\n").await;
                            break;
                        } else {
                            let _ = w.write_all(b"250 Ok\r\n").await;
                        }
                    }
                    line.clear();
                }
            });
        }
    });

    // Test IMAP list_folders skips \Noselect and sync_folder fetches + deduplicates
    let imap_cfg = ImapSessionConfig {
        host: "127.0.0.1".to_string(),
        port: imap_port,
        ssl: false,
        username: "receiver@example.org".to_string(),
        password: "secret".to_string(),
        use_oauth2: false,
    };

    let folders = CelestialImapClient::list_folders("acc_1", &imap_cfg)
        .await
        .unwrap();
    assert_eq!(folders.len(), 2); // INBOX and Sent, [Gmail] \Noselect skipped
    let first_sync =
        CelestialImapClient::sync_folder("acc_1", "fld_acc_1_inbox", "INBOX", 0, 0, 50, &imap_cfg)
            .await
            .unwrap();
    assert_eq!(first_sync.messages.len(), 1);
    assert_eq!(
        first_sync.messages[0].subject,
        "Controlled IMAP Integration Test"
    );
    assert!(first_sync.messages[0]
        .body_text
        .contains("Hello from controlled IMAP server!"));
    assert_eq!(first_sync.highest_uid, 10);

    // Second sync with highest_uid=10 yields 0 duplicates
    let second_sync = CelestialImapClient::sync_folder(
        "acc_1",
        "fld_acc_1_inbox",
        "INBOX",
        10,
        42,
        50,
        &imap_cfg,
    )
    .await
    .unwrap();
    assert_eq!(second_sync.messages.len(), 0);

    // Test POP3 sync + UIDL deduplication
    let pop_cfg = Pop3SessionConfig {
        host: "127.0.0.1".to_string(),
        port: pop_port,
        ssl: false,
        starttls: false,
        username: "receiver@example.org".to_string(),
        password: "secret".to_string(),
        use_oauth2: false,
        leave_on_server: true,
    };
    let pop_msgs =
        CelestialPop3Client::sync_messages("acc_2", "fld_acc_2_inbox", &[], &pop_cfg, 50)
            .await
            .unwrap();
    assert_eq!(pop_msgs.len(), 1);
    assert_eq!(pop_msgs[0].server_uidl.as_deref(), Some("uidl-abc-123"));
    let pop_resync = CelestialPop3Client::sync_messages(
        "acc_2",
        "fld_acc_2_inbox",
        &["uidl-abc-123".to_string()],
        &pop_cfg,
        50,
    )
    .await
    .unwrap();
    assert_eq!(pop_resync.len(), 0);

    // Test SMTP submission
    let smtp_cfg = SmtpSessionConfig {
        host: "127.0.0.1".to_string(),
        port: smtp_port,
        ssl: false,
        username: "receiver@example.org".to_string(),
        password: "secret".to_string(),
        use_oauth2: false,
    };
    let req = SendEmailRequest {
        from_name: "Test Receiver".to_string(),
        from_address: "receiver@example.org".to_string(),
        to: vec!["dest@example.org".to_string()],
        cc: Vec::new(),
        bcc: Vec::new(),
        subject: "Controlled SMTP Delivery".to_string(),
        body_text: "Real SMTP payload".to_string(),
        body_html: None,
        attachments: Vec::new(),
    };
    CelestialSmtpClient::send_email(&smtp_cfg, &req)
        .await
        .unwrap();
    let captured = smtp_received.lock().unwrap();
    assert_eq!(captured.len(), 1);
    assert!(captured[0].contains("Controlled SMTP Delivery"));
    assert!(captured[0].contains("Real SMTP payload"));
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((input.len() + 2) / 3 * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[tokio::test]
async fn test_xoauth2_imap_smtp_and_token_refresh() {
    use tokio::io::AsyncReadExt;

    // 1. Controlled OAuth token endpoint (loopback HTTP)
    let token_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let token_port = token_listener.local_addr().unwrap().port();
    let seen_refresh_body = Arc::new(Mutex::new(String::new()));
    let seen_refresh_clone = seen_refresh_body.clone();

    tokio::spawn(async move {
        if let Ok((mut socket, _)) = token_listener.accept().await {
            let mut buf = [0u8; 4096];
            let n = socket.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            *seen_refresh_clone.lock().unwrap() = req;
            let body = r#"{"access_token":"fresh-access-tok-999","expires_in":3600,"token_type":"Bearer"}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = socket.write_all(resp.as_bytes()).await;
        }
    });

    let expired_bundle = OAuthTokenBundle {
        access_token: "stale-token".to_string(),
        refresh_token: Some("refresh-tok-abc".to_string()),
        token_endpoint: Some(format!("http://127.0.0.1:{}/token", token_port)),
        client_id: Some("desktop-client-id-123".to_string()),
        client_secret: None,
        expires_at: Some(chrono::Utc::now().timestamp() - 60),
    };
    let bundle_json = serde_json::to_string(&expired_bundle).unwrap();
    let (fresh_token, use_oauth2) = OAuthTokenManager::resolve_secret(None, "oauth2", &bundle_json)
        .await
        .unwrap();
    assert!(use_oauth2);
    assert_eq!(fresh_token, "fresh-access-tok-999");
    let captured_refresh = seen_refresh_body.lock().unwrap().clone();
    assert!(captured_refresh.contains("grant_type=refresh_token"));
    assert!(captured_refresh.contains("refresh_token=refresh-tok-abc"));
    assert!(captured_refresh.contains("client_id=desktop-client-id-123"));

    let expected_sasl = format!(
        "user=oauth.user@gmail.com\x01auth=Bearer {}\x01\x01",
        fresh_token
    );
    let expected_b64 = base64_encode(expected_sasl.as_bytes());

    // 2. Controlled IMAP server verifying AUTHENTICATE XOAUTH2
    let imap_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let imap_port = imap_listener.local_addr().unwrap().port();
    let imap_b64 = expected_b64.clone();
    tokio::spawn(async move {
        if let Ok((socket, _)) = imap_listener.accept().await {
            let (r, mut w) = socket.into_split();
            let mut reader = BufReader::new(r);
            let _ = w
                .write_all(b"* OK [CAPABILITY IMAP4rev1 AUTH=XOAUTH2] XOAUTH2 IMAP Ready\r\n")
                .await;
            let mut line = String::new();
            let mut awaiting_sasl = false;
            let mut current_tag = String::new();
            while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                let trimmed = line.trim().to_string();
                if awaiting_sasl {
                    awaiting_sasl = false;
                    if trimmed == imap_b64 {
                        let _ = w
                            .write_all(
                                format!("{} OK AUTHENTICATE XOAUTH2 succeeded\r\n", current_tag)
                                    .as_bytes(),
                            )
                            .await;
                    } else {
                        let _ = w
                            .write_all(
                                format!("{} NO Invalid XOAUTH2 token\r\n", current_tag).as_bytes(),
                            )
                            .await;
                    }
                } else {
                    let parts: Vec<&str> = trimmed.split_whitespace().collect();
                    current_tag = parts.first().copied().unwrap_or("A0").to_string();
                    let upper = trimmed.to_uppercase();
                    if upper.contains("AUTHENTICATE XOAUTH2") {
                        awaiting_sasl = true;
                        let _ = w.write_all(b"+ \r\n").await;
                    } else if upper.contains("LOGOUT") {
                        let _ = w.write_all(b"* BYE\r\n").await;
                        let _ = w
                            .write_all(format!("{} OK LOGOUT\r\n", current_tag).as_bytes())
                            .await;
                        break;
                    } else {
                        let _ = w
                            .write_all(format!("{} OK\r\n", current_tag).as_bytes())
                            .await;
                    }
                }
                line.clear();
            }
        }
    });

    let imap_cfg = ImapSessionConfig {
        host: "127.0.0.1".to_string(),
        port: imap_port,
        ssl: false,
        username: "oauth.user@gmail.com".to_string(),
        password: fresh_token.clone(),
        use_oauth2: true,
    };
    CelestialImapClient::test_connection(&imap_cfg)
        .await
        .unwrap();

    // 3. Controlled SMTP server verifying AUTH XOAUTH2
    let smtp_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let smtp_port = smtp_listener.local_addr().unwrap().port();
    let smtp_b64 = expected_b64;
    let smtp_authed = Arc::new(Mutex::new(false));
    let smtp_authed_clone = smtp_authed.clone();
    tokio::spawn(async move {
        if let Ok((socket, _)) = smtp_listener.accept().await {
            let (r, mut w) = socket.into_split();
            let mut reader = BufReader::new(r);
            let _ = w.write_all(b"220 localhost ESMTP XOAUTH2\r\n").await;
            let mut line = String::new();
            while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                let trimmed = line.trim();
                let upper = trimmed.to_uppercase();
                if upper.starts_with("EHLO") {
                    let _ = w
                        .write_all(b"250-localhost\r\n250 AUTH XOAUTH2 PLAIN\r\n")
                        .await;
                } else if trimmed.starts_with("AUTH XOAUTH2 ") {
                    let token_part = trimmed.trim_start_matches("AUTH XOAUTH2 ").trim();
                    if token_part == smtp_b64 {
                        *smtp_authed_clone.lock().unwrap() = true;
                        let _ = w.write_all(b"235 2.7.0 Accepted\r\n").await;
                    } else {
                        let _ = w
                            .write_all(b"535 5.7.8 Authentication credentials invalid\r\n")
                            .await;
                    }
                } else if upper == "QUIT" {
                    let _ = w.write_all(b"221 2.0.0 Bye\r\n").await;
                    break;
                } else {
                    let _ = w.write_all(b"250 Ok\r\n").await;
                }
                line.clear();
            }
        }
    });

    let smtp_cfg = SmtpSessionConfig {
        host: "127.0.0.1".to_string(),
        port: smtp_port,
        ssl: false,
        username: "oauth.user@gmail.com".to_string(),
        password: fresh_token,
        use_oauth2: true,
    };
    CelestialSmtpClient::test_connection(&smtp_cfg)
        .await
        .unwrap();
    assert!(*smtp_authed.lock().unwrap());
}

#[tokio::test]
async fn test_imap_backfill_special_use_attachments_calendar_and_tasks() {
    use celestial_mail_engine::storage::models::{CalendarEventRecord, TaskRecord};

    // 1. Verify OAuthTokenManager includes client_secret only when present
    let token_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let token_port = token_listener.local_addr().unwrap().port();
    let captured_secret_body = Arc::new(Mutex::new(String::new()));
    let captured_clone = captured_secret_body.clone();
    tokio::spawn(async move {
        if let Ok((mut socket, _)) = token_listener.accept().await {
            let mut buf = [0u8; 4096];
            let n = tokio::io::AsyncReadExt::read(&mut socket, &mut buf)
                .await
                .unwrap_or(0);
            *captured_clone.lock().unwrap() = String::from_utf8_lossy(&buf[..n]).to_string();
            let body = r#"{"access_token":"tok-with-secret","expires_in":3600}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = socket.write_all(resp.as_bytes()).await;
        }
    });

    let refreshed = OAuthTokenManager::refresh_access_token_with_secret(
        &format!("http://127.0.0.1:{}/token", token_port),
        "google-client-id",
        Some("google-desktop-secret"),
        "refresh-tok",
    )
    .await
    .unwrap();
    assert_eq!(refreshed.access_token, "tok-with-secret");
    assert!(captured_secret_body
        .lock()
        .unwrap()
        .contains("client_secret=google-desktop-secret"));

    // 2. Verify IMAP SPECIAL-USE + no-collision folders + >100 UID resumable backfill + attachment extraction
    let imap_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let imap_port = imap_listener.local_addr().unwrap().port();
    let mime_with_att = concat!(
        "From: \"Sender\" <s@example.org>\r\n",
        "To: receiver@example.org\r\n",
        "Subject: Backfill & Attachment Test\r\n",
        "MIME-Version: 1.0\r\n",
        "Content-Type: multipart/mixed; boundary=\"B123\"\r\n",
        "\r\n",
        "--B123\r\n",
        "Content-Type: text/plain; charset=utf-8\r\n",
        "\r\n",
        "Hello body\r\n",
        "--B123\r\n",
        "Content-Type: text/plain; name=\"hello.txt\"\r\n",
        "Content-Disposition: attachment; filename=\"hello.txt\"\r\n",
        "\r\n",
        "ATTACHMENT-PAYLOAD\r\n",
        "--B123--\r\n"
    );

    tokio::spawn(async move {
        for _ in 0..4 {
            let Ok((socket, _)) = imap_listener.accept().await else {
                break;
            };
            let raw_msg = mime_with_att.to_string();
            tokio::spawn(async move {
                let (r, mut w) = socket.into_split();
                let mut reader = BufReader::new(r);
                let _ = w.write_all(b"* OK IMAP Backfill Ready\r\n").await;
                let mut line = String::new();
                while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                    let trimmed = line.trim().to_string();
                    let tag = trimmed.split_whitespace().next().unwrap_or("A0");
                    let upper = trimmed.to_uppercase();
                    if upper.contains(" LIST ") {
                        let _ = w
                            .write_all(b"* LIST (\\HasNoChildren) \"/\" \"INBOX\"\r\n")
                            .await;
                        let _ = w
                            .write_all(b"* LIST (\\Sent) \"/\" \"[Gmail]/Sent Mail\"\r\n")
                            .await;
                        let _ = w
                            .write_all(b"* LIST (\\All) \"/\" \"[Gmail]/All Mail\"\r\n")
                            .await;
                        let _ = w
                            .write_all(b"* LIST () \"/\" \"Client Sent Archive\"\r\n")
                            .await;
                        let _ = w
                            .write_all(format!("{} OK LIST completed\r\n", tag).as_bytes())
                            .await;
                    } else if upper.contains(" SELECT ") {
                        let _ = w
                            .write_all(b"* 120 EXISTS\r\n* OK [UIDVALIDITY 77] Ok\r\n")
                            .await;
                        let _ = w
                            .write_all(
                                format!("{} OK [READ-WRITE] SELECT completed\r\n", tag).as_bytes(),
                            )
                            .await;
                    } else if upper.contains(" UID SEARCH ALL") {
                        let all_uids = (1..=120)
                            .map(|u| u.to_string())
                            .collect::<Vec<_>>()
                            .join(" ");
                        let _ = w
                            .write_all(format!("* SEARCH {}\r\n", all_uids).as_bytes())
                            .await;
                        let _ = w
                            .write_all(format!("{} OK SEARCH completed\r\n", tag).as_bytes())
                            .await;
                    } else if upper.contains(" UID SEARCH UID 1:20") {
                        let older_uids = (1..=20)
                            .map(|u| u.to_string())
                            .collect::<Vec<_>>()
                            .join(" ");
                        let _ = w
                            .write_all(format!("* SEARCH {}\r\n", older_uids).as_bytes())
                            .await;
                        let _ = w
                            .write_all(format!("{} OK SEARCH completed\r\n", tag).as_bytes())
                            .await;
                    } else if upper.contains(" UID SEARCH ") {
                        let _ = w.write_all(b"* SEARCH\r\n").await;
                        let _ = w
                            .write_all(format!("{} OK SEARCH completed\r\n", tag).as_bytes())
                            .await;
                    } else if upper.contains(" UID FETCH ") {
                        // Extract requested UID set cleanly from "<tag> UID FETCH <set> ..."
                        let parts: Vec<&str> = trimmed.split_whitespace().collect();
                        let uid_set_str = parts.get(3).copied().unwrap_or("1");
                        for (idx, uid_str) in uid_set_str.split(',').enumerate() {
                            if let Ok(uid) = uid_str.parse::<u32>() {
                                let resp = format!(
                                    "* {} FETCH (UID {} FLAGS () INTERNALDATE \"28-Nov-2026 09:00:00 +0000\" RFC822.SIZE {} BODY[] {{{}}}\r\n{})\r\n",
                                    idx + 1,
                                    uid,
                                    raw_msg.len(),
                                    raw_msg.len(),
                                    raw_msg
                                );
                                let _ = w.write_all(resp.as_bytes()).await;
                            }
                        }
                        let _ = w
                            .write_all(format!("{} OK FETCH completed\r\n", tag).as_bytes())
                            .await;
                    } else if upper.contains(" LOGOUT") {
                        let _ = w
                            .write_all(format!("{} OK LOGOUT\r\n", tag).as_bytes())
                            .await;
                        break;
                    } else {
                        let _ = w.write_all(format!("{} OK\r\n", tag).as_bytes()).await;
                    }
                    line.clear();
                }
            });
        }
    });

    let cfg = ImapSessionConfig {
        host: "127.0.0.1".to_string(),
        port: imap_port,
        ssl: false,
        username: "u@gmail.com".to_string(),
        password: "secret".to_string(),
        use_oauth2: false,
    };

    let folders = CelestialImapClient::list_folders("acc_g", &cfg)
        .await
        .unwrap();
    assert_eq!(folders.len(), 4);
    assert!(folders
        .iter()
        .any(|f| f.server_path == "[Gmail]/Sent Mail" && f.folder_type == "sent"));
    assert!(folders
        .iter()
        .any(|f| f.server_path == "[Gmail]/All Mail" && f.folder_type == "all_mail"));
    assert!(folders
        .iter()
        .any(|f| f.server_path == "Client Sent Archive" && f.folder_type == "custom"));

    let temp_dir = std::env::temp_dir().join(format!(
        "celestial_backfill_{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&temp_dir).unwrap();
    let db_path = temp_dir.join("test.db");

    {
        let db = MailDatabase::new(&db_path).unwrap();
        let sync1 = CelestialImapClient::sync_folder_with_options(
            "acc_g",
            "fld_acc_g_inbox",
            "INBOX",
            0,
            0,
            0,
            50,
            Some(&temp_dir),
            &cfg,
        )
        .await
        .unwrap();
        assert_eq!(sync1.messages.len(), 100);
        assert_eq!(sync1.highest_uid, 120);
        assert_eq!(sync1.backfill_cursor_uid, 21);

        // Attachment bytes were written to disk and linked in AttachmentRecord
        let saved_att_path = sync1.attachments[0].local_path.as_ref().unwrap();
        assert!(std::path::Path::new(saved_att_path).exists());
        assert_eq!(
            std::fs::read_to_string(saved_att_path).unwrap(),
            "ATTACHMENT-PAYLOAD"
        );

        // Second sync fetches remaining 20 older UIDs (1..=20)
        let sync2 = CelestialImapClient::sync_folder_with_options(
            "acc_g",
            "fld_acc_g_inbox",
            "INBOX",
            sync1.highest_uid,
            sync1.uid_validity,
            sync1.backfill_cursor_uid,
            50,
            Some(&temp_dir),
            &cfg,
        )
        .await
        .unwrap();
        assert_eq!(sync2.messages.len(), 20);
        assert_eq!(sync2.backfill_cursor_uid, 0);

        // Verify Calendar Event + Task SQLite persistence across restart
        let now = chrono::Utc::now().timestamp_millis();
        db.save_event(&CalendarEventRecord {
            id: "evt_persist_1".to_string(),
            calendar_id: "cal_default_personal".to_string(),
            title: "Audited Event".to_string(),
            description: "Desc".to_string(),
            location: "Home".to_string(),
            start_time: now,
            end_time: now + 3600_000,
            is_all_day: false,
            color: "#38BDF8".to_string(),
            recurrence_rule: None,
            reminders: None,
            created_at: now,
            updated_at: now,
        })
        .unwrap();

        db.save_task(&TaskRecord {
            id: "tsk_persist_1".to_string(),
            list_name: "General".to_string(),
            title: "Audited Task".to_string(),
            notes: "Note".to_string(),
            due_date: Some(now),
            priority: "High".to_string(),
            reminder: "None".to_string(),
            is_completed: true,
            subtasks_json: "[]".to_string(),
            created_at: now,
            updated_at: now,
        })
        .unwrap();
    }

    // Reopen database and confirm Calendar & Task rows persisted
    {
        let db2 = MailDatabase::new(&db_path).unwrap();
        let events = db2.get_events(0, i64::MAX).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].title, "Audited Event");
        let tasks = db2.get_tasks().unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].title, "Audited Task");
        assert!(tasks[0].is_completed);
    }

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn test_settings_sqlite_persistence_migration_and_error_handling() {
    let temp_dir = temp_dir().join(format!(
        "celestial_settings_persist_{}",
        Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&temp_dir).unwrap();
    let db_path = temp_dir.join("celestial_mail.db");

    // 1. Save comprehensive settings, close DB, reopen, and verify exact restoration
    {
        let db = MailDatabase::new(&db_path).unwrap();
        db.set_setting("theme_mode", "light").unwrap();
        db.set_setting("wallpaper", "ocean").unwrap();
        db.set_setting("notify_new_mail", "false").unwrap();
        db.set_setting("notify_sync_errors", "true").unwrap();
        db.set_setting("notify_sound", "true").unwrap();
        db.set_setting("download_speed_limit", "1048576").unwrap();
        db.set_setting("sync_interval", "Every 10 minutes").unwrap();
        db.set_setting("attachment_directory", r"C:\CustomAttachments")
            .unwrap();
        db.set_setting("block_remote_images", "false").unwrap();
        db.set_setting("block_tracking", "false").unwrap();
        db.set_setting("max_messages_per_sync", "250").unwrap();
        db.set_setting("pop3_leave_on_server", "false").unwrap();
        db.set_setting("pop3_delete_after_download", "true")
            .unwrap();
        db.set_setting("retry_failed_downloads", "false").unwrap();
        // Missing setting returns None
        assert_eq!(db.get_setting("missing_key").unwrap(), None);
    }

    {
        let db_reopened = MailDatabase::new(&db_path).unwrap();
        let all = db_reopened.get_all_settings().unwrap();
        assert_eq!(all.get("theme_mode").map(String::as_str), Some("light"));
        assert_eq!(all.get("wallpaper").map(String::as_str), Some("ocean"));
        assert_eq!(
            all.get("notify_new_mail").map(String::as_str),
            Some("false")
        );
        assert_eq!(
            all.get("notify_sync_errors").map(String::as_str),
            Some("true")
        );
        assert_eq!(all.get("notify_sound").map(String::as_str), Some("true"));
        assert_eq!(
            all.get("download_speed_limit").map(String::as_str),
            Some("1048576")
        );
        assert_eq!(
            all.get("sync_interval").map(String::as_str),
            Some("Every 10 minutes")
        );
        assert_eq!(
            all.get("attachment_directory").map(String::as_str),
            Some(r"C:\CustomAttachments")
        );
        assert_eq!(
            all.get("block_remote_images").map(String::as_str),
            Some("false")
        );
        assert_eq!(all.get("block_tracking").map(String::as_str), Some("false"));
        assert_eq!(
            all.get("max_messages_per_sync").map(String::as_str),
            Some("250")
        );
        assert_eq!(
            all.get("pop3_leave_on_server").map(String::as_str),
            Some("false")
        );
        assert_eq!(
            all.get("pop3_delete_after_download").map(String::as_str),
            Some("true")
        );
        assert_eq!(
            all.get("retry_failed_downloads").map(String::as_str),
            Some("false")
        );
        assert_eq!(db_reopened.get_setting("missing_key").unwrap(), None);

        // Invalid values stored in DB do not crash or get overwritten
        db_reopened
            .set_setting("download_speed_limit", "not-a-number")
            .unwrap();
        assert_eq!(
            db_reopened
                .get_setting("download_speed_limit")
                .unwrap()
                .as_deref(),
            Some("not-a-number")
        );
    }

    // 2. Database write failure must return Err (never silently succeed)
    let bad_path = temp_dir
        .join("nonexistent_parent_dir")
        .join("sub")
        .join("bad.db");
    assert!(MailDatabase::new(&bad_path).is_err());

    // 3. Database migration preserves existing user_version=0 settings rows
    let legacy_db_path = temp_dir.join("legacy.db");
    {
        let conn = rusqlite::Connection::open(&legacy_db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO settings (key, value) VALUES ('oauth.client_id.gmail', 'test-client-id');
             INSERT INTO settings (key, value) VALUES ('theme_mode', 'dark');
             PRAGMA user_version = 0;",
        )
        .unwrap();
    }
    {
        let migrated = MailDatabase::new(&legacy_db_path).unwrap();
        assert_eq!(
            migrated
                .get_setting("oauth.client_id.gmail")
                .unwrap()
                .as_deref(),
            Some("test-client-id")
        );
        assert_eq!(
            migrated.get_setting("theme_mode").unwrap().as_deref(),
            Some("dark")
        );
    }
    let conn_check = rusqlite::Connection::open(&legacy_db_path).unwrap();
    let ver: i64 = conn_check
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(ver, 4);

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn test_rules_and_folder_management() {
    use celestial_mail_engine::storage::rules::{
        apply_rules_to_messages, MailRuleRecord, RuleAction, RuleCondition,
    };

    let temp_dir = std::env::temp_dir().join(format!("celestial_rules_{}", Uuid::new_v4()));
    let _ = std::fs::create_dir_all(&temp_dir);
    let db = MailDatabase::new(temp_dir.join("rules.db")).unwrap();

    let acc_id = "acc_rules_1";
    db.insert_account(&AccountRecord {
        id: acc_id.to_string(),
        email: "user@example.com".to_string(),
        display_name: "User".to_string(),
        provider_type: "generic_pop3".to_string(),
        incoming_protocol: "pop3".to_string(),
        auth_mode: "password".to_string(),
        imap_host: "".to_string(),
        imap_port: 993,
        imap_ssl: true,
        smtp_host: "smtp.example.com".to_string(),
        smtp_port: 465,
        smtp_ssl: true,
        is_active: true,
        created_at: 1000,

        incoming_username: Some("user@example.com".to_string()),
        incoming_security: "ssl_tls".to_string(),
        smtp_username: Some("user@example.com".to_string()),
        smtp_security: "ssl_tls".to_string(),
        smtp_auth_mode: "password".to_string(),
        leave_on_server: true,
        oauth_config_json: None,
    })
    .unwrap();

    let inbox_id = db
        .ensure_account_folder(acc_id, "inbox", "Inbox", "Inbox")
        .unwrap();
    let work = db.create_folder(acc_id, "Work", None, true).unwrap();
    let sub = db
        .create_folder(acc_id, "Projects", Some(&work.id), true)
        .unwrap();
    assert_eq!(sub.parent_id.as_deref(), Some(work.id.as_str()));

    // Circular move guard: cannot move parent into its child
    assert!(db.move_folder(&work.id, Some(&sub.id)).is_err());

    db.rename_folder(&sub.id, "Active Projects").unwrap();
    db.set_folder_favorite(&sub.id, true).unwrap();
    let folders = db.get_folders(acc_id).unwrap();
    let reloaded_sub = folders.iter().find(|f| f.id == sub.id).unwrap();
    assert_eq!(reloaded_sub.name, "Active Projects");
    assert!(reloaded_sub.is_favorite);
    assert!(reloaded_sub.is_local_only);

    let msg = MessageRecord {
        id: "msg_rule_1".to_string(),
        account_id: acc_id.to_string(),
        folder_id: inbox_id.clone(),
        server_uid: 1,
        server_uidl: Some("uidl_1".to_string()),
        sender_name: "Boss".to_string(),
        sender_address: "boss@acme.com".to_string(),
        to_recipients: vec!["user@example.com".to_string()],
        cc_recipients: Vec::new(),
        bcc_recipients: Vec::new(),
        subject: "Q4 Project Update".to_string(),
        snippet: "Please review".to_string(),
        body_text: "Quarterly budget attached".to_string(),
        body_html: None,
        timestamp: 2000,
        is_read: false,
        is_starred: false,
        is_important: false,
        is_draft: false,
        has_attachments: true,
        size_bytes: 2048,
        attachments: Vec::new(),
        tag_ids: Vec::new(),
    };
    db.save_messages_batch(std::slice::from_ref(&msg)).unwrap();

    let rule = MailRuleRecord {
        id: "rule_1".to_string(),
        name: "Acme Projects".to_string(),
        enabled: true,
        priority: 0,
        match_mode: "all".to_string(),
        conditions: vec![
            RuleCondition {
                field: "sender_domain".to_string(),
                operator: "equals".to_string(),
                value: "acme.com".to_string(),
                case_sensitive: false,
                negate: false,
            },
            RuleCondition {
                field: "has_attachment".to_string(),
                operator: "equals".to_string(),
                value: "true".to_string(),
                case_sensitive: false,
                negate: false,
            },
        ],
        condition_groups: Vec::new(),
        actions: vec![
            RuleAction {
                action_type: "star".to_string(),
                value: String::new(),
            },
            RuleAction {
                action_type: "move_to_folder".to_string(),
                value: sub.id.clone(),
            },
        ],
        stop_processing: true,
        created_at: 1000,
        updated_at: 1000,
    };
    db.save_mail_rule(&rule).unwrap();

    let res = apply_rules_to_messages(&db, std::slice::from_ref(&msg), true).unwrap();
    assert_eq!(res.matched, 1);
    assert_eq!(res.actions_applied, 2);

    // Re-running with skip_already_applied=true must not re-apply
    let res2 = apply_rules_to_messages(&db, std::slice::from_ref(&msg), true).unwrap();
    assert_eq!(res2.matched, 0);

    let moved = db.get_message_by_id(&msg.id).unwrap().unwrap();
    assert_eq!(moved.folder_id, sub.id);
    assert!(moved.is_starred);

    // Deleting custom folder moves its messages to Trash rather than losing them
    db.delete_folder(&sub.id).unwrap();
    let after_del = db.get_message_by_id(&msg.id).unwrap().unwrap();
    assert!(after_del.folder_id.contains("trash"));

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[tokio::test]
async fn test_oauth_refresh_rotation_concurrent_and_vault() {
    use celestial_mail_engine::authentication::credentials::CredentialVault;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let refresh_calls = Arc::new(AtomicUsize::new(0));
    let calls_clone = refresh_calls.clone();

    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let calls = calls_clone.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = tokio::io::AsyncReadExt::read(&mut socket, &mut buf)
                    .await
                    .unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let count = calls.fetch_add(1, Ordering::SeqCst) + 1;

                let (status, body) = if req.contains("revoked-refresh-tok") {
                    (
                        "400 Bad Request",
                        r#"{"error":"invalid_grant","error_description":"Token has been expired or revoked."}"#.to_string(),
                    )
                } else {
                    (
                        "200 OK",
                        format!(
                            r#"{{"access_token":"rotated-access-{}","refresh_token":"rotated-refresh-{}","expires_in":3600}}"#,
                            count, count
                        ),
                    )
                };
                let resp = format!(
                    "HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    status,
                    body.len(),
                    body
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            });
        }
    });

    let acc_id = format!("acc_test_oauth_{}", Uuid::new_v4().simple());
    let expired_bundle = OAuthTokenBundle {
        access_token: "stale-access".to_string(),
        refresh_token: Some("initial-refresh".to_string()),
        token_endpoint: Some(format!("http://127.0.0.1:{}/token", port)),
        client_id: Some("test-client-id".to_string()),
        client_secret: None,
        expires_at: Some(chrono::Utc::now().timestamp() - 600),
    };
    let bundle_json = serde_json::to_string(&expired_bundle).unwrap();
    CredentialVault::store_secret(&acc_id, &bundle_json).unwrap();

    // Concurrent resolve_secret calls for the same account must serialize and only refresh once
    let (r1, r2, r3) = tokio::join!(
        OAuthTokenManager::resolve_secret(Some(&acc_id), "oauth2", &bundle_json),
        OAuthTokenManager::resolve_secret(Some(&acc_id), "oauth2", &bundle_json),
        OAuthTokenManager::resolve_secret(Some(&acc_id), "oauth2", &bundle_json),
    );
    let (tok1, is_oauth1) = r1.unwrap();
    let (tok2, _) = r2.unwrap();
    let (tok3, _) = r3.unwrap();
    assert!(is_oauth1);
    assert_eq!(tok1, "rotated-access-1");
    assert_eq!(tok2, "rotated-access-1");
    assert_eq!(tok3, "rotated-access-1");
    assert_eq!(refresh_calls.load(Ordering::SeqCst), 1);

    // Verify rotated refresh_token was persisted in Windows Credential Manager
    let stored_after = CredentialVault::get_secret(&acc_id).unwrap();
    let parsed_after: OAuthTokenBundle = serde_json::from_str(&stored_after).unwrap();
    assert_eq!(parsed_after.access_token, "rotated-access-1");
    assert_eq!(
        parsed_after.refresh_token.as_deref(),
        Some("rotated-refresh-1")
    );

    // Verify revoked refresh token returns a clear reconnect error and does not wipe existing secret
    let revoked_bundle = OAuthTokenBundle {
        access_token: "stale-access".to_string(),
        refresh_token: Some("revoked-refresh-tok".to_string()),
        token_endpoint: Some(format!("http://127.0.0.1:{}/token", port)),
        client_id: Some("test-client-id".to_string()),
        client_secret: None,
        expires_at: Some(chrono::Utc::now().timestamp() - 600),
    };
    let revoked_json = serde_json::to_string(&revoked_bundle).unwrap();
    CredentialVault::store_secret(&acc_id, &revoked_json).unwrap();
    let err = OAuthTokenManager::resolve_secret(Some(&acc_id), "oauth2", &revoked_json)
        .await
        .unwrap_err();
    assert!(err.contains("Reconnect your account"));
    assert_eq!(CredentialVault::get_secret(&acc_id).unwrap(), revoked_json);

    let _ = CredentialVault::delete_secret(&acc_id);
}

#[test]
fn test_contacts_schema_migration_and_sync_fields() {
    let dir = std::env::temp_dir().join(format!("celestial_contacts_mig_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("test_contacts.db");

    // Seed a legacy contacts table without sync/photo columns
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE contacts (
                id TEXT PRIMARY KEY,
                display_name TEXT NOT NULL,
                email TEXT NOT NULL,
                phone TEXT,
                company TEXT,
                notes TEXT,
                created_at INTEGER NOT NULL
            );
            INSERT INTO contacts (id, display_name, email, phone, company, notes, created_at)
            VALUES ('legacy_1', 'Legacy User', 'legacy@example.com', '555-0100', 'Acme', 'Note', 1700000000);",
        )
        .unwrap();
    }

    let db = MailDatabase::new(&db_path).unwrap();
    let initial = db.get_contacts().unwrap();
    assert_eq!(initial.len(), 1);
    assert_eq!(initial[0].id, "legacy_1");
    assert_eq!(initial[0].account_id, None);
    assert_eq!(initial[0].photo_path, None);

    // Save a synced contact with photo_path and etag
    let synced = celestial_mail_engine::storage::db::ImportedContactRecord {
        id: "gpeople_acc1_c123".to_string(),
        account_id: Some("acc1".to_string()),
        remote_id: Some("people/c123".to_string()),
        etag: Some("etag-abc".to_string()),
        display_name: "Alice Sync".to_string(),
        email: "alice@example.com".to_string(),
        phone: Some("+1-555-0199".to_string()),
        company: Some("Celestial".to_string()),
        notes: Some("VIP".to_string()),
        photo_path: Some("C:/temp/photos/gpeople_acc1_c123.jpg".to_string()),
        created_at: 1700000100,
        updated_at: 1700000200,
    };
    db.save_contact(&synced).unwrap();

    let all = db.get_contacts().unwrap();
    assert_eq!(all.len(), 2);
    let alice = all.iter().find(|c| c.id == "gpeople_acc1_c123").unwrap();
    assert_eq!(alice.account_id.as_deref(), Some("acc1"));
    assert_eq!(alice.remote_id.as_deref(), Some("people/c123"));
    assert_eq!(alice.etag.as_deref(), Some("etag-abc"));
    assert_eq!(
        alice.photo_path.as_deref(),
        Some("C:/temp/photos/gpeople_acc1_c123.jpg")
    );
    assert_eq!(alice.updated_at, 1700000200);

    db.delete_contact("gpeople_acc1_c123").unwrap();
    assert_eq!(db.get_contacts().unwrap().len(), 1);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cst_storage_migration_deduplication_and_tamper_verification() {
    use celestial_mail_engine::attachments::attachment_manager::AttachmentManager;
    use celestial_mail_engine::storage::cst_format::{migrate_sqlite_to_cst, validate_cst_file};

    let dir = std::env::temp_dir().join(format!("cst_mig_{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(dir.join("Data")).unwrap();
    let db_path = dir.join("Data").join("celestial_mail.db");
    let db = MailDatabase::new(&db_path).unwrap();

    db.insert_account(&AccountRecord {
        id: "acc_cst".to_string(),
        email: "cst@example.test".to_string(),
        display_name: "CST User".to_string(),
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
        created_at: 1000,

        incoming_username: Some("cst@example.test".to_string()),
        incoming_security: "ssl_tls".to_string(),
        smtp_username: Some("cst@example.test".to_string()),
        smtp_security: "ssl_tls".to_string(),
        smtp_auth_mode: "password".to_string(),
        leave_on_server: true,
        oauth_config_json: None,
    })
    .unwrap();
    let inbox = db
        .ensure_account_folder("acc_cst", "inbox", "Inbox", "INBOX")
        .unwrap();

    let payload_bytes = b"identical-invoice-pdf-bytes".to_vec();
    let p1 =
        AttachmentManager::save_attachment(&dir, "m1", "a1", "inv1.pdf", &payload_bytes).unwrap();
    let p2 =
        AttachmentManager::save_attachment(&dir, "m2", "a2", "inv2.pdf", &payload_bytes).unwrap();

    let mk_msg = |id: &str, uid: u32, att_id: &str, path: String| MessageRecord {
        id: id.to_string(),
        account_id: "acc_cst".to_string(),
        folder_id: inbox.clone(),
        server_uid: uid,
        server_uidl: None,
        sender_name: "Billing".to_string(),
        sender_address: "billing@vendor.test".to_string(),
        to_recipients: vec!["cst@example.test".to_string()],
        cc_recipients: vec![],
        bcc_recipients: vec![],
        subject: "Invoice #9921".to_string(),
        snippet: "Order #9921".to_string(),
        body_text: "Order #9921 total $49.00".to_string(),
        body_html: None,
        timestamp: 1000,
        is_read: false,
        is_starred: false,
        is_important: false,
        is_draft: false,
        has_attachments: true,
        size_bytes: 512,
        attachments: vec![AttachmentRecord {
            id: att_id.to_string(),
            message_id: id.to_string(),
            filename: "inv.pdf".to_string(),
            content_type: "application/pdf".to_string(),
            size_bytes: payload_bytes.len() as u64,
            local_path: Some(path),
            is_downloaded: true,
        }],
        tag_ids: vec![],
    };

    db.save_messages_batch(&[mk_msg("m1", 1, "a1", p1), mk_msg("m2", 2, "a2", p2)])
        .unwrap();

    // Simulate an interrupted/partial migration staging artifact left on disk
    let cst_path = dir.join("Data").join("celestial_mail.cst");
    let stale_tmp = dir.join("Data").join(".celestial_mail.cst.tmp-stale123");
    std::fs::write(&stale_tmp, b"partial-corrupt-staging").unwrap();

    let key = [7u8; 32];
    let report = migrate_sqlite_to_cst(&db, &cst_path, &key, "test_key").unwrap();
    assert!(report.verified);
    assert!(report.source_preserved);
    assert!(report.rollback_available);
    assert!(
        !stale_tmp.exists(),
        "stale partial staging file should be cleaned"
    );
    assert_eq!(report.messages_migrated, 2);
    assert_eq!(report.unique_blobs_written, 1);
    assert_eq!(report.deduplicated_bytes_saved, payload_bytes.len() as u64);

    // Repeated migration must succeed cleanly without losing data
    let report2 = migrate_sqlite_to_cst(&db, &cst_path, &key, "test_key").unwrap();
    assert!(report2.verified);
    assert_eq!(report2.messages_migrated, 2);

    let val = validate_cst_file(&cst_path, &key).unwrap();
    assert!(val.valid);
    assert!(db_path.is_file());

    // Repeated / partial restore into existing DB (including UID collision with a different message id)
    // must preserve existing data and never fail with UNIQUE constraint failed.
    let restored =
        celestial_mail_engine::storage::cst_format::restore_cst_to_db(&db, &cst_path, &key)
            .unwrap();
    assert_eq!(restored.message_count, 2);
    assert_eq!(db.message_count().unwrap(), 2);

    // Restore into a second DB that already holds UID 1 under a different id
    let dir2 = std::env::temp_dir().join(format!("cst_restore_{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(dir2.join("Data")).unwrap();
    let db2 = MailDatabase::new(dir2.join("Data").join("celestial_mail.db")).unwrap();
    db2.insert_account(&AccountRecord {
        id: "acc_cst".to_string(),
        email: "cst@example.test".to_string(),
        display_name: "CST User".to_string(),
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
        created_at: 1000,

        incoming_username: Some("cst@example.test".to_string()),
        incoming_security: "ssl_tls".to_string(),
        smtp_username: Some("cst@example.test".to_string()),
        smtp_security: "ssl_tls".to_string(),
        smtp_auth_mode: "password".to_string(),
        leave_on_server: true,
        oauth_config_json: None,
    })
    .unwrap();
    let inbox2 = db2
        .ensure_account_folder("acc_cst", "inbox", "Inbox", "INBOX")
        .unwrap();
    assert_eq!(inbox2, inbox);
    db2.save_messages_batch(&[MessageRecord {
        id: "existing_uid1_different_id".to_string(),
        account_id: "acc_cst".to_string(),
        folder_id: inbox2,
        server_uid: 1,
        server_uidl: None,
        sender_name: "Existing".to_string(),
        sender_address: "existing@vendor.test".to_string(),
        to_recipients: vec![],
        cc_recipients: vec![],
        bcc_recipients: vec![],
        subject: "Existing UID 1".to_string(),
        snippet: "Keep me".to_string(),
        body_text: "Keep me".to_string(),
        body_html: None,
        timestamp: 999,
        is_read: true,
        is_starred: false,
        is_important: false,
        is_draft: false,
        has_attachments: false,
        size_bytes: 10,
        attachments: vec![],
        tag_ids: vec![],
    }])
    .unwrap();
    celestial_mail_engine::storage::cst_format::restore_cst_to_db(&db2, &cst_path, &key).unwrap();
    assert_eq!(db2.message_count().unwrap(), 2);
    assert!(db2.message_exists("existing_uid1_different_id").unwrap());
    assert!(db2.message_exists("m2").unwrap());

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&dir2);
}

#[test]
fn security_analysis_and_purchase_workflow_pipeline() {
    use celestial_mail_engine::security::{analyze_email_security, redact_sensitive_text};
    use celestial_mail_engine::storage::workflows::{builtin_workflow_templates, execute_workflow};

    let redacted = redact_sensitive_text("Authorization: Bearer secret_tok_99\nOk: 1");
    assert!(redacted.contains("[REDACTED]"));
    assert!(!redacted.contains("secret_tok_99"));

    let sec = analyze_email_security(
        "support@phish.test",
        "admin@bank.com",
        "Verify your account immediately",
        "Click now",
        Some("<img width=\"1\" height=\"1\" src=\"https://track.test/p.gif\"><a href=\"http://192.168.1.50/login\">Verify</a>"),
        &[("statement.pdf.exe".to_string(), "application/octet-stream".to_string())],
    );
    assert_eq!(sec.risk_level, "high");
    assert_eq!(sec.tracking_pixels_detected, 1);
    assert!(!sec.suspicious_links.is_empty());
    assert!(!sec.suspicious_attachments.is_empty());

    let dir = std::env::temp_dir().join(format!("wf_test_{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(dir.join("Data")).unwrap();
    let db = MailDatabase::new(dir.join("Data").join("celestial_mail.db")).unwrap();
    db.insert_account(&AccountRecord {
        id: "acc_wf".to_string(),
        email: "buyer@example.test".to_string(),
        display_name: "Buyer".to_string(),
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
        created_at: 1000,

        incoming_username: Some("buyer@example.test".to_string()),
        incoming_security: "ssl_tls".to_string(),
        smtp_username: Some("buyer@example.test".to_string()),
        smtp_security: "ssl_tls".to_string(),
        smtp_auth_mode: "password".to_string(),
        leave_on_server: true,
        oauth_config_json: None,
    })
    .unwrap();
    let inbox = db
        .ensure_account_folder("acc_wf", "inbox", "Inbox", "INBOX")
        .unwrap();
    let msg = MessageRecord {
        id: "msg_purchase_1".to_string(),
        account_id: "acc_wf".to_string(),
        folder_id: inbox,
        server_uid: 10,
        server_uidl: None,
        sender_name: "Store".to_string(),
        sender_address: "orders@store.test".to_string(),
        to_recipients: vec!["buyer@example.test".to_string()],
        cc_recipients: vec![],
        bcc_recipients: vec![],
        subject: "Your Order #AB-4412 Invoice".to_string(),
        snippet: "Order #AB-4412 total $129.99".to_string(),
        body_text: "Thank you for your order #AB-4412. Total paid: $129.99".to_string(),
        body_html: None,
        timestamp: 2000,
        is_read: false,
        is_starred: false,
        is_important: false,
        is_draft: false,
        has_attachments: false,
        size_bytes: 128,
        attachments: vec![],
        tag_ids: vec![],
    };
    db.save_messages_batch(std::slice::from_ref(&msg)).unwrap();

    let purchase_tpl = builtin_workflow_templates()
        .into_iter()
        .find(|w| w.id == "tpl_purchase_invoice")
        .unwrap();
    let exec = execute_workflow(&db, &purchase_tpl, &msg, &dir.join("WorkflowExports")).unwrap();
    assert_eq!(exec.status, "completed");
    assert!(dir
        .join("WorkflowExports")
        .join("PurchaseRecords")
        .join("msg_purchase_1.json")
        .is_file());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_rules_engine_complete_conditions_actions_priority_and_validation() {
    use celestial_mail_engine::storage::rules::{
        apply_rules_to_messages, detect_rule_conflicts, evaluate_rule_with_context,
        test_rule_preview, validate_rule, MailRuleRecord, RuleAction, RuleCondition,
        RuleConditionGroup, RuleEvalContext,
    };

    let temp_dir = temp_dir().join(format!("celestial_rules_full_{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&temp_dir).unwrap();
    let db = MailDatabase::new(temp_dir.join("rules_full.db")).unwrap();

    // Account 1: configured SMTP (allows forwarding)
    db.insert_account(&AccountRecord {
        id: "acc_work".to_string(),
        email: "alex@company.com".to_string(),
        display_name: "Alex Work".to_string(),
        provider_type: "generic_imap".to_string(),
        incoming_protocol: "imap".to_string(),
        auth_mode: "password".to_string(),
        imap_host: "imap.company.com".to_string(),
        imap_port: 993,
        imap_ssl: true,
        smtp_host: "smtp.company.com".to_string(),
        smtp_port: 465,
        smtp_ssl: true,
        is_active: true,
        created_at: 1_000,

        incoming_username: Some("alex@company.com".to_string()),
        incoming_security: "ssl_tls".to_string(),
        smtp_username: Some("alex@company.com".to_string()),
        smtp_security: "ssl_tls".to_string(),
        smtp_auth_mode: "password".to_string(),
        leave_on_server: true,
        oauth_config_json: None,
    })
    .unwrap();

    // Account 2: missing SMTP (POP3-only / local archive, must refuse forward_to safely)
    db.insert_account(&AccountRecord {
        id: "acc_nosmtp".to_string(),
        email: "local@offline.test".to_string(),
        display_name: "Offline Box".to_string(),
        provider_type: "local_archive".to_string(),
        incoming_protocol: "pop3".to_string(),
        auth_mode: "password".to_string(),
        imap_host: String::new(),
        imap_port: 0,
        imap_ssl: false,
        smtp_host: String::new(),
        smtp_port: 0,
        smtp_ssl: false,
        is_active: true,
        created_at: 1_000,

        incoming_username: Some("local@offline.test".to_string()),
        incoming_security: "starttls".to_string(),
        smtp_username: Some("local@offline.test".to_string()),
        smtp_security: "starttls".to_string(),
        smtp_auth_mode: "password".to_string(),
        leave_on_server: true,
        oauth_config_json: None,
    })
    .unwrap();

    let inbox_work = db
        .ensure_account_folder("acc_work", "inbox", "Inbox", "INBOX")
        .unwrap();
    let archive_work = db
        .ensure_account_folder("acc_work", "archive", "Archive", "Archive")
        .unwrap();
    let _trash_work = db
        .ensure_account_folder("acc_work", "trash", "Trash", "Trash")
        .unwrap();
    let receipts_folder = FolderRecord {
        id: "fld_work_receipts".to_string(),
        account_id: "acc_work".to_string(),
        name: "Receipts".to_string(),
        server_path: "Receipts".to_string(),
        folder_type: "custom".to_string(),
        total_count: 0,
        unread_count: 0,
        parent_id: None,
        is_favorite: false,
        is_local_only: true,
        sort_order: 10,
    };
    db.insert_folder(&receipts_folder).unwrap();

    let inbox_nosmtp = db
        .ensure_account_folder("acc_nosmtp", "inbox", "Inbox", "INBOX")
        .unwrap();

    db.save_tag(&TagRecord {
        id: "tag_vip".to_string(),
        name: "VIP".to_string(),
        color: "#FF9F0A".to_string(),
        is_system: false,
    })
    .unwrap();
    db.save_tag(&TagRecord {
        id: "tag_temp".to_string(),
        name: "Temp".to_string(),
        color: "#0A84FF".to_string(),
        is_system: false,
    })
    .unwrap();

    // 1. Validation tests
    let empty_name_rule = MailRuleRecord {
        id: "r_bad_name".to_string(),
        name: "   ".to_string(),
        enabled: true,
        priority: 0,
        match_mode: "all".to_string(),
        conditions: vec![RuleCondition {
            field: "sender_address".to_string(),
            operator: "contains".to_string(),
            value: "a@b.com".to_string(),
            case_sensitive: false,
            negate: false,
        }],
        condition_groups: Vec::new(),
        actions: vec![RuleAction {
            action_type: "star".to_string(),
            value: String::new(),
        }],
        stop_processing: false,
        created_at: 1000,
        updated_at: 1000,
    };
    assert!(validate_rule(&empty_name_rule).is_err());

    let bad_forward = MailRuleRecord {
        name: "Bad Forward".to_string(),
        actions: vec![RuleAction {
            action_type: "forward_to".to_string(),
            value: "not-an-email".to_string(),
        }],
        ..empty_name_rule.clone()
    };
    assert!(validate_rule(&bad_forward).is_err());

    let bad_size = MailRuleRecord {
        name: "Bad Size".to_string(),
        conditions: vec![RuleCondition {
            field: "message_size".to_string(),
            operator: "gt".to_string(),
            value: "abc".to_string(),
            case_sensitive: false,
            negate: false,
        }],
        ..empty_name_rule.clone()
    };
    assert!(validate_rule(&bad_size).is_err());

    let now_ms = chrono::Utc::now().timestamp_millis();
    let old_ms = now_ms - 15 * 86_400 * 1000;

    let msg_rich = MessageRecord {
        id: "m_rich".to_string(),
        account_id: "acc_work".to_string(),
        folder_id: inbox_work.clone(),
        server_uid: 101,
        server_uidl: None,
        sender_name: "Billing Bot".to_string(),
        sender_address: "billing@vendor.io".to_string(),
        to_recipients: vec!["alex@company.com".to_string()],
        cc_recipients: vec!["finance-cc@company.com".to_string()],
        bcc_recipients: vec!["audit-bcc@company.com".to_string()],
        subject: "Invoice #9921 Urgent Renewal".to_string(),
        snippet: "Renewal PDF attached".to_string(),
        body_text: "Exact Match Phrase Inside. Please click unsubscribe if unwanted.".to_string(),
        body_html: Some("<p>Exact Match Phrase Inside</p>".to_string()),
        timestamp: now_ms - 3_600_000,
        is_read: false,
        is_starred: false,
        is_important: true,
        is_draft: false,
        has_attachments: true,
        size_bytes: 256 * 1024,
        attachments: vec![AttachmentRecord {
            id: "att_inv_pdf".to_string(),
            message_id: "m_rich".to_string(),
            filename: "invoice_9921.pdf".to_string(),
            content_type: "application/pdf".to_string(),
            size_bytes: 120_000,
            local_path: None,
            is_downloaded: false,
        }],
        tag_ids: vec!["tag_temp".to_string()],
    };
    let msg_old_nosmtp = MessageRecord {
        id: "m_nosmtp".to_string(),
        account_id: "acc_nosmtp".to_string(),
        folder_id: inbox_nosmtp.clone(),
        server_uid: 102,
        server_uidl: None,
        sender_name: "Promo".to_string(),
        sender_address: "deals@shop.test".to_string(),
        to_recipients: vec!["local@offline.test".to_string()],
        cc_recipients: vec![],
        bcc_recipients: vec![],
        subject: "50% Off Flash Sale".to_string(),
        snippet: "Flash sale".to_string(),
        body_text: "Big discounts today".to_string(),
        body_html: None,
        timestamp: old_ms,
        is_read: true,
        is_starred: true,
        is_important: false,
        is_draft: false,
        has_attachments: false,
        size_bytes: 2 * 1024,
        attachments: vec![],
        tag_ids: vec![],
    };
    let msg_manual_override = MessageRecord {
        id: "m_override".to_string(),
        account_id: "acc_work".to_string(),
        folder_id: inbox_work.clone(),
        server_uid: 103,
        server_uidl: None,
        sender_name: "Vendor".to_string(),
        sender_address: "billing@vendor.io".to_string(),
        to_recipients: vec!["alex@company.com".to_string()],
        cc_recipients: vec![],
        bcc_recipients: vec![],
        subject: "Another vendor statement".to_string(),
        snippet: "Statement".to_string(),
        body_text: "Statement details".to_string(),
        body_html: None,
        timestamp: now_ms - 1_000,
        is_read: false,
        is_starred: false,
        is_important: false,
        is_draft: false,
        has_attachments: false,
        size_bytes: 4096,
        attachments: vec![],
        tag_ids: vec![],
    };
    db.save_messages_batch(&[
        msg_rich.clone(),
        msg_old_nosmtp.clone(),
        msg_manual_override.clone(),
    ])
    .unwrap();
    db.set_message_category_with_override("m_rich", "updates", false)
        .unwrap();
    db.set_message_headers_meta(
        "m_rich",
        Some("t1"),
        None,
        None,
        Some("<billing.lists.vendor.io>"),
        "clean",
        Some("X-Priority: 1\r\nList-Unsubscribe: <mailto:unsub@vendor.io>"),
    )
    .unwrap();
    // Simulate manual user category override on m_override
    db.set_message_category_with_override("m_override", "vip_manual", true)
        .unwrap();

    // 2. Test every condition field directly with context + meta
    let meta_rich = db.get_message_extended_meta("m_rich").unwrap();
    let ctx_rich = RuleEvalContext {
        folder_name: Some("Inbox".to_string()),
        folder_type: Some("inbox".to_string()),
        account_email: Some("alex@company.com".to_string()),
        account_display_name: Some("Alex Work".to_string()),
    };
    let field_checks = vec![
        ("sender_address", "equals", "billing@vendor.io", true),
        ("sender_domain", "ends_with", "vendor.io", true),
        ("recipient_address", "contains", "alex@company.com", true),
        ("cc_address", "contains", "finance-cc@", true),
        ("bcc_address", "contains", "audit-bcc@", true),
        ("subject_contains", "regex", r"Invoice #\d+", true),
        ("subject_not_contains", "not_contains", "spam", true),
        ("body_contains", "contains", "unsubscribe", true),
        ("exact_text", "contains", "exact match phrase inside", true),
        ("has_attachment", "equals", "true", true),
        ("attachment_filename", "starts_with", "invoice_", true),
        ("attachment_type", "contains", "pdf", true),
        ("message_size", "gt", "100", true),
        ("received_date", "newer_than_days", "3", true),
        ("received_date", "older_than_days", "5", false),
        ("receiving_account", "equals", "alex@company.com", true),
        ("folder", "equals", "Inbox", true),
        ("category", "equals", "updates", true),
        ("existing_label", "equals", "tag_temp", true),
        ("importance", "equals", "high", true),
        ("spam_status", "equals", "clean", true),
        ("mailing_list", "equals", "true", true),
        ("header_contains", "contains", "X-Priority: 1", true),
    ];
    for (field, operator, value, expected) in field_checks {
        let single_rule = MailRuleRecord {
            id: format!("chk_{field}"),
            name: format!("Check {field}"),
            enabled: true,
            priority: 0,
            match_mode: "all".to_string(),
            conditions: vec![RuleCondition {
                field: field.to_string(),
                operator: operator.to_string(),
                value: value.to_string(),
                case_sensitive: false,
                negate: false,
            }],
            condition_groups: Vec::new(),
            actions: vec![],
            stop_processing: false,
            created_at: 1,
            updated_at: 1,
        };
        assert_eq!(
            evaluate_rule_with_context(
                &single_rule,
                &msg_rich,
                meta_rich.as_ref(),
                Some(&ctx_rich)
            ),
            expected,
            "Condition mismatch for field={field} operator={operator} value={value}"
        );
    }

    // Condition groups test: (top-level AND) + OR group + NOT group
    let grouped_rule = MailRuleRecord {
        id: "r_grouped".to_string(),
        name: "Grouped Priority #1".to_string(),
        enabled: true,
        priority: 0,
        match_mode: "all".to_string(),
        conditions: vec![RuleCondition {
            field: "sender_domain".to_string(),
            operator: "equals".to_string(),
            value: "vendor.io".to_string(),
            case_sensitive: false,
            negate: false,
        }],
        condition_groups: vec![
            RuleConditionGroup {
                match_mode: "any".to_string(),
                conditions: vec![
                    RuleCondition {
                        field: "subject_contains".to_string(),
                        operator: "contains".to_string(),
                        value: "nonexistent".to_string(),
                        case_sensitive: false,
                        negate: false,
                    },
                    RuleCondition {
                        field: "attachment_type".to_string(),
                        operator: "equals".to_string(),
                        value: "pdf".to_string(),
                        case_sensitive: false,
                        negate: false,
                    },
                ],
            },
            RuleConditionGroup {
                match_mode: "none".to_string(),
                conditions: vec![RuleCondition {
                    field: "spam_status".to_string(),
                    operator: "equals".to_string(),
                    value: "spam".to_string(),
                    case_sensitive: false,
                    negate: false,
                }],
            },
        ],
        actions: vec![
            RuleAction {
                action_type: "apply_tag".to_string(),
                value: "VIP".to_string(), // resolves by name!
            },
            RuleAction {
                action_type: "remove_tag".to_string(),
                value: "Temp".to_string(),
            },
            RuleAction {
                action_type: "set_category".to_string(),
                value: "finance_audit".to_string(), // custom category!
            },
            RuleAction {
                action_type: "copy_to_folder".to_string(),
                value: archive_work.clone(),
            },
            RuleAction {
                action_type: "move_to_folder".to_string(),
                value: receipts_folder.id.clone(),
            },
            RuleAction {
                action_type: "mark_read".to_string(),
                value: String::new(),
            },
            RuleAction {
                action_type: "star".to_string(),
                value: String::new(),
            },
            RuleAction {
                action_type: "forward_to".to_string(),
                value: "bookkeeping@partner.test".to_string(),
            },
        ],
        stop_processing: true,
        created_at: 1000,
        updated_at: 1000,
    };
    validate_rule(&grouped_rule).unwrap();

    // Lower priority rule that would mark_unread + delete if stop_processing did NOT halt on m_rich,
    // AND acts on m_override (setting category must respect category_overridden=true)
    let second_rule = MailRuleRecord {
        id: "r_second".to_string(),
        name: "Vendor Fallback #2".to_string(),
        enabled: true,
        priority: 1,
        match_mode: "all".to_string(),
        conditions: vec![RuleCondition {
            field: "sender_domain".to_string(),
            operator: "equals".to_string(),
            value: "vendor.io".to_string(),
            case_sensitive: false,
            negate: false,
        }],
        condition_groups: Vec::new(),
        actions: vec![
            RuleAction {
                action_type: "mark_unread".to_string(),
                value: String::new(),
            },
            RuleAction {
                action_type: "set_category".to_string(),
                value: "updates".to_string(),
            },
            RuleAction {
                action_type: "mark_important".to_string(),
                value: String::new(),
            },
        ],
        stop_processing: false,
        created_at: 1001,
        updated_at: 1001,
    };

    // Unsafe forward test on account without SMTP + auto_reply safeguard on m_nosmtp
    let nosmtp_forward_rule = MailRuleRecord {
        id: "r_nosmtp".to_string(),
        name: "NoSMTP Forward + Star + AutoReply".to_string(),
        enabled: true,
        priority: 2,
        match_mode: "all".to_string(),
        conditions: vec![RuleCondition {
            field: "received_date".to_string(),
            operator: "older_than_days".to_string(),
            value: "7".to_string(),
            case_sensitive: false,
            negate: false,
        }],
        condition_groups: Vec::new(),
        actions: vec![
            RuleAction {
                action_type: "unstar".to_string(),
                value: String::new(),
            },
            RuleAction {
                action_type: "forward_to".to_string(),
                value: "someone@external.test".to_string(),
            },
            RuleAction {
                action_type: "auto_reply".to_string(),
                value: "Received your note".to_string(),
            },
        ],
        stop_processing: false,
        created_at: 1002,
        updated_at: 1002,
    };

    db.save_mail_rule(&second_rule).unwrap();
    db.save_mail_rule(&grouped_rule).unwrap();
    db.save_mail_rule(&nosmtp_forward_rule).unwrap();

    // Preview before applying
    let preview = test_rule_preview(
        &db,
        &grouped_rule,
        &[msg_rich.clone(), msg_old_nosmtp.clone()],
    );
    assert_eq!(preview.matched_count, 1);
    assert_eq!(preview.matches[0].message_id, "m_rich");

    // Conflict detection: second_rule uses same destination or lower priority behind stop_processing? Let's test explicit conflict pair too.
    let conflicts = detect_rule_conflicts(&[
        grouped_rule.clone(),
        MailRuleRecord {
            id: "r_conflict".to_string(),
            name: "Conflicting Dest".to_string(),
            actions: vec![RuleAction {
                action_type: "archive".to_string(),
                value: String::new(),
            }],
            ..second_rule.clone()
        },
    ]);
    assert!(!conflicts.is_empty());

    // Apply all rules in priority order
    let apply1 = apply_rules_to_messages(
        &db,
        &[
            msg_rich.clone(),
            msg_old_nosmtp.clone(),
            msg_manual_override.clone(),
        ],
        false,
    )
    .unwrap();
    assert_eq!(apply1.matched, 3);
    // m_nosmtp had no SMTP configured, so forward_to recorded a clear safety note without enqueueing
    assert!(apply1
        .notes
        .iter()
        .any(|n| n.contains("outgoing SMTP is not configured or disabled")));

    // Verify m_rich results + stop_processing prevented second_rule's mark_unread
    let rich_after = db.get_message_by_id("m_rich").unwrap().unwrap();
    assert_eq!(rich_after.folder_id, receipts_folder.id);
    assert!(rich_after.is_read);
    assert!(rich_after.is_starred);
    assert!(rich_after.tag_ids.contains(&"tag_vip".to_string()));
    assert!(!rich_after.tag_ids.contains(&"tag_temp".to_string()));
    let rich_meta_after = db.get_message_extended_meta("m_rich").unwrap().unwrap();
    assert_eq!(rich_meta_after.category, "finance_audit");
    assert!(!rich_meta_after.category_overridden);

    // Outbox contains ONLY m_rich's forward (1 message); m_nosmtp's forward failed safely and
    // auto_reply had no SMTP either -> refused without enqueueing fake outbox rows.
    let pending_outbox = db.get_pending_outbox().unwrap();
    assert_eq!(pending_outbox.len(), 1);
    assert_eq!(
        pending_outbox[0].to_recipients,
        vec!["bookkeeping@partner.test"]
    );
    assert!(pending_outbox[0].subject.starts_with("Fwd:"));

    // m_override kept its manual category override despite second_rule's set_category
    let override_meta = db.get_message_extended_meta("m_override").unwrap().unwrap();
    assert_eq!(override_meta.category, "vip_manual");
    assert!(override_meta.category_overridden);
    let override_after = db.get_message_by_id("m_override").unwrap().unwrap();
    assert!(override_after.is_important);

    // Re-running rules manually (skip_already_applied=false) must NOT duplicate copy_to_folder or forward_to
    let msg_count_before = db.message_count().unwrap();
    let rich_refreshed = db.get_message_by_id("m_rich").unwrap().unwrap();
    let _apply2 = apply_rules_to_messages(&db, &[rich_refreshed], false).unwrap();
    assert_eq!(db.message_count().unwrap(), msg_count_before);
    assert_eq!(db.get_pending_outbox().unwrap().len(), 1);

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[tokio::test]
async fn test_rules_persist_across_restart_and_run_on_incoming_sync() {
    use celestial_mail_engine::storage::rules::{MailRuleRecord, RuleAction, RuleCondition};

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();

    tokio::spawn(async move {
        let raw_msg = concat!(
            "From: Alerts <alerts@bank.example>\r\n",
            "To: user@example.org\r\n",
            "Subject: Wire Transfer Alert\r\n",
            "Date: Tue, 17 Dec 2026 09:00:00 +0000\r\n",
            "Content-Type: text/plain; charset=utf-8\r\n",
            "\r\n",
            "Your wire transfer was processed.\r\n"
        );
        let Ok((socket, _)) = listener.accept().await else {
            return;
        };
        let (r, mut w) = tokio::io::split(socket);
        let mut lines = BufReader::new(r).lines();
        let _ = w
            .write_all(b"* OK [CAPABILITY IMAP4rev1 AUTH=PLAIN] Mock IMAP\r\n")
            .await;
        while let Ok(Some(line)) = lines.next_line().await {
            let mut parts = line.splitn(3, ' ');
            let tag = parts.next().unwrap_or("");
            let cmd = parts.next().unwrap_or("").to_ascii_uppercase();
            match cmd.as_str() {
                "CAPABILITY" => {
                    let _ = w.write_all(b"* CAPABILITY IMAP4rev1 AUTH=PLAIN\r\n").await;
                    let _ = w.write_all(format!("{tag} OK\r\n").as_bytes()).await;
                }
                "LOGIN" => {
                    let _ = w
                        .write_all(format!("{tag} OK Logged in\r\n").as_bytes())
                        .await;
                }
                "EXAMINE" | "SELECT" => {
                    let _ = w
                        .write_all(b"* 1 EXISTS\r\n* OK [UIDVALIDITY 77]\r\n* OK [UIDNEXT 2]\r\n")
                        .await;
                    let _ = w
                        .write_all(format!("{tag} OK [READ-ONLY] Selected\r\n").as_bytes())
                        .await;
                }
                "UID" => {
                    let rest = parts.next().unwrap_or("").to_ascii_uppercase();
                    if rest.starts_with("SEARCH") {
                        let _ = w.write_all(b"* SEARCH 1\r\n").await;
                    } else if rest.starts_with("FETCH") {
                        let hdr = format!(
                            "* 1 FETCH (UID 1 FLAGS () RFC822.SIZE {} BODY[] {{{}}}\r\n",
                            raw_msg.len(),
                            raw_msg.len()
                        );
                        let _ = w.write_all(hdr.as_bytes()).await;
                        let _ = w.write_all(raw_msg.as_bytes()).await;
                        let _ = w.write_all(b")\r\n").await;
                    }
                    let _ = w.write_all(format!("{tag} OK\r\n").as_bytes()).await;
                }
                "LOGOUT" => {
                    let _ = w.write_all(b"* BYE\r\n").await;
                    let _ = w.write_all(format!("{tag} OK\r\n").as_bytes()).await;
                    break;
                }
                _ => {
                    let _ = w.write_all(format!("{tag} OK\r\n").as_bytes()).await;
                }
            }
        }
    });

    let dir = temp_dir().join(format!("celestial_rules_sync_{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("rules_sync.db");
    let inbox_id: String;

    // Session 1: Create account, tag, folder, and persistent rule, then close DB
    {
        let db = MailDatabase::new(&db_path).unwrap();
        db.insert_account(&AccountRecord {
            id: "acc_sync_rule".to_string(),
            email: "user@example.org".to_string(),
            display_name: "Sync User".to_string(),
            provider_type: "generic_imap".to_string(),
            incoming_protocol: "imap".to_string(),
            auth_mode: "password".to_string(),
            imap_host: "127.0.0.1".to_string(),
            imap_port: port,
            imap_ssl: false,
            smtp_host: "smtp.example.org".to_string(),
            smtp_port: 465,
            smtp_ssl: true,
            is_active: true,
            created_at: 1_000,

            incoming_username: Some("user@example.org".to_string()),
            incoming_security: "starttls".to_string(),
            smtp_username: Some("user@example.org".to_string()),
            smtp_security: "ssl_tls".to_string(),
            smtp_auth_mode: "password".to_string(),
            leave_on_server: true,
            oauth_config_json: None,
        })
        .unwrap();
        inbox_id = db
            .ensure_account_folder("acc_sync_rule", "inbox", "Inbox", "INBOX")
            .unwrap();
        db.save_tag(&TagRecord {
            id: "tag_bank".to_string(),
            name: "Banking".to_string(),
            color: "#30D158".to_string(),
            is_system: false,
        })
        .unwrap();
        db.save_mail_rule(&MailRuleRecord {
            id: "rule_sync_auto".to_string(),
            name: "Auto Tag Bank Wire".to_string(),
            enabled: true,
            priority: 0,
            match_mode: "all".to_string(),
            conditions: vec![RuleCondition {
                field: "sender_domain".to_string(),
                operator: "equals".to_string(),
                value: "bank.example".to_string(),
                case_sensitive: false,
                negate: false,
            }],
            condition_groups: Vec::new(),
            actions: vec![
                RuleAction {
                    action_type: "apply_tag".to_string(),
                    value: "tag_bank".to_string(),
                },
                RuleAction {
                    action_type: "star".to_string(),
                    value: String::new(),
                },
                RuleAction {
                    action_type: "set_category".to_string(),
                    value: "finance".to_string(),
                },
            ],
            stop_processing: false,
            created_at: 1_000,
            updated_at: 1_000,
        })
        .unwrap();
    }

    // Session 2: Simulate app restart -> reopen DB & verify rule + condition_groups persisted
    let db = Arc::new(MailDatabase::new(&db_path).unwrap());
    let persisted_rules = db.get_mail_rules().unwrap();
    assert_eq!(persisted_rules.len(), 1);
    assert_eq!(persisted_rules[0].id, "rule_sync_auto");

    let cfg = ImapSessionConfig {
        host: "127.0.0.1".to_string(),
        port,
        ssl: false,
        username: "user@example.org".to_string(),
        password: "secret".to_string(),
        use_oauth2: false,
    };
    let mut session = CelestialImapClient::connect_with_telemetry(&cfg, None)
        .await
        .unwrap();
    let inbox_folder = FolderRecord {
        id: inbox_id.clone(),
        account_id: "acc_sync_rule".to_string(),
        name: "Inbox".to_string(),
        server_path: "INBOX".to_string(),
        folder_type: "inbox".to_string(),
        total_count: 0,
        unread_count: 0,
        parent_id: None,
        is_favorite: false,
        is_local_only: false,
        sort_order: 0,
    };
    let summary = CelestialImapClient::sync_folder_streaming_on_session(
        &mut session,
        "acc_sync_rule",
        &inbox_folder,
        None,
        Some(&dir),
        &db,
        None,
    )
    .await
    .unwrap();
    assert_eq!(summary.messages_downloaded, 1);

    // Unified folder scope must resolve uf_inbox cleanly
    let unified_msgs = db
        .get_messages_for_rules_scope("folder", Some("uf_inbox"), None, &[])
        .unwrap();
    assert_eq!(unified_msgs.len(), 1);
    let synced_msg = &unified_msgs[0];
    assert!(
        synced_msg.is_starred,
        "Incoming sync should execute enabled rule actions automatically"
    );
    assert!(synced_msg.tag_ids.contains(&"tag_bank".to_string()));
    let meta = db
        .get_message_extended_meta(&synced_msg.id)
        .unwrap()
        .unwrap();
    assert_eq!(meta.category, "finance");

    let logs = db.get_rule_execution_logs(20).unwrap();
    assert!(logs
        .iter()
        .any(|l| l.rule_id == "rule_sync_auto" && l.matched));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn test_pop3_xoauth2_never_downgrades_and_revocation_works() {
    let expected_sasl = "user=cs.gandhidham@divyashipping.com\x01auth=Bearer gws-tok-1\x01\x01";
    let expected_b64 = base64_encode(expected_sasl.as_bytes());

    // 1. Controlled POP3 server supporting CAPA SASL XOAUTH2
    let pop_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let pop_port = pop_listener.local_addr().unwrap().port();
    let pop_b64 = expected_b64.clone();
    tokio::spawn(async move {
        if let Ok((socket, _)) = pop_listener.accept().await {
            let (r, mut w) = socket.into_split();
            let mut reader = BufReader::new(r);
            let _ = w.write_all(b"+OK Controlled POP3 XOAUTH2 Ready\r\n").await;
            let mut line = String::new();
            while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                let trimmed = line.trim();
                let upper = trimmed.to_uppercase();
                if upper == "CAPA" {
                    let _ = w
                        .write_all(b"+OK Capability list follows\r\nUSER\r\nSASL XOAUTH2\r\n.\r\n")
                        .await;
                } else if trimmed == format!("AUTH XOAUTH2 {}", pop_b64) {
                    let _ = w.write_all(b"+OK Authenticated\r\n").await;
                } else if upper.starts_with("AUTH XOAUTH2") {
                    let _ = w.write_all(b"-ERR Invalid XOAUTH2 token\r\n").await;
                } else if upper.starts_with("USER ") {
                    panic!("POP3 XOAUTH2 must NEVER downgrade silently to USER/PASS!");
                } else if upper == "QUIT" {
                    let _ = w.write_all(b"+OK Bye\r\n").await;
                    break;
                }
                line.clear();
            }
        }
    });

    let pop_cfg = Pop3SessionConfig {
        host: "127.0.0.1".to_string(),
        port: pop_port,
        ssl: false,
        starttls: false,
        username: "cs.gandhidham@divyashipping.com".to_string(),
        password: "gws-tok-1".to_string(),
        use_oauth2: true,
        leave_on_server: true,
    };
    CelestialPop3Client::test_connection(&pop_cfg)
        .await
        .expect("POP3 XOAUTH2 authentication should succeed");

    // 2. Controlled POP3 server WITHOUT XOAUTH2 must fail with unsupported auth and never issue USER
    let pop_plain_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let pop_plain_port = pop_plain_listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        if let Ok((socket, _)) = pop_plain_listener.accept().await {
            let (r, mut w) = socket.into_split();
            let mut reader = BufReader::new(r);
            let _ = w.write_all(b"+OK Plain POP3 Only\r\n").await;
            let mut line = String::new();
            while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                let upper = line.trim().to_uppercase();
                if upper == "CAPA" {
                    let _ = w
                        .write_all(b"+OK Capability list follows\r\nUSER\r\nSASL PLAIN\r\n.\r\n")
                        .await;
                } else if upper.starts_with("USER ") {
                    panic!("Must not downgrade OAuth2 to USER/PASS!");
                }
                line.clear();
            }
        }
    });

    let unsupported_cfg = Pop3SessionConfig {
        host: "127.0.0.1".to_string(),
        port: pop_plain_port,
        ssl: false,
        starttls: false,
        username: "cs.gandhidham@divyashipping.com".to_string(),
        password: "gws-tok-1".to_string(),
        use_oauth2: true,
        leave_on_server: true,
    };
    let err = CelestialPop3Client::test_connection(&unsupported_cfg)
        .await
        .expect_err("Server lacking XOAUTH2 must be rejected cleanly");
    assert!(err.contains("unsupported authentication mechanism"));

    // 3. OAuth token revocation endpoint test
    let revoke_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let revoke_port = revoke_listener.local_addr().unwrap().port();
    let revoked_payload = Arc::new(Mutex::new(String::new()));
    let revoked_payload_clone = revoked_payload.clone();
    tokio::spawn(async move {
        if let Ok((mut socket, _)) = revoke_listener.accept().await {
            use tokio::io::AsyncReadExt;
            let mut buf = [0u8; 2048];
            let n = socket.read(&mut buf).await.unwrap_or(0);
            *revoked_payload_clone.lock().unwrap() = String::from_utf8_lossy(&buf[..n]).to_string();
            let _ = socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}")
                .await;
        }
    });
    OAuthTokenManager::revoke_token(
        &format!("http://127.0.0.1:{}/revoke", revoke_port),
        "rev-tok-999",
    )
    .await
    .unwrap();
    assert!(revoked_payload
        .lock()
        .unwrap()
        .contains("token=rev-tok-999"));
}
