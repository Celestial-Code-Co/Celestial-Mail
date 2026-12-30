use std::collections::HashSet;
use std::env::temp_dir;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Instant;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use uuid::Uuid;

use celestial_mail_engine::storage::db::MailDatabase;
use celestial_mail_engine::storage::models::*;
use celestial_mail_engine::synchronization::engine::SyncEngine;
use celestial_mail_engine::synchronization::performance::{
    SyncPerformanceConfig, SyncPerformanceStore,
};
use celestial_mail_engine::synchronization::telemetry::{
    RollingSpeedMeter, SyncPhase, SyncTelemetryTracker,
};

struct CleanupGuard {
    dir: std::path::PathBuf,
}

impl Drop for CleanupGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn create_test_account(db: &MailDatabase, account_id: &str, protocol: &str, port: u16) {
    let email = format!("{}@example.org", account_id);
    db.insert_account(&AccountRecord {
        id: account_id.to_string(),
        email: email.clone(),
        display_name: format!("Perf Tester ({})", protocol),
        provider_type: if protocol == "pop3" {
            "genericPop3".to_string()
        } else {
            "genericImap".to_string()
        },
        incoming_protocol: protocol.to_string(),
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

async fn start_controlled_pop3_server(
    message_count: u32,
    per_retr_delay_ms: u64,
    disconnect_after_retrs: Option<u32>,
) -> (u16, Arc<AtomicU32>, Arc<tokio::sync::Mutex<Vec<u32>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let retr_counter = Arc::new(AtomicU32::new(0));
    let retr_ids = Arc::new(tokio::sync::Mutex::new(Vec::<u32>::new()));

    let retr_counter_srv = retr_counter.clone();
    let retr_ids_srv = retr_ids.clone();
    let did_disconnect_once = Arc::new(AtomicBool::new(false));

    tokio::spawn(async move {
        let mut uidl_block = String::from("+OK\r\n");
        for i in 1..=message_count {
            uidl_block.push_str(&format!("{} pop-uidl-{:05}\r\n", i, i));
        }
        uidl_block.push_str(".\r\n");
        let uidl_bytes = Arc::new(uidl_block.into_bytes());

        for _ in 0..8 {
            let Ok((socket, _)) = listener.accept().await else {
                break;
            };
            let _ = socket.set_nodelay(true);
            let uidl_data = uidl_bytes.clone();
            let counter = retr_counter_srv.clone();
            let ids_log = retr_ids_srv.clone();
            let disconnected_flag = did_disconnect_once.clone();

            tokio::spawn(async move {
                let (r, mut w) = socket.into_split();
                let mut reader = BufReader::new(r);
                let _ = w.write_all(b"+OK Controlled Scale POP3 Ready\r\n").await;
                let mut line = String::new();
                let mut session_retrs: u32 = 0;

                while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                    let cmd = line.trim().to_string();
                    let upper = cmd.to_uppercase();
                    if upper.starts_with("USER ") || upper.starts_with("PASS ") {
                        let _ = w.write_all(b"+OK\r\n").await;
                    } else if upper == "UIDL" {
                        let _ = w.write_all(&uidl_data).await;
                    } else if upper.starts_with("RETR ") {
                        let msg_num: u32 = cmd
                            .split_whitespace()
                            .nth(1)
                            .and_then(|s| s.parse().ok())
                            .unwrap_or(1);
                        if let Some(limit) = disconnect_after_retrs {
                            if session_retrs >= limit
                                && !disconnected_flag.swap(true, Ordering::SeqCst)
                            {
                                // Simulate abrupt socket drop mid-transfer on first connection
                                break;
                            }
                        }
                        if per_retr_delay_ms > 0 {
                            tokio::time::sleep(std::time::Duration::from_millis(per_retr_delay_ms))
                                .await;
                        }
                        session_retrs += 1;
                        counter.fetch_add(1, Ordering::Relaxed);
                        ids_log.lock().await.push(msg_num);

                        let body = format!(
                            "From: \"Sender {n}\" <sender{n}@example.org>\r\n\
                             To: receiver@example.org\r\n\
                             Subject: Scale Benchmark Message #{n}\r\n\
                             Date: Sat, 29 Nov 2026 10:00:00 +0000\r\n\
                             \r\n\
                             This is body payload for message #{n} with enough realistic content for throughput testing.\r\n",
                            n = msg_num
                        );
                        let resp = format!("+OK {} octets\r\n{}.\r\n", body.len(), body);
                        if w.write_all(resp.as_bytes()).await.is_err() {
                            break;
                        }
                    } else if upper == "QUIT" {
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

    (port, retr_counter, retr_ids)
}

async fn run_pop3_scale_case(count: u32) {
    let temp_dir = temp_dir().join(format!(
        "celestial_pop3_scale_{}_{}",
        count,
        Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&temp_dir).unwrap();
    let db_path = temp_dir.join("mail.db");
    let account_id = format!("acc_pop_scale_{}_{}", count, Uuid::new_v4().simple());
    let _cleanup = CleanupGuard {
        dir: temp_dir.clone(),
    };

    let (port, retr_counter, _) = start_controlled_pop3_server(count, 0, None).await;
    let db = Arc::new(MailDatabase::new(&db_path).unwrap());
    create_test_account(&db, &account_id, "pop3", port);
    // Explicitly opt in to inline attachment disk persistence for this test
    // (Balanced default defers inline attachment downloads so mail sync stays fast).
    let mut cfg = SyncPerformanceConfig::default();
    cfg.fetch_attachments_inline = true;
    SyncPerformanceStore::save_global(&db, cfg).unwrap();
    let engine = SyncEngine::new(db.clone());

    let started = Instant::now();
    let res1 = engine
        .sync_account_with_secret(&account_id, Some("test-secret".to_string()))
        .await
        .unwrap();
    let wall_ms = started.elapsed().as_millis();

    assert_eq!(
        res1.status, "up_to_date",
        "status={}, msg={}",
        res1.status, res1.message
    );
    assert_eq!(
        res1.messages_retrieved, count,
        "Expected ONE Send & Receive to download all {} messages, got {}",
        count, res1.messages_retrieved
    );
    assert_eq!(retr_counter.load(Ordering::Relaxed), count);
    assert!(res1.total_bytes_downloaded > 0);

    let stored = db.get_messages("ALL", count + 100, 0).unwrap();
    assert_eq!(stored.len() as u32, count);
    let unique_ids: HashSet<&str> = stored.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(
        unique_ids.len() as u32,
        count,
        "No duplicate message IDs allowed"
    );

    // Second sync must skip all known UIDLs with 0 RETR commands
    retr_counter.store(0, Ordering::Relaxed);
    let res2 = engine
        .sync_account_with_secret(&account_id, Some("test-secret".to_string()))
        .await
        .unwrap();
    assert_eq!(res2.status, "up_to_date");
    assert_eq!(res2.messages_retrieved, 0);
    assert_eq!(retr_counter.load(Ordering::Relaxed), 0);
    assert_eq!(
        db.get_messages("ALL", count + 100, 0).unwrap().len() as u32,
        count
    );

    println!(
        "[POP3 SCALE {} msgs] wall={}ms engine_elapsed={}ms bytes={} avg_bps={:.1} B/s",
        count, wall_ms, res1.elapsed_ms, res1.total_bytes_downloaded, res1.average_bytes_per_sec
    );
}

#[tokio::test]
async fn test_pop3_scale_50_100_101_250_500_1000_messages() {
    for count in [50u32, 100, 101, 250, 500, 1000] {
        run_pop3_scale_case(count).await;
    }
}

#[tokio::test]
async fn test_imap_single_sync_250_messages_no_100_cap_and_no_duplicates() {
    let temp_dir = temp_dir().join(format!("celestial_imap_250_{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&temp_dir).unwrap();
    let db_path = temp_dir.join("mail.db");
    let account_id = format!("acc_imap_250_{}", Uuid::new_v4().simple());
    let _cleanup = CleanupGuard {
        dir: temp_dir.clone(),
    };

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let conn_count = Arc::new(AtomicU32::new(0));
    let conn_count_srv = conn_count.clone();
    let fetch_count = Arc::new(AtomicU32::new(0));
    let fetch_count_srv = fetch_count.clone();

    let raw_msg = concat!(
        "From: \"IMAP Scale\" <imap@example.org>\r\n",
        "To: user@example.org\r\n",
        "Subject: IMAP Scale Message\r\n",
        "Date: Sat, 29 Nov 2026 10:00:00 +0000\r\n",
        "\r\n",
        "IMAP full-sync verification body.\r\n"
    );

    tokio::spawn(async move {
        for _ in 0..4 {
            let Ok((socket, _)) = listener.accept().await else {
                break;
            };
            let _ = socket.set_nodelay(true);
            conn_count_srv.fetch_add(1, Ordering::Relaxed);
            let f_cnt = fetch_count_srv.clone();
            let raw = raw_msg.to_string();

            tokio::spawn(async move {
                let (r, mut w) = socket.into_split();
                let mut reader = BufReader::new(r);
                let _ = w
                    .write_all(b"* OK [CAPABILITY IMAP4rev1] Scale IMAP Ready\r\n")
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
                            .write_all(format!("{} OK LIST completed\r\n", tag).as_bytes())
                            .await;
                    } else if upper.contains(" SELECT ") {
                        let _ = w
                            .write_all(b"* 250 EXISTS\r\n* OK [UIDVALIDITY 88] Ok\r\n")
                            .await;
                        let _ = w
                            .write_all(
                                format!("{} OK [READ-WRITE] SELECT completed\r\n", tag).as_bytes(),
                            )
                            .await;
                    } else if upper.contains(" UID SEARCH ALL") {
                        let uids = (1..=250)
                            .map(|u| u.to_string())
                            .collect::<Vec<_>>()
                            .join(" ");
                        let _ = w
                            .write_all(format!("* SEARCH {}\r\n", uids).as_bytes())
                            .await;
                        let _ = w
                            .write_all(format!("{} OK SEARCH completed\r\n", tag).as_bytes())
                            .await;
                    } else if upper.contains(" UID SEARCH ") {
                        let _ = w.write_all(b"* SEARCH\r\n").await;
                        let _ = w
                            .write_all(format!("{} OK SEARCH completed\r\n", tag).as_bytes())
                            .await;
                    } else if upper.contains(" UID FETCH ") && upper.contains("(FLAGS)") {
                        let _ = w
                            .write_all(format!("{} OK FLAGS completed\r\n", tag).as_bytes())
                            .await;
                    } else if upper.contains(" UID FETCH ") {
                        let parts: Vec<&str> = trimmed.split_whitespace().collect();
                        let uid_set_str = parts.get(3).copied().unwrap_or("");
                        for (idx, uid_str) in uid_set_str.split(',').enumerate() {
                            if let Ok(uid) = uid_str.parse::<u32>() {
                                f_cnt.fetch_add(1, Ordering::Relaxed);
                                let resp = format!(
                                    "* {} FETCH (UID {} FLAGS () INTERNALDATE \"29-Nov-2026 10:00:00 +0000\" RFC822.SIZE {} BODY[] {{{}}}\r\n{})\r\n",
                                    idx + 1,
                                    uid,
                                    raw.len(),
                                    raw.len(),
                                    raw
                                );
                                let _ = w.write_all(resp.as_bytes()).await;
                            }
                        }
                        let _ = w
                            .write_all(format!("{} OK FETCH completed\r\n", tag).as_bytes())
                            .await;
                    } else if upper.contains(" LOGOUT") {
                        let _ = w.write_all(b"* BYE\r\n").await;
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

    let db = Arc::new(MailDatabase::new(&db_path).unwrap());
    create_test_account(&db, &account_id, "imap", port);
    let engine = SyncEngine::new(db.clone());

    let res1 = engine
        .sync_account_with_secret(&account_id, Some("test-secret".to_string()))
        .await
        .unwrap();
    assert_eq!(res1.status, "up_to_date", "msg={}", res1.message);
    assert_eq!(res1.messages_retrieved, 250);
    // Single reused session for LIST + SELECT + SEARCH + FETCH!
    assert_eq!(conn_count.load(Ordering::Relaxed), 1);
    assert_eq!(fetch_count.load(Ordering::Relaxed), 250);
    assert_eq!(db.get_messages("ALL", 500, 0).unwrap().len(), 250);

    // Second sync: zero fetches, zero duplicates
    fetch_count.store(0, Ordering::Relaxed);
    let res2 = engine
        .sync_account_with_secret(&account_id, Some("test-secret".to_string()))
        .await
        .unwrap();
    assert_eq!(res2.status, "up_to_date");
    assert_eq!(res2.messages_retrieved, 0);
    assert_eq!(fetch_count.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn test_live_progress_cancellation_and_resume() {
    let temp_dir = temp_dir().join(format!(
        "celestial_cancel_resume_{}",
        Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&temp_dir).unwrap();
    let db_path = temp_dir.join("mail.db");
    let account_id = format!("acc_cancel_{}", Uuid::new_v4().simple());
    let _cleanup = CleanupGuard {
        dir: temp_dir.clone(),
    };

    // 150 messages with 8ms per RETR (~1.2s total) so we can observe live progress and cancel cleanly mid-flight
    let (port, retr_counter, retr_ids) = start_controlled_pop3_server(150, 8, None).await;
    let db = Arc::new(MailDatabase::new(&db_path).unwrap());
    create_test_account(&db, &account_id, "pop3", port);
    let engine = Arc::new(SyncEngine::new(db.clone()));

    let engine_bg = engine.clone();
    let acc_bg = account_id.clone();
    let sync_handle = tokio::spawn(async move {
        engine_bg
            .sync_account_with_secret(&acc_bg, Some("test-secret".to_string()))
            .await
    });

    let mut saw_downloading = false;
    let mut saw_positive_speed = false;
    let mut saw_eta = false;

    for _ in 0..100 {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        let snap = engine.progress_snapshot();
        if snap.phase == "downloading_messages" {
            saw_downloading = true;
            assert_eq!(snap.messages_discovered, 150);
            assert_eq!(
                snap.messages_discovered - snap.messages_downloaded,
                snap.messages_remaining
            );
        }
        if snap.current_bytes_per_sec > 0.0 && snap.total_bytes_downloaded > 0 {
            saw_positive_speed = true;
        }
        if snap.estimated_remaining_ms.is_some() {
            saw_eta = true;
        }
        if snap.messages_downloaded >= 35 {
            engine.cancel_sync(Some(&account_id));
            break;
        }
    }

    let cancel_res = sync_handle.await.unwrap().unwrap();
    assert!(
        saw_downloading,
        "Expected to observe downloading_messages phase"
    );
    assert!(
        saw_positive_speed,
        "Expected live positive byte throughput during sync"
    );
    assert!(
        saw_eta,
        "Expected ETA once >= 3 messages and >= 300ms elapsed"
    );
    assert_eq!(cancel_res.status, "cancelled");
    assert!(cancel_res.messages_retrieved >= 35 && cancel_res.messages_retrieved < 150);

    let after_cancel_snap = engine.progress_snapshot();
    assert!(!after_cancel_snap.is_syncing);
    assert_eq!(after_cancel_snap.phase, "cancelled");
    assert_eq!(after_cancel_snap.current_bytes_per_sec, 0.0);

    let saved_partial = db.get_messages("ALL", 500, 0).unwrap();
    assert_eq!(saved_partial.len() as u32, cancel_res.messages_retrieved);

    // Clear RETR log & resume sync -> must download ONLY remaining messages without duplicates
    retr_counter.store(0, Ordering::Relaxed);
    let first_pass_ids: HashSet<u32> = retr_ids.lock().await.drain(..).collect();

    let resume_res = engine
        .sync_account_with_secret(&account_id, Some("test-secret".to_string()))
        .await
        .unwrap();
    assert_eq!(resume_res.status, "up_to_date");
    assert_eq!(
        cancel_res.messages_retrieved + resume_res.messages_retrieved,
        150
    );

    let resumed_ids = retr_ids.lock().await;
    for id in resumed_ids.iter() {
        assert!(
            !first_pass_ids.contains(id),
            "Message {} was re-downloaded after cancel+resume!",
            id
        );
    }

    let final_all = db.get_messages("ALL", 500, 0).unwrap();
    assert_eq!(final_all.len(), 150);
}

#[tokio::test]
async fn test_interrupted_pop3_disconnect_resumes_cleanly() {
    let temp_dir = temp_dir().join(format!("celestial_drop_resume_{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&temp_dir).unwrap();
    let db_path = temp_dir.join("mail.db");
    let account_id = format!("acc_drop_{}", Uuid::new_v4().simple());
    let _cleanup = CleanupGuard {
        dir: temp_dir.clone(),
    };

    // Server abruptly closes socket after 60 RETRs on first connection
    let (port, _, _) = start_controlled_pop3_server(120, 0, Some(60)).await;
    let db = Arc::new(MailDatabase::new(&db_path).unwrap());
    create_test_account(&db, &account_id, "pop3", port);
    // Explicitly opt in to inline attachment disk persistence for this test
    // (Balanced default defers inline attachment downloads so mail sync stays fast).
    let mut cfg = SyncPerformanceConfig::default();
    cfg.fetch_attachments_inline = true;
    SyncPerformanceStore::save_global(&db, cfg).unwrap();
    let engine = SyncEngine::new(db.clone());

    let res1 = engine
        .sync_account_with_secret(&account_id, Some("test-secret".to_string()))
        .await
        .unwrap();
    // All messages committed before the drop stay saved; seamless auto-reconnect may also finish all 120.
    let after_drop = db.get_messages("ALL", 200, 0).unwrap();
    assert!(
        after_drop.len() >= 50 && after_drop.len() <= 120,
        "len={}",
        after_drop.len()
    );

    let res2 = engine
        .sync_account_with_secret(&account_id, Some("test-secret".to_string()))
        .await
        .unwrap();
    assert_eq!(res2.status, "up_to_date");
    assert_eq!(res1.messages_retrieved + res2.messages_retrieved, 120);
    assert_eq!(db.get_messages("ALL", 200, 0).unwrap().len(), 120);
}

#[tokio::test]
async fn test_large_attachments_persist_without_excessive_memory() {
    let temp_dir = temp_dir().join(format!("celestial_large_att_{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&temp_dir).unwrap();
    let db_path = temp_dir.join("mail.db");
    let account_id = format!("acc_att_{}", Uuid::new_v4().simple());
    let _cleanup = CleanupGuard {
        dir: temp_dir.clone(),
    };

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();

    // 8 messages x 2 MiB binary payload (~2.7 MiB base64 each = ~21 MiB transferred)
    let raw_att_bytes = vec![0x41u8; 2 * 1024 * 1024];
    let b64_line_body = {
        let mut s = String::new();
        // 'AAAA' repeated base64 encodes 3 zero-like bytes; 0x41 -> QQQ...
        // Build valid 76-char wrapped base64 of 2 MiB of 'A' (0x41): "QQ==" pattern for chunks of 3 bytes = "QUFB"
        let chunk_count = raw_att_bytes.len() / 3;
        let rem = raw_att_bytes.len() % 3;
        let mut full_b64 = String::with_capacity((raw_att_bytes.len() * 4) / 3 + 16);
        for _ in 0..chunk_count {
            full_b64.push_str("QUFB");
        }
        if rem == 1 {
            full_b64.push_str("QQ==");
        } else if rem == 2 {
            full_b64.push_str("QUF=");
        }
        for chunk in full_b64.as_bytes().chunks(76) {
            s.push_str(std::str::from_utf8(chunk).unwrap());
            s.push_str("\r\n");
        }
        s
    };

    let mime_template = Arc::new(format!(
        "From: \"Large Sender\" <large@example.org>\r\n\
         To: user@example.org\r\n\
         Subject: Large Attachment Email\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"LARGEBOUNDARY\"\r\n\
         \r\n\
         --LARGEBOUNDARY\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         \r\n\
         Please see large binary attachment.\r\n\
         --LARGEBOUNDARY\r\n\
         Content-Type: application/octet-stream; name=\"payload.bin\"\r\n\
         Content-Transfer-Encoding: base64\r\n\
         Content-Disposition: attachment; filename=\"payload.bin\"\r\n\
         \r\n\
         {}\
         --LARGEBOUNDARY--\r\n",
        b64_line_body
    ));

    tokio::spawn(async move {
        if let Ok((socket, _)) = listener.accept().await {
            let _ = socket.set_nodelay(true);
            let (r, mut w) = socket.into_split();
            let mut reader = BufReader::new(r);
            let _ = w.write_all(b"+OK Large POP3 Ready\r\n").await;
            let mut line = String::new();
            while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                let cmd = line.trim().to_uppercase();
                if cmd.starts_with("USER ") || cmd.starts_with("PASS ") {
                    let _ = w.write_all(b"+OK\r\n").await;
                } else if cmd == "UIDL" {
                    let mut out = String::from("+OK\r\n");
                    for i in 1..=8 {
                        out.push_str(&format!("{} large-uidl-{}\r\n", i, i));
                    }
                    out.push_str(".\r\n");
                    let _ = w.write_all(out.as_bytes()).await;
                } else if cmd.starts_with("RETR ") {
                    let hdr = format!("+OK {} octets\r\n", mime_template.len());
                    let _ = w.write_all(hdr.as_bytes()).await;
                    let _ = w.write_all(mime_template.as_bytes()).await;
                    let _ = w.write_all(b".\r\n").await;
                } else if cmd == "QUIT" {
                    let _ = w.write_all(b"+OK Bye\r\n").await;
                    break;
                } else {
                    let _ = w.write_all(b"-ERR Unknown\r\n").await;
                }
                line.clear();
            }
        }
    });

    let db = Arc::new(MailDatabase::new(&db_path).unwrap());
    create_test_account(&db, &account_id, "pop3", port);
    // Explicitly opt in to inline attachment disk persistence for this test
    // (Balanced default defers inline attachment downloads so mail sync stays fast).
    let mut cfg = SyncPerformanceConfig::default();
    cfg.fetch_attachments_inline = true;
    SyncPerformanceStore::save_global(&db, cfg).unwrap();
    let engine = SyncEngine::new(db.clone());

    let res = engine
        .sync_account_with_secret(&account_id, Some("test-secret".to_string()))
        .await
        .unwrap();
    assert_eq!(res.status, "up_to_date");
    assert_eq!(res.messages_retrieved, 8);
    assert!(res.total_bytes_downloaded > 20 * 1024 * 1024);

    let msgs = db.get_messages("ALL", 50, 0).unwrap();
    assert_eq!(msgs.len(), 8);
    for msg in msgs {
        assert!(msg.has_attachments);
        assert_eq!(msg.attachments.len(), 1);
        assert_eq!(msg.attachments[0].size_bytes, 2 * 1024 * 1024);
        let path = msg.attachments[0].local_path.as_ref().unwrap();
        assert_eq!(std::fs::metadata(path).unwrap().len(), 2 * 1024 * 1024);
    }
}

#[tokio::test]
async fn test_speed_meter_accuracy_and_controlled_speed_probe() {
    // 1. Unit tests for RollingSpeedMeter & SyncTelemetryTracker accuracy + zero handling
    let mut meter = RollingSpeedMeter::new();
    assert_eq!(meter.current_bytes_per_sec(), 0.0);
    assert_eq!(meter.average_bytes_per_sec(), 0.0);

    meter.reset();
    assert_eq!(meter.current_bytes_per_sec(), 0.0);

    let tracker = SyncTelemetryTracker::new();
    tracker.begin_sync("acc_1", "Tester", "pop3");
    tracker.set_phase(SyncPhase::DownloadingMessages, "Connected");
    tracker.set_discovered_messages(10);
    // Fewer than 3 messages downloaded -> ETA must remain None
    tracker.increment_downloaded(2);
    let snap_early = tracker.snapshot();
    assert_eq!(snap_early.estimated_remaining_ms, None);
    assert_eq!(snap_early.current_bytes_per_sec, 0.0);

    tokio::time::sleep(std::time::Duration::from_millis(350)).await;
    tracker.record_bytes(1_000_000);
    tracker.increment_downloaded(3);
    let snap_active = tracker.snapshot();
    assert!(snap_active.current_bytes_per_sec > 0.0);
    assert!(snap_active.average_bytes_per_sec > 0.0);
    let expected_mbps = (snap_active.current_bytes_per_sec * 8.0) / 1_000_000.0;
    assert!((snap_active.mail_download_mbps - expected_mbps).abs() < 1e-6);
    assert!(snap_active.estimated_remaining_ms.is_some());

    tracker.finish_sync(SyncPhase::Completed, "Completed", None);
    let snap_done = tracker.snapshot();
    assert_eq!(snap_done.current_bytes_per_sec, 0.0);

    // 2. Controlled HTTP download + upload speed probe test
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let payload_size = 1_048_576usize;

    tokio::spawn(async move {
        for _ in 0..2 {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = vec![0u8; 65536];
                let mut req_head = Vec::new();
                loop {
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    req_head.extend_from_slice(&buf[..n]);
                    if req_head.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                let head_str = String::from_utf8_lossy(&req_head);
                if head_str.starts_with("GET ") {
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        payload_size
                    );
                    let _ = socket.write_all(hdr.as_bytes()).await;
                    let body = vec![0x5Au8; payload_size];
                    let _ = socket.write_all(&body).await;
                } else if head_str.starts_with("POST ") {
                    let content_len = head_str
                        .lines()
                        .find(|l| l.to_ascii_lowercase().starts_with("content-length:"))
                        .and_then(|l| l.split(':').nth(1))
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    let hdr_end = req_head.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
                    let mut received = req_head.len().saturating_sub(hdr_end);
                    while received < content_len {
                        let n = socket.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        received += n;
                    }
                    let _ = socket
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nOK",
                        )
                        .await;
                }
            });
        }
    });

    let temp_dir = temp_dir().join(format!("celestial_probe_{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&temp_dir).unwrap();
    let db = Arc::new(MailDatabase::new(temp_dir.join("mail.db")).unwrap());
    let engine = SyncEngine::new(db);

    let dl_url = format!("http://127.0.0.1:{}/payload.bin", port);
    let up_url = format!("http://127.0.0.1:{}/upload", port);
    let probe = engine
        .run_controlled_speed_test(&dl_url, Some(&up_url), 262_144)
        .await;

    assert!(probe.enabled);
    assert_eq!(probe.error, None);
    assert_eq!(probe.bytes_downloaded, payload_size as u64);
    assert_eq!(probe.bytes_uploaded, 262_144);
    assert!(probe.download_mbps.unwrap_or(0.0) > 0.0);
    assert!(probe.upload_mbps.unwrap_or(0.0) > 0.0);
    assert!(probe.latency_ms.is_some());

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[tokio::test]
async fn test_bandwidth_limiter_throttles_real_pop3_transfer() {
    let temp_dir = temp_dir().join(format!("celestial_bw_limit_{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&temp_dir).unwrap();
    let db_path = temp_dir.join("mail.db");
    let account_id = format!("acc_bw_{}", Uuid::new_v4().simple());
    let _cleanup = CleanupGuard {
        dir: temp_dir.clone(),
    };

    // Start a POP3 server with 20 messages, each ~32 KB (~640 KB total)
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let msg_count = 20u32;
    let payload_body = "X".repeat(32 * 1024);

    tokio::spawn(async move {
        let mut uidl_block = String::from("+OK\r\n");
        for i in 1..=msg_count {
            uidl_block.push_str(&format!("{} bw-uidl-{:04}\r\n", i, i));
        }
        uidl_block.push_str(".\r\n");

        if let Ok((socket, _)) = listener.accept().await {
            let _ = socket.set_nodelay(true);
            let (r, mut w) = socket.into_split();
            let mut reader = BufReader::new(r);
            let _ = w.write_all(b"+OK BW Test POP3\r\n").await;
            let mut line = String::new();
            while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                let cmd = line.trim().to_string();
                let upper = cmd.to_uppercase();
                if upper.starts_with("USER ") || upper.starts_with("PASS ") {
                    let _ = w.write_all(b"+OK\r\n").await;
                } else if upper == "UIDL" {
                    let _ = w.write_all(uidl_block.as_bytes()).await;
                } else if upper.starts_with("RETR ") {
                    let msg_num = cmd.split_whitespace().nth(1).unwrap_or("1");
                    let body = format!(
                        "From: bw@example.org\r\nSubject: BW #{}\r\n\r\n{}\r\n",
                        msg_num, payload_body
                    );
                    let resp = format!("+OK {} octets\r\n{}.\r\n", body.len(), body);
                    if w.write_all(resp.as_bytes()).await.is_err() {
                        break;
                    }
                } else if upper == "QUIT" {
                    let _ = w.write_all(b"+OK Bye\r\n").await;
                    break;
                } else {
                    let _ = w.write_all(b"-ERR Unknown\r\n").await;
                }
                line.clear();
            }
        }
    });

    let db = Arc::new(MailDatabase::new(&db_path).unwrap());
    create_test_account(&db, &account_id, "pop3", port);
    // Explicitly opt in to inline attachment disk persistence for this test
    // (Balanced default defers inline attachment downloads so mail sync stays fast).
    let mut cfg = SyncPerformanceConfig::default();
    cfg.fetch_attachments_inline = true;
    SyncPerformanceStore::save_global(&db, cfg).unwrap();
    let engine = SyncEngine::new(db.clone());
    // Set real 256 KB/s bandwidth limit (262,144 bytes/sec)
    engine.set_download_speed_limit(262_144);

    let started = Instant::now();
    let res = engine
        .sync_account_with_secret(&account_id, Some("secret".to_string()))
        .await
        .unwrap();
    let elapsed_secs = started.elapsed().as_secs_f64();

    assert_eq!(res.status, "up_to_date");
    assert_eq!(res.messages_retrieved, msg_count);
    // ~640 KB at 256 KB/s should take ~2.0-2.5s (well above unthrottled <0.1s)
    assert!(
        elapsed_secs >= 1.5,
        "Expected throttled transfer >= 1.5s at 256 KB/s for {} bytes, took {:.3}s",
        res.total_bytes_downloaded,
        elapsed_secs
    );
    assert!(
        res.average_bytes_per_sec <= 360_000.0,
        "Expected average throughput near 256 KB/s, got {:.1} B/s",
        res.average_bytes_per_sec
    );
    println!(
        "[BW LIMIT 256 KB/s] bytes={} elapsed={:.2}s avg_bps={:.1} B/s",
        res.total_bytes_downloaded, elapsed_secs, res.average_bytes_per_sec
    );
}

#[tokio::test]
async fn test_max_messages_per_sync_reports_partial_and_continues() {
    let temp_dir = temp_dir().join(format!("celestial_msg_limit_{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&temp_dir).unwrap();
    let db_path = temp_dir.join("mail.db");
    let account_id = format!("acc_limit_{}", Uuid::new_v4().simple());
    let _cleanup = CleanupGuard {
        dir: temp_dir.clone(),
    };

    let (port, _, _) = start_controlled_pop3_server(60, 0, None).await;
    let db = Arc::new(MailDatabase::new(&db_path).unwrap());
    create_test_account(&db, &account_id, "pop3", port);
    db.set_setting("max_messages_per_sync", "25").unwrap();

    let engine = SyncEngine::new(db.clone());
    let res1 = engine
        .sync_account_with_secret(&account_id, Some("secret".to_string()))
        .await
        .unwrap();
    assert_eq!(
        res1.status, "partial",
        "Must report partial when message limit reached"
    );
    assert_eq!(res1.messages_retrieved, 25);
    assert!(res1.message.contains("more messages remain"));

    // Switch back to Unlimited (0) and continue
    db.set_setting("max_messages_per_sync", "0").unwrap();
    let res2 = engine
        .sync_account_with_secret(&account_id, Some("secret".to_string()))
        .await
        .unwrap();
    assert_eq!(res2.status, "up_to_date");
    assert_eq!(res2.messages_retrieved, 35);
    assert_eq!(db.get_messages("ALL", 100, 0).unwrap().len(), 60);
}

#[tokio::test]
async fn test_pop3_delete_after_download_issues_dele() {
    let temp_dir = temp_dir().join(format!("celestial_pop3_dele_{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&temp_dir).unwrap();
    let db_path = temp_dir.join("mail.db");
    let account_id = format!("acc_dele_{}", Uuid::new_v4().simple());
    let _cleanup = CleanupGuard {
        dir: temp_dir.clone(),
    };

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let deleted_nums = Arc::new(tokio::sync::Mutex::new(Vec::<u32>::new()));
    let deleted_srv = deleted_nums.clone();

    tokio::spawn(async move {
        if let Ok((socket, _)) = listener.accept().await {
            let (r, mut w) = socket.into_split();
            let mut reader = BufReader::new(r);
            let _ = w.write_all(b"+OK DELE Test POP3\r\n").await;
            let mut line = String::new();
            while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                let cmd = line.trim().to_string();
                let upper = cmd.to_uppercase();
                if upper.starts_with("USER ") || upper.starts_with("PASS ") {
                    let _ = w.write_all(b"+OK\r\n").await;
                } else if upper == "UIDL" {
                    let _ = w
                        .write_all(b"+OK\r\n1 dele-u-1\r\n2 dele-u-2\r\n3 dele-u-3\r\n.\r\n")
                        .await;
                } else if upper.starts_with("RETR ") {
                    let n = cmd.split_whitespace().nth(1).unwrap_or("1");
                    let body = format!("From: a@b.com\r\nSubject: Msg {}\r\n\r\nBody {}\r\n", n, n);
                    let resp = format!("+OK {} octets\r\n{}.\r\n", body.len(), body);
                    let _ = w.write_all(resp.as_bytes()).await;
                } else if upper.starts_with("DELE ") {
                    if let Some(n) = cmd
                        .split_whitespace()
                        .nth(1)
                        .and_then(|s| s.parse::<u32>().ok())
                    {
                        deleted_srv.lock().await.push(n);
                    }
                    let _ = w.write_all(b"+OK Deleted\r\n").await;
                } else if upper == "QUIT" {
                    let _ = w.write_all(b"+OK Bye\r\n").await;
                    break;
                } else {
                    let _ = w.write_all(b"-ERR Unknown\r\n").await;
                }
                line.clear();
            }
        }
    });

    let db = Arc::new(MailDatabase::new(&db_path).unwrap());
    create_test_account(&db, &account_id, "pop3", port);
    db.set_setting("pop3_leave_on_server", "false").unwrap();
    db.set_setting("pop3_delete_after_download", "true")
        .unwrap();

    let engine = SyncEngine::new(db.clone());
    let res = engine
        .sync_account_with_secret(&account_id, Some("secret".to_string()))
        .await
        .unwrap();
    assert_eq!(res.status, "up_to_date");
    assert_eq!(res.messages_retrieved, 3);
    assert_eq!(*deleted_nums.lock().await, vec![1, 2, 3]);
}
