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
        username: "receiver@example.org".to_string(),
        password: "secret".to_string(),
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
            },
            RuleCondition {
                field: "has_attachment".to_string(),
                operator: "equals".to_string(),
                value: "true".to_string(),
            },
        ],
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
