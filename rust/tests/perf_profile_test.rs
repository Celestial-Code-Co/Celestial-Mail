use celestial_mail_engine::storage::cst_format::{
    build_cst_payload_from_db, validate_cst_file, write_cst_file, CST_MASTER_KEY_VAULT_ID,
};
use celestial_mail_engine::storage::db::MailDatabase;
use celestial_mail_engine::storage::layout::inventory_storage;
use celestial_mail_engine::storage::models::{AccountRecord, AttachmentRecord, MessageRecord};
use std::fs;
use std::path::PathBuf;
use std::time::Instant;
use uuid::Uuid;

fn make_temp_root(tag: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("celestial_prof_{tag}_{}", Uuid::new_v4().simple()));
    fs::create_dir_all(dir.join("Data")).unwrap();
    fs::create_dir_all(dir.join("Attachments")).unwrap();
    dir
}

fn seed_realistic_mailbox(
    db: &MailDatabase,
    att_dir: &std::path::Path,
    msg_count: usize,
    att_count: usize,
    att_bytes: usize,
) -> String {
    let _batch = db.begin_cst_batch();
    let acc = AccountRecord {
        id: "acc_prof_1".to_string(),
        email: "perf@example.test".to_string(),
        display_name: "Perf Test".to_string(),
        provider_type: "IMAP".to_string(),
        incoming_protocol: "imap".to_string(),
        auth_mode: "password".to_string(),
        imap_host: "127.0.0.1".to_string(),
        imap_port: 143,
        imap_ssl: false,
        smtp_host: "127.0.0.1".to_string(),
        smtp_port: 25,
        smtp_ssl: false,
        is_active: true,
        created_at: 1_700_000_000_000,
        incoming_username: Some("perf@example.test".to_string()),
        incoming_security: "none".to_string(),
        smtp_username: Some("perf@example.test".to_string()),
        smtp_security: "none".to_string(),
        smtp_auth_mode: "password".to_string(),
        leave_on_server: true,
        oauth_config_json: None,
    };
    db.insert_account(&acc).unwrap();
    let inbox = db
        .ensure_account_folder(&acc.id, "inbox", "Inbox", "INBOX")
        .unwrap();

    let html_body = format!(
        "<html><body>{}</body></html>",
        "Hello performance benchmark! ".repeat(120)
    );
    let plain_body = "Hello performance benchmark! ".repeat(60);
    let mut batch = Vec::with_capacity(200);
    for i in 0..msg_count {
        let mid = format!("msg_prof_{i}");
        let mut atts = Vec::new();
        if i < att_count {
            let att_path = att_dir.join(format!("blob_{i}.bin"));
            let mut payload = vec![(i & 0xff) as u8; att_bytes];
            if payload.len() >= 4 {
                payload[0..4].copy_from_slice(&(i as u32).to_le_bytes());
            }
            fs::write(&att_path, &payload).unwrap();
            atts.push(AttachmentRecord {
                id: format!("att_prof_{i}"),
                message_id: mid.clone(),
                filename: format!("report_{i}.bin"),
                content_type: "application/octet-stream".to_string(),
                size_bytes: payload.len() as u64,
                local_path: Some(att_path.to_string_lossy().to_string()),
                is_downloaded: true,
            });
        }
        batch.push(MessageRecord {
            id: mid,
            account_id: acc.id.clone(),
            folder_id: inbox.clone(),
            server_uid: (i + 1) as u32,
            server_uidl: Some(format!("uidl-{i}")),
            sender_name: "Sender".to_string(),
            sender_address: format!("sender{}@example.test", i % 50),
            to_recipients: vec!["perf@example.test".to_string()],
            cc_recipients: vec![],
            bcc_recipients: vec![],
            subject: format!("Performance benchmark message #{i}"),
            snippet: "Hello performance benchmark!".to_string(),
            body_text: plain_body.clone(),
            body_html: Some(html_body.clone()),
            timestamp: 1_700_000_000 + i as i64,
            is_read: false,
            is_starred: false,
            is_important: false,
            is_draft: false,
            has_attachments: !atts.is_empty(),
            size_bytes: (plain_body.len() + html_body.len()) as u64,
            attachments: atts,
            tag_ids: vec![],
        });
        if batch.len() == 200 {
            db.save_messages_batch(&batch).unwrap();
            batch.clear();
        }
    }
    if !batch.is_empty() {
        db.save_messages_batch(&batch).unwrap();
    }
    inbox
}

#[test]
fn profile_realistic_mailbox_hot_paths() {
    let root = make_temp_root("cst_1000");
    let cst_path = root.join("Data").join("celestial_mail.cst");
    let key = [0x42u8; 32];
    let db = MailDatabase::open_cst_store(&root, &cst_path, key, CST_MASTER_KEY_VAULT_ID).unwrap();

    // 1,000 messages (~5 KB HTML+text each = ~5 MB) + 20 distinct 250 KB attachments (~5 MB raw / ~6.7 MB base64)
    let t_seed = Instant::now();
    let _inbox = seed_realistic_mailbox(&db, &root.join("Attachments"), 1000, 20, 250 * 1024);
    db.flush_cst().unwrap();
    let seed_ms = t_seed.elapsed().as_millis();
    let cst_size = fs::metadata(&cst_path).map(|m| m.len()).unwrap_or(0);
    println!("[PROFILE 1000 msgs + 20x250KB] seed+commit={seed_ms}ms cst_bytes={cst_size}");

    // Single set_read latency (non-blocking coalesced flusher)
    let t_mr = Instant::now();
    db.set_read("msg_prof_0", true).unwrap();
    println!("[PROFILE] set_read(1 msg)={}ms", t_mr.elapsed().as_millis());

    // Single set_setting latency (non-blocking coalesced flusher)
    let t_ss = Instant::now();
    db.set_setting("ui_probe_key", "probe_val").unwrap();
    println!(
        "[PROFILE] set_setting(1 key)={}ms",
        t_ss.elapsed().as_millis()
    );

    // Measure actual coalesced incremental CSTF delta frame append (NO full 13 MB rewrite!)
    let t_rt = Instant::now();
    db.flush_cst().unwrap();
    let rt_ms = t_rt.elapsed().as_millis();
    let info_after = db.cst_runtime_info();
    println!(
        "[PROFILE] incremental_delta_commit(2 writes)={rt_ms}ms delta_frames={} delta_bytes={} stored={} indexed={} pending={} att_bytes={}",
        info_after.delta_frame_count,
        info_after.delta_bytes,
        info_after.stored_messages,
        info_after.fts_indexed_messages,
        info_after.pending_index_messages,
        info_after.attachment_storage_bytes
    );
    assert_eq!(info_after.delta_frame_count, 1);
    assert!(info_after.delta_bytes < 4096);
    assert_eq!(info_after.stored_messages, 1000);
    assert_eq!(info_after.fts_indexed_messages, 1000);
    assert_eq!(info_after.pending_index_messages, 0);
    assert!(info_after.index_in_sync);
    assert!(info_after.attachment_storage_bytes > 0);

    // Explicit CST breakdown
    let t_build = Instant::now();
    let (payload, dedup) = build_cst_payload_from_db(&db).unwrap();
    let build_ms = t_build.elapsed().as_millis();

    let tmp_cst = root.join("Data").join("bench_tmp.cst");
    let t_write = Instant::now();
    let _ = write_cst_file(&tmp_cst, &payload, dedup, &key, CST_MASTER_KEY_VAULT_ID).unwrap();
    let write_ms = t_write.elapsed().as_millis();

    let t_val = Instant::now();
    let _ = validate_cst_file(&tmp_cst, &key).unwrap();
    let val_ms = t_val.elapsed().as_millis();
    println!(
        "[PROFILE CST BREAKDOWN] build={build_ms}ms write(incl_readback)={write_ms}ms standalone_validate={val_ms}ms"
    );

    // Queries
    let t_gm = Instant::now();
    let msgs = db.get_messages("ALL", 1000, 0).unwrap();
    let gm_json_len = serde_json::to_vec(&msgs).unwrap().len();
    println!(
        "[PROFILE] get_messages(ALL, 1000)={}ms count={} json_bytes={gm_json_len}",
        t_gm.elapsed().as_millis(),
        msgs.len()
    );

    let t_sum = Instant::now();
    let sums = db.get_messages_summary("ALL", 1000, 0).unwrap();
    let sum_json_len = serde_json::to_vec(&sums).unwrap().len();
    println!(
        "[PROFILE] get_messages_summary(ALL, 1000)={}ms count={} json_bytes={sum_json_len}",
        t_sum.elapsed().as_millis(),
        sums.len()
    );

    let t_det = Instant::now();
    let det = db.get_message_by_id("msg_prof_0").unwrap();
    assert!(det.is_some());
    println!(
        "[PROFILE] get_message_by_id(1 msg)={}us",
        t_det.elapsed().as_micros()
    );

    let t_reopen = Instant::now();
    let _ = db.flush_cst();
    let flush_ms = t_reopen.elapsed().as_millis();
    println!("[PROFILE] explicit flush_cst={flush_ms}ms");

    let t_open = Instant::now();
    let reopened =
        MailDatabase::open_cst_store(&root, &cst_path, key, CST_MASTER_KEY_VAULT_ID).unwrap();
    println!(
        "[PROFILE] open_cst_store(cold)={}ms",
        t_open.elapsed().as_millis()
    );
    assert!(
        reopened
            .get_message_by_id("msg_prof_0")
            .unwrap()
            .unwrap()
            .is_read
    );
    assert_eq!(
        reopened.get_setting("ui_probe_key").unwrap().as_deref(),
        Some("probe_val")
    );
    drop(reopened);

    let t_inbox = Instant::now();
    let inbox_msgs = db.get_messages("uf_inbox", 200, 0).unwrap();
    println!(
        "[PROFILE] get_messages(uf_inbox, 200)={}ms count={}",
        t_inbox.elapsed().as_millis(),
        inbox_msgs.len()
    );

    let t_cnt = Instant::now();
    let _ = db.get_mailbox_counts().unwrap();
    println!(
        "[PROFILE] get_mailbox_counts={}ms",
        t_cnt.elapsed().as_millis()
    );

    let t_inv = Instant::now();
    let _ = inventory_storage(&db);
    println!(
        "[PROFILE] inventory_storage={}ms",
        t_inv.elapsed().as_millis()
    );

    drop(db);
    let _ = fs::remove_dir_all(&root);
}
