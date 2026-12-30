use std::collections::HashSet;
use std::env::temp_dir;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use uuid::Uuid;

use celestial_mail_engine::storage::db::MailDatabase;
use celestial_mail_engine::storage::models::AccountRecord;
use celestial_mail_engine::synchronization::engine::SyncEngine;
use celestial_mail_engine::synchronization::performance::{
    SyncPerformanceConfig, SyncPerformanceStore, SyncSpeedMode,
};

struct CleanupGuard {
    dir: std::path::PathBuf,
}

impl Drop for CleanupGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn create_test_account(db: &MailDatabase, account_id: &str, port: u16) {
    let email = format!("{}@example.org", account_id);
    db.insert_account(&AccountRecord {
        id: account_id.to_string(),
        email: email.clone(),
        display_name: "IMAP checkpoint tester".to_string(),
        provider_type: "genericImap".to_string(),
        incoming_protocol: "imap".to_string(),
        auth_mode: "password".to_string(),
        imap_host: "127.0.0.1".to_string(),
        imap_port: port,
        imap_ssl: false,
        smtp_host: "127.0.0.1".to_string(),
        smtp_port: 2525,
        smtp_ssl: false,
        is_active: true,
        created_at: 1_700_000_000_000,
        incoming_username: Some(email.clone()),
        incoming_security: "none_local_only".to_string(),
        smtp_username: Some(email),
        smtp_security: "none_local_only".to_string(),
        smtp_auth_mode: "password".to_string(),
        leave_on_server: true,
        oauth_config_json: None,
    })
    .unwrap();
}

async fn start_controlled_imap_server() -> (
    u16,
    Arc<AtomicU32>,
    Arc<tokio::sync::Mutex<HashSet<u32>>>,
    Arc<tokio::sync::Mutex<Vec<Vec<u32>>>>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let message_count = Arc::new(AtomicU32::new(2));
    let failed_uids = Arc::new(tokio::sync::Mutex::new(HashSet::new()));
    let fetch_requests = Arc::new(tokio::sync::Mutex::new(Vec::<Vec<u32>>::new()));

    let message_count_server = message_count.clone();
    let failed_uids_server = failed_uids.clone();
    let fetch_requests_server = fetch_requests.clone();

    tokio::spawn(async move {
        for _ in 0..8 {
            let Ok((socket, _)) = listener.accept().await else {
                break;
            };
            let current_count = message_count_server.clone();
            let failed = failed_uids_server.clone();
            let requests = fetch_requests_server.clone();
            tokio::spawn(async move {
                let (read_half, mut write_half) = socket.into_split();
                let mut reader = BufReader::new(read_half);
                let _ = write_half
                    .write_all(b"* OK [CAPABILITY IMAP4rev1] Checkpoint test server\r\n")
                    .await;
                let mut line = String::new();

                while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                    let command = line.trim().to_string();
                    let parts: Vec<&str> = command.split_whitespace().collect();
                    let tag = parts.first().copied().unwrap_or("A0");
                    let upper = command.to_uppercase();

                    if upper.contains(" LOGIN ") {
                        let _ = write_half
                            .write_all(format!("{} OK LOGIN completed\r\n", tag).as_bytes())
                            .await;
                    } else if upper.contains(" LIST ") {
                        let _ = write_half
                            .write_all(b"* LIST (\\HasNoChildren) \"/\" \"INBOX\"\r\n")
                            .await;
                        let _ = write_half
                            .write_all(format!("{} OK LIST completed\r\n", tag).as_bytes())
                            .await;
                    } else if upper.contains(" SELECT ") {
                        let count = current_count.load(Ordering::Relaxed);
                        let response = format!(
                            "* {} EXISTS\r\n* OK [UIDVALIDITY 88] Stable\r\n* OK [UIDNEXT {}] Next UID\r\n{} OK [READ-WRITE] SELECT completed\r\n",
                            count,
                            count + 1,
                            tag
                        );
                        let _ = write_half.write_all(response.as_bytes()).await;
                    } else if upper.contains(" UID SEARCH ") {
                        let count = current_count.load(Ordering::Relaxed);
                        let lower = if parts.get(3).map(|v| v.eq_ignore_ascii_case("ALL"))
                            == Some(true)
                        {
                            1
                        } else if parts.get(3).map(|v| v.eq_ignore_ascii_case("UID")) == Some(true)
                        {
                            parts
                                .get(4)
                                .and_then(|range| range.split(':').next())
                                .and_then(|value| value.parse::<u32>().ok())
                                .unwrap_or(1)
                        } else {
                            1
                        };
                        let matches = (lower..=count)
                            .map(|uid| uid.to_string())
                            .collect::<Vec<_>>()
                            .join(" ");
                        let response = if matches.is_empty() {
                            format!("* SEARCH\r\n{} OK SEARCH completed\r\n", tag)
                        } else {
                            format!("* SEARCH {}\r\n{} OK SEARCH completed\r\n", matches, tag)
                        };
                        let _ = write_half.write_all(response.as_bytes()).await;
                    } else if upper.contains(" UID FETCH ") && upper.ends_with("(FLAGS)") {
                        let _ = write_half
                            .write_all(format!("{} OK FLAGS completed\r\n", tag).as_bytes())
                            .await;
                    } else if upper.contains(" UID FETCH ") {
                        let requested: Vec<u32> = parts
                            .get(3)
                            .into_iter()
                            .flat_map(|set| set.split(','))
                            .filter_map(|uid| uid.parse::<u32>().ok())
                            .collect();
                        requests.lock().await.push(requested.clone());
                        let failed_now = failed.lock().await.clone();
                        let mut sequence = 1;
                        for uid in requested {
                            if failed_now.contains(&uid) {
                                continue;
                            }
                            let raw = format!(
                                "From: sender@example.org\r\n\
                                 To: receiver@example.org\r\n\
                                 Subject: Checkpoint message {uid}\r\n\
                                 Date: Sun, 29 Nov 2026 10:00:00 +0000\r\n\
                                 \r\n\
                                 Message body {uid}.\r\n"
                            );
                            let response = format!(
                                "* {} FETCH (UID {} FLAGS () INTERNALDATE \"29-Nov-2026 10:00:00 +0000\" RFC822.SIZE {} BODY[] {{{}}}\r\n{})\r\n",
                                sequence,
                                uid,
                                raw.len(),
                                raw.len(),
                                raw
                            );
                            let _ = write_half.write_all(response.as_bytes()).await;
                            sequence += 1;
                        }
                        let _ = write_half
                            .write_all(format!("{} OK FETCH completed\r\n", tag).as_bytes())
                            .await;
                    } else if upper.contains(" LOGOUT") {
                        let _ = write_half
                            .write_all(
                                format!("* BYE Logging out\r\n{} OK LOGOUT\r\n", tag).as_bytes(),
                            )
                            .await;
                        break;
                    } else {
                        let _ = write_half
                            .write_all(format!("{} OK\r\n", tag).as_bytes())
                            .await;
                    }
                    line.clear();
                }
            });
        }
    });

    (port, message_count, failed_uids, fetch_requests)
}

#[tokio::test]
async fn imap_checkpoint_retries_failed_uids_without_refetching_saved_messages() {
    let temp_dir = temp_dir().join(format!(
        "celestial_imap_checkpoint_{}",
        Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&temp_dir).unwrap();
    let _cleanup = CleanupGuard {
        dir: temp_dir.clone(),
    };
    let account_id = format!("acc_checkpoint_{}", Uuid::new_v4().simple());
    let db = Arc::new(MailDatabase::new(temp_dir.join("mail.db")).unwrap());
    let (port, message_count, failed_uids, fetch_requests) = start_controlled_imap_server().await;
    create_test_account(&db, &account_id, port);

    let mut perf = SyncPerformanceConfig::default();
    perf.speed_mode = SyncSpeedMode::Custom;
    perf.initial_batch_size = 25;
    perf.background_batch_size = 25;
    SyncPerformanceStore::save_global(&db, perf).unwrap();

    let engine = SyncEngine::new(db.clone());
    let initial = engine
        .sync_account_with_secret(&account_id, Some("test-secret".to_string()))
        .await
        .unwrap();
    assert_eq!(initial.status, "up_to_date", "{}", initial.message);
    assert_eq!(initial.messages_retrieved, 2);

    let inbox = db
        .get_folders(&account_id)
        .unwrap()
        .into_iter()
        .find(|folder| folder.server_path == "INBOX")
        .unwrap();
    let initial_state = db.get_sync_state(&account_id, &inbox.id).unwrap().unwrap();
    assert_eq!(initial_state.highest_uid, 2);

    message_count.store(105, Ordering::Relaxed);
    *failed_uids.lock().await = [4, 70].into_iter().collect();
    let partial = engine
        .sync_account_with_secret(&account_id, Some("test-secret".to_string()))
        .await
        .unwrap();
    assert_eq!(partial.status, "partial", "{}", partial.message);
    assert_eq!(partial.messages_retrieved, 101);

    let after_partial = db.get_sync_state(&account_id, &inbox.id).unwrap().unwrap();
    assert_eq!(after_partial.highest_uid, 3);
    let messages = db.get_messages("ALL", 200, 0).unwrap();
    assert_eq!(messages.len(), 103);
    assert!(db
        .get_message_by_id(&format!("msg_{}_{}_5", account_id, inbox.id))
        .unwrap()
        .is_some());
    assert!(db
        .get_message_by_id(&format!("msg_{}_{}_105", account_id, inbox.id))
        .unwrap()
        .is_some());
    assert!(db
        .get_message_by_id(&format!("msg_{}_{}_4", account_id, inbox.id))
        .unwrap()
        .is_none());
    assert!(db
        .get_message_by_id(&format!("msg_{}_{}_70", account_id, inbox.id))
        .unwrap()
        .is_none());

    let diagnostics = db.get_sync_diagnostics(&account_id, 5).unwrap();
    let failed_sync = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.status == "partial")
        .unwrap();
    assert_eq!(failed_sync.messages_failed, 2);
    let error_text = failed_sync.errors.join(" ");
    assert!(error_text.contains("failed_uids=[4]"), "{error_text}");
    assert!(error_text.contains("failed_uids=[70]"), "{error_text}");

    let mut stale_checkpoint = after_partial.clone();
    stale_checkpoint.highest_uid = 105;
    db.update_sync_state(&stale_checkpoint).unwrap();
    *failed_uids.lock().await = HashSet::new();
    let recovered = engine
        .sync_account_with_secret(&account_id, Some("test-secret".to_string()))
        .await
        .unwrap();
    assert_eq!(recovered.status, "up_to_date", "{}", recovered.message);
    assert_eq!(recovered.messages_retrieved, 2);

    let final_state = db.get_sync_state(&account_id, &inbox.id).unwrap().unwrap();
    assert_eq!(final_state.highest_uid, 105);
    let messages = db.get_messages("ALL", 200, 0).unwrap();
    assert_eq!(messages.len(), 105);

    let expected_newest_timestamp =
        chrono::DateTime::parse_from_rfc3339("2026-11-29T10:00:00+00:00")
            .unwrap()
            .timestamp_millis();
    let newest = db
        .get_message_by_id(&format!("msg_{}_{}_105", account_id, inbox.id))
        .unwrap()
        .unwrap();
    assert_eq!(newest.timestamp, expected_newest_timestamp);

    let requests = fetch_requests.lock().await.clone();
    assert_eq!(requests[0], vec![1, 2]);
    assert_eq!(requests[1].len(), 50);
    assert_eq!(requests[2].len(), 50);
    assert_eq!(requests[3], vec![103, 104, 105]);
    assert_eq!(requests[4], vec![4, 70]);
}
