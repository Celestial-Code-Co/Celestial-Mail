use std::env::temp_dir;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use uuid::Uuid;

use celestial_mail_engine::attachments::attachment_manager::AttachmentManager;
use celestial_mail_engine::protocols::parse_mime_bytes_with_dir;
use celestial_mail_engine::storage::db::MailDatabase;
use celestial_mail_engine::storage::models::{AccountRecord, MessageRecord};
use celestial_mail_engine::synchronization::engine::SyncEngine;
use celestial_mail_engine::synchronization::performance::{
    SyncPerformanceConfig, SyncPerformanceStore, SyncSpeedMode,
};

struct CleanupGuard {
    dir: PathBuf,
}

impl Drop for CleanupGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[cfg(windows)]
mod proc_metrics {
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct FileTime {
        low: u32,
        high: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct ProcessMemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> *mut core::ffi::c_void;
        fn GetProcessTimes(
            h_process: *mut core::ffi::c_void,
            creation: *mut FileTime,
            exit: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
        fn K32GetProcessMemoryInfo(
            h_process: *mut core::ffi::c_void,
            ppsmem_counters: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
    }

    fn ft_to_us(ft: FileTime) -> u64 {
        let ticks = ((ft.high as u64) << 32) | (ft.low as u64);
        ticks / 10
    }

    pub fn cpu_time_us() -> u64 {
        unsafe {
            let mut c = FileTime::default();
            let mut e = FileTime::default();
            let mut k = FileTime::default();
            let mut u = FileTime::default();
            if GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u) != 0 {
                ft_to_us(k) + ft_to_us(u)
            } else {
                0
            }
        }
    }

    pub fn memory_bytes() -> (usize, usize) {
        unsafe {
            let mut pmc = ProcessMemoryCounters {
                cb: std::mem::size_of::<ProcessMemoryCounters>() as u32,
                ..Default::default()
            };
            if K32GetProcessMemoryInfo(GetCurrentProcess(), &mut pmc, pmc.cb) != 0 {
                (pmc.working_set_size, pmc.peak_working_set_size)
            } else {
                (0, 0)
            }
        }
    }
}

#[cfg(not(windows))]
mod proc_metrics {
    pub fn cpu_time_us() -> u64 {
        0
    }
    pub fn memory_bytes() -> (usize, usize) {
        (0, 0)
    }
}

fn create_pop3_account(db: &MailDatabase, account_id: &str, port: u16) {
    let email = format!("{}@gmail.test", account_id);
    db.insert_account(&AccountRecord {
        id: account_id.to_string(),
        email: email.clone(),
        display_name: "POP3 Bench".to_string(),
        provider_type: "genericPop3".to_string(),
        incoming_protocol: "pop3".to_string(),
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

fn build_b64_lines(raw: &[u8]) -> String {
    use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
    let encoded = B64.encode(raw);
    let mut out = String::with_capacity(encoded.len() + encoded.len() / 38 + 4);
    for chunk in encoded.as_bytes().chunks(76) {
        out.push_str(std::str::from_utf8(chunk).unwrap());
        out.push_str("\r\n");
    }
    out
}

fn build_realistic_messages(
    count: usize,
    large_att_count: usize,
    large_att_bytes: usize,
) -> Vec<String> {
    let html_template = format!(
        "<html><head><style>body{{font-family:sans-serif;}}</style></head><body>\
         <div><h1>Weekly Digest</h1>{}<p>Unsubscribe anytime &amp; enjoy &nbsp; savings.</p>\
         <img src=\"cid:logo123@test\"></div></body></html>",
        "<p>Product updates, release notes, and engineering highlights.</p>".repeat(80)
    );
    let tiny_png = [
        0x89u8, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R', 0,
        0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0, 0x90, 0x77, 0x53, 0xDE,
    ];
    let tiny_png_b64 = build_b64_lines(&tiny_png);

    let big_payload = if large_att_count > 0 {
        let mut buf = vec![0x37u8; large_att_bytes];
        buf[0..4].copy_from_slice(b"%PDF");
        build_b64_lines(&buf)
    } else {
        String::new()
    };

    let mut msgs = Vec::with_capacity(count);
    for i in 1..=count {
        if i <= large_att_count {
            msgs.push(format!(
                "From: \"Billing {i}\" <billing{i}@example.org>\r\n\
                 To: bench@gmail.test\r\n\
                 Subject: Monthly Invoice #{i}\r\n\
                 Date: Sat, 29 Nov 2026 10:00:00 +0000\r\n\
                 MIME-Version: 1.0\r\n\
                 Content-Type: multipart/mixed; boundary=\"MIX{i}\"\r\n\
                 \r\n\
                 --MIX{i}\r\n\
                 Content-Type: text/html; charset=utf-8\r\n\
                 \r\n\
                 {html_template}\r\n\
                 --MIX{i}\r\n\
                 Content-Type: image/png; name=\"logo.png\"\r\n\
                 Content-ID: <logo123@test>\r\n\
                 Content-Disposition: inline; filename=\"logo.png\"\r\n\
                 Content-Transfer-Encoding: base64\r\n\
                 \r\n\
                 {tiny_png_b64}\
                 --MIX{i}\r\n\
                 Content-Type: application/pdf; name=\"invoice_{i}.pdf\"\r\n\
                 Content-Disposition: attachment; filename=\"invoice_{i}.pdf\"\r\n\
                 Content-Transfer-Encoding: base64\r\n\
                 \r\n\
                 {big_payload}\
                 --MIX{i}--\r\n"
            ));
        } else {
            let pad = "Engineering newsletter line with metrics and charts. ".repeat(350);
            msgs.push(format!(
                "From: \"Newsletter {i}\" <news{i}@example.org>\r\n\
                 To: bench@gmail.test\r\n\
                 Subject: Digest Issue #{i}\r\n\
                 Date: Sat, 29 Nov 2026 10:00:00 +0000\r\n\
                 MIME-Version: 1.0\r\n\
                 Content-Type: multipart/related; boundary=\"REL{i}\"\r\n\
                 \r\n\
                 --REL{i}\r\n\
                 Content-Type: text/html; charset=utf-8\r\n\
                 \r\n\
                 <html><body>{html_template}<p>{pad}</p></body></html>\r\n\
                 --REL{i}\r\n\
                 Content-Type: image/png; name=\"logo_{i}.png\"\r\n\
                 Content-ID: <logo123@test>\r\n\
                 Content-Disposition: inline; filename=\"logo_{i}.png\"\r\n\
                 Content-Transfer-Encoding: base64\r\n\
                 \r\n\
                 {tiny_png_b64}\
                 --REL{i}--\r\n"
            ));
        }
    }
    msgs
}

async fn start_latency_pop3_server(
    messages: Arc<Vec<String>>,
    rtt_ms: u64,
    advertise_pipelining: bool,
    login_delay_secs: u64,
    omit_octet_hint: bool,
    reject_concurrent: bool,
    rate_limit_bytes_per_sec: u64,
) -> (u16, Arc<AtomicU32>, Arc<AtomicU32>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let max_active = Arc::new(AtomicU32::new(0));
    let active = Arc::new(AtomicU32::new(0));
    let total_conns = Arc::new(AtomicU32::new(0));

    let max_active_srv = max_active.clone();
    let active_srv = active.clone();
    let total_conns_srv = total_conns.clone();

    tokio::spawn(async move {
        let mut uidl_block = String::from("+OK\r\n");
        let mut list_block = String::from("+OK\r\n");
        for (idx, msg) in messages.iter().enumerate() {
            let n = idx + 1;
            uidl_block.push_str(&format!("{n} GmailId{n:08x}\r\n"));
            list_block.push_str(&format!("{n} {}\r\n", msg.len()));
        }
        uidl_block.push_str(".\r\n");
        list_block.push_str(".\r\n");
        let uidl_bytes = Arc::new(uidl_block.into_bytes());
        let list_bytes = Arc::new(list_block.into_bytes());

        loop {
            let Ok((socket, _)) = listener.accept().await else {
                break;
            };
            let _ = socket.set_nodelay(true);
            let msgs = messages.clone();
            let uidl_b = uidl_bytes.clone();
            let list_b = list_bytes.clone();
            let act = active_srv.clone();
            let max_act = max_active_srv.clone();
            let tot = total_conns_srv.clone();

            tokio::spawn(async move {
                let conn_idx = tot.fetch_add(1, Ordering::Relaxed) + 1;
                let cur_act = act.fetch_add(1, Ordering::SeqCst) + 1;
                let mut prev_max = max_act.load(Ordering::Relaxed);
                while cur_act > prev_max {
                    match max_act.compare_exchange_weak(
                        prev_max,
                        cur_act,
                        Ordering::Relaxed,
                        Ordering::Relaxed,
                    ) {
                        Ok(_) => break,
                        Err(x) => prev_max = x,
                    }
                }

                let (r, mut w) = socket.into_split();
                let mut reader = BufReader::new(r);
                let _ = w.write_all(b"+OK Gpop ready\r\n").await;
                let mut line = String::new();
                let mut locked_out = false;

                while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                    let cmd = line.trim().to_string();
                    let upper = cmd.to_ascii_uppercase();
                    line.clear();

                    if reject_concurrent && cur_act > 1 && conn_idx > 1 && !locked_out {
                        if upper.starts_with("USER ") || upper.starts_with("PASS ") {
                            let _ = w
                                .write_all(b"-ERR [IN-USE] Mailbox already locked\r\n")
                                .await;
                            locked_out = true;
                            continue;
                        }
                    }

                    // Simulate one network RTT per command response on a separate reader/writer delay:
                    // For pipelined commands, commands arrive back-to-back in the TCP stream;
                    // the first response waits RTT, subsequent pipelined responses flow continuously!
                    if upper == "CAPA" {
                        if rtt_ms > 0 {
                            tokio::time::sleep(Duration::from_millis(rtt_ms)).await;
                        }
                        let mut capa = String::from(
                            "+OK Capability list follows\r\nUSER\r\nRESP-CODES\r\nEXPIRE 0\r\n",
                        );
                        if login_delay_secs > 0 {
                            capa.push_str(&format!("LOGIN-DELAY {login_delay_secs}\r\n"));
                        } else {
                            capa.push_str("LOGIN-DELAY 0\r\n");
                        }
                        capa.push_str("TOP\r\nUIDL\r\n");
                        if advertise_pipelining {
                            capa.push_str("PIPELINING\r\n");
                        }
                        capa.push_str(".\r\n");
                        if w.write_all(capa.as_bytes()).await.is_err() {
                            break;
                        }
                    } else if upper.starts_with("USER ") || upper.starts_with("PASS ") {
                        if rtt_ms > 0 {
                            tokio::time::sleep(Duration::from_millis(rtt_ms)).await;
                        }
                        if w.write_all(b"+OK\r\n").await.is_err() {
                            break;
                        }
                    } else if upper == "UIDL" {
                        if rtt_ms > 0 && (!advertise_pipelining || reader.buffer().is_empty()) {
                            tokio::time::sleep(Duration::from_millis(rtt_ms)).await;
                        }
                        if w.write_all(&uidl_b).await.is_err() {
                            break;
                        }
                    } else if upper == "LIST" {
                        if rtt_ms > 0 && (!advertise_pipelining || reader.buffer().is_empty()) {
                            tokio::time::sleep(Duration::from_millis(rtt_ms)).await;
                        }
                        if w.write_all(&list_b).await.is_err() {
                            break;
                        }
                    } else if upper.starts_with("RETR ") {
                        let msg_num: usize = cmd
                            .split_whitespace()
                            .nth(1)
                            .and_then(|s| s.parse().ok())
                            .unwrap_or(1);
                        let Some(body) = msgs.get(msg_num.saturating_sub(1)) else {
                            let _ = w.write_all(b"-ERR No such message\r\n").await;
                            continue;
                        };
                        // Realistic TCP/POP3 RTT: wait only when server had to wait for command;
                        // when pipelined commands are already sitting in BufReader, stream back-to-back!
                        let had_queued_cmd = advertise_pipelining && !reader.buffer().is_empty();
                        if rtt_ms > 0 && !had_queued_cmd {
                            tokio::time::sleep(Duration::from_millis(rtt_ms)).await;
                        }
                        let header = if omit_octet_hint {
                            "+OK message follows\r\n".to_string()
                        } else {
                            format!("+OK {} octets\r\n", body.len())
                        };
                        if w.write_all(header.as_bytes()).await.is_err() {
                            break;
                        }
                        if rate_limit_bytes_per_sec > 0 {
                            let chunk_sz = 64 * 1024usize;
                            for chunk in body.as_bytes().chunks(chunk_sz) {
                                if w.write_all(chunk).await.is_err() {
                                    break;
                                }
                                let sleep_us =
                                    (chunk.len() as u64 * 1_000_000) / rate_limit_bytes_per_sec;
                                if sleep_us > 500 {
                                    tokio::time::sleep(Duration::from_micros(sleep_us)).await;
                                }
                            }
                        } else if w.write_all(body.as_bytes()).await.is_err() {
                            break;
                        }
                        if w.write_all(b".\r\n").await.is_err() {
                            break;
                        }
                    } else if upper == "QUIT" {
                        let _ = w.write_all(b"+OK Bye\r\n").await;
                        break;
                    } else {
                        let _ = w.write_all(b"-ERR Unknown\r\n").await;
                    }
                }
                act.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });

    (port, total_conns, max_active)
}

#[tokio::test]
#[ignore]
async fn benchmark_pop3_high_latency_and_local_breakdown() {
    println!("=== POP3 High-Throughput Benchmark ===");

    // Scenario A: Gmail-like 183 ms RTT, PIPELINING advertised, LOGIN-DELAY 300, no octet hint, 88 Mbps cap
    let msgs_a = Arc::new(build_realistic_messages(40, 2, 1024 * 1024));
    let raw_total_a: u64 = msgs_a.iter().map(|m| m.len() as u64).sum();
    let (port_a, conns_a, max_act_a) = start_latency_pop3_server(
        msgs_a,
        183,
        true,
        300,
        true,
        true,
        11 * 1024 * 1024, // ~88 Mbps
    )
    .await;

    let dir_a = temp_dir().join(format!("celestial_bench_a_{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir_a).unwrap();
    let _ga = CleanupGuard { dir: dir_a.clone() };
    let db_a = Arc::new(MailDatabase::new(dir_a.join("mail.db")).unwrap());
    let mut cfg = SyncPerformanceConfig::for_mode(SyncSpeedMode::Maximum);
    cfg.fetch_attachments_inline = true;
    SyncPerformanceStore::save_global(&db_a, cfg).unwrap();
    create_pop3_account(&db_a, "acc_a", port_a);
    let engine_a = Arc::new(SyncEngine::new(db_a.clone()));

    let peak_bps = Arc::new(std::sync::Mutex::new(0.0f64));
    let peak_req_ms = Arc::new(std::sync::Mutex::new(0u64));
    let done = Arc::new(AtomicBool::new(false));
    let eng_poller = engine_a.clone();
    let peak_bps_p = peak_bps.clone();
    let peak_req_p = peak_req_ms.clone();
    let done_p = done.clone();
    let poller = tokio::spawn(async move {
        while !done_p.load(Ordering::Relaxed) {
            let s = eng_poller.progress_snapshot();
            {
                let mut g = peak_bps_p.lock().unwrap();
                if s.current_bytes_per_sec > *g {
                    *g = s.current_bytes_per_sec;
                }
            }
            {
                let mut g = peak_req_p.lock().unwrap();
                if s.network_request_duration_ms > *g {
                    *g = s.network_request_duration_ms;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    });

    let cpu_before = proc_metrics::cpu_time_us();
    let (rss_before, _) = proc_metrics::memory_bytes();
    let t0 = Instant::now();
    let res_a = engine_a
        .sync_account_with_secret("acc_a", Some("secret".to_string()))
        .await
        .unwrap();
    let wall_a = t0.elapsed();
    let cpu_a_ms = proc_metrics::cpu_time_us().saturating_sub(cpu_before) / 1000;
    let (rss_after, rss_peak) = proc_metrics::memory_bytes();
    done.store(true, Ordering::Relaxed);
    let _ = poller.await;
    assert_eq!(res_a.status, "up_to_date", "msg={}", res_a.message);
    assert_eq!(res_a.messages_retrieved, 40);

    let peak_a = *peak_bps.lock().unwrap();
    let max_req_a = *peak_req_ms.lock().unwrap();
    let msg_per_sec_a = 40.0 / wall_a.as_secs_f64();
    println!(
        "[SCENARIO A: Gmail-like 183ms RTT + PIPELINING + LOGIN-DELAY 300] msgs=40 raw={:.2} MB wall={:.2}s avg={:.1} KB/s ({:.2} Mbps) peak={:.1} KB/s msg/s={:.2} max_req={}ms conns={} max_concurrent={} cpu={}ms rss_before={:.1}MB rss_after={:.1}MB rss_peak={:.1}MB",
        raw_total_a as f64 / 1_048_576.0,
        wall_a.as_secs_f64(),
        res_a.average_bytes_per_sec / 1024.0,
        (res_a.average_bytes_per_sec * 8.0) / 1_000_000.0,
        peak_a / 1024.0,
        msg_per_sec_a,
        max_req_a,
        conns_a.load(Ordering::Relaxed),
        max_act_a.load(Ordering::Relaxed),
        cpu_a_ms,
        rss_before as f64 / 1_048_576.0,
        rss_after as f64 / 1_048_576.0,
        rss_peak as f64 / 1_048_576.0,
    );

    // Scenario B: Attachment + MIME parse + SQLite write breakdown (100 msgs, 20 x 512 KB PDFs + inline PNG CIDs)
    let msgs_b = build_realistic_messages(100, 20, 512 * 1024);
    let dir_b = temp_dir().join(format!("celestial_bench_b_{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir_b).unwrap();
    let _gb = CleanupGuard { dir: dir_b.clone() };
    let db_b = MailDatabase::new(dir_b.join("mail.db")).unwrap();
    db_b.insert_account(&AccountRecord {
        id: "acc_b".to_string(),
        email: "b@example.org".to_string(),
        display_name: "B".to_string(),
        provider_type: "genericPop3".to_string(),
        incoming_protocol: "pop3".to_string(),
        auth_mode: "password".to_string(),
        imap_host: "127.0.0.1".to_string(),
        imap_port: 110,
        imap_ssl: false,
        smtp_host: "127.0.0.1".to_string(),
        smtp_port: 25,
        smtp_ssl: false,
        is_active: true,
        created_at: 1_700_000_000_000,
        incoming_username: Some("b@example.org".to_string()),
        incoming_security: "none_local_only".to_string(),
        smtp_username: Some("b@example.org".to_string()),
        smtp_security: "none_local_only".to_string(),
        smtp_auth_mode: "password".to_string(),
        leave_on_server: true,
        oauth_config_json: None,
    })
    .unwrap();
    let inbox_b = db_b
        .ensure_account_folder("acc_b", "inbox", "Inbox", "INBOX")
        .unwrap();

    let t_parse = Instant::now();
    let mut records = Vec::with_capacity(100);
    let mut cids = Vec::new();
    for (i, raw) in msgs_b.iter().enumerate() {
        let mid = format!("pop_acc_b_u{i}");
        let p = parse_mime_bytes_with_dir(raw.as_bytes(), &mid, Some(&dir_b));
        cids.extend(p.cid_attachments);
        records.push(MessageRecord {
            id: mid,
            account_id: "acc_b".to_string(),
            folder_id: inbox_b.clone(),
            server_uid: (i + 1) as u32,
            server_uidl: Some(format!("u{i}")),
            sender_name: p.sender_name,
            sender_address: p.sender_address,
            to_recipients: p.to_recipients,
            cc_recipients: p.cc_recipients,
            bcc_recipients: p.bcc_recipients,
            subject: p.subject,
            snippet: p.snippet,
            body_text: p.body_text,
            body_html: p.body_html,
            timestamp: p.date_millis.unwrap_or(1_700_000_000_000),
            is_read: false,
            is_starred: false,
            is_important: false,
            is_draft: false,
            has_attachments: !p.attachments.is_empty(),
            size_bytes: raw.len() as u64,
            attachments: p.attachments,
            tag_ids: Vec::new(),
        });
    }
    let parse_att_ms = t_parse.elapsed().as_millis();

    let t_db = Instant::now();
    db_b.save_messages_batch(&records).unwrap();
    let db_ms = t_db.elapsed().as_millis();

    let att_sample = vec![0x42u8; 2 * 1024 * 1024];
    let t_att = Instant::now();
    let _ =
        AttachmentManager::save_attachment(&dir_b, "bench_msg", "att_1", "sample.bin", &att_sample)
            .unwrap();
    let single_att_2mb_ms = t_att.elapsed().as_millis();

    let t_att_fast = Instant::now();
    let _ = AttachmentManager::save_attachment_fast(
        &dir_b,
        "bench_msg",
        "att_2",
        "sample_fast.bin",
        &att_sample,
    )
    .unwrap();
    let single_att_fast_2mb_ms = t_att_fast.elapsed().as_millis();

    println!(
        "[SCENARIO B: Parse+Att+DB Breakdown] parse_and_save_atts(100 msgs + 20x512KB + 100 CIDs)={}ms db_save_batch(100)={}ms single_save_attachment_2MB={}ms single_save_attachment_fast_2MB={}ms",
        parse_att_ms, db_ms, single_att_2mb_ms, single_att_fast_2mb_ms
    );

    // Scenario C: Non-pipelining stateless POP3 server (100ms RTT, CAPA without PIPELINING & LOGIN-DELAY 0)
    let msgs_c = Arc::new(build_realistic_messages(32, 0, 0));
    let raw_total_c: u64 = msgs_c.iter().map(|m| m.len() as u64).sum();
    let (port_c, conns_c, max_act_c) =
        start_latency_pop3_server(msgs_c, 100, false, 0, true, false, 11 * 1024 * 1024).await;

    let dir_c = temp_dir().join(format!("celestial_bench_c_{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir_c).unwrap();
    let _gc = CleanupGuard { dir: dir_c.clone() };
    let db_c = Arc::new(MailDatabase::new(dir_c.join("mail.db")).unwrap());
    let cfg_c = SyncPerformanceConfig::for_mode(SyncSpeedMode::Maximum);
    SyncPerformanceStore::save_global(&db_c, cfg_c).unwrap();
    create_pop3_account(&db_c, "acc_c", port_c);
    let engine_c = SyncEngine::new(db_c.clone());

    let t_c = Instant::now();
    let res_c = engine_c
        .sync_account_with_secret("acc_c", Some("secret".to_string()))
        .await
        .unwrap();
    let wall_c = t_c.elapsed();
    assert_eq!(res_c.status, "up_to_date");
    assert_eq!(res_c.messages_retrieved, 32);
    println!(
        "[SCENARIO C: Non-pipelining 100ms RTT + LOGIN-DELAY 0] msgs=32 raw={:.2} MB wall={:.2}s avg={:.1} KB/s msg/s={:.2} conns={} max_concurrent={}",
        raw_total_c as f64 / 1_048_576.0,
        wall_c.as_secs_f64(),
        res_c.average_bytes_per_sec / 1024.0,
        32.0 / wall_c.as_secs_f64(),
        conns_c.load(Ordering::Relaxed),
        max_act_c.load(Ordering::Relaxed),
    );
}

#[tokio::test]
async fn test_pop3_pipelining_dot_unstuffing_and_temp_err_alignment() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let failed_once = Arc::new(AtomicBool::new(false));
    let conn_count = Arc::new(AtomicU32::new(0));
    let failed_once_srv = failed_once.clone();
    let conn_count_srv = conn_count.clone();

    tokio::spawn(async move {
        let Ok((socket, _)) = listener.accept().await else {
            return;
        };
        conn_count_srv.fetch_add(1, Ordering::Relaxed);
        let (r, mut w) = socket.into_split();
        let mut reader = BufReader::new(r);
        let _ = w.write_all(b"+OK Pipe Test Ready\r\n").await;
        let mut line = String::new();
        while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
            let cmd = line.trim().to_string();
            let upper = cmd.to_ascii_uppercase();
            line.clear();
            if upper.starts_with("USER ") || upper.starts_with("PASS ") {
                let _ = w.write_all(b"+OK\r\n").await;
            } else if upper == "CAPA" {
                let _ = w
                    .write_all(b"+OK\r\nUSER\r\nUIDL\r\nPIPELINING\r\nLOGIN-DELAY 300\r\n.\r\n")
                    .await;
            } else if upper == "UIDL" {
                let mut out = String::from("+OK\r\n");
                for i in 1..=12 {
                    out.push_str(&format!("{i} pipe-u-{i:03}\r\n"));
                }
                out.push_str(".\r\n");
                let _ = w.write_all(out.as_bytes()).await;
            } else if upper == "LIST" {
                let mut out = String::from("+OK\r\n");
                for i in 1..=12 {
                    out.push_str(&format!("{i} 180\r\n"));
                }
                out.push_str(".\r\n");
                let _ = w.write_all(out.as_bytes()).await;
            } else if upper.starts_with("RETR ") {
                let n: u32 = cmd
                    .split_whitespace()
                    .nth(1)
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(1);
                if n == 3 && !failed_once_srv.swap(true, Ordering::SeqCst) {
                    let _ = w
                        .write_all(b"-ERR [SYS/TEMP] Temporary backend issue\r\n")
                        .await;
                    continue;
                }
                let body = format!(
                    "From: pipe@example.org\r\n\
                     To: bench@gmail.test\r\n\
                     Subject: Pipe Msg {n}\r\n\
                     Date: Sat, 29 Nov 2026 10:00:00 +0000\r\n\
                     \r\n\
                     Line one\r\n..dotted line {n}\r\n.\r\n"
                );
                let _ = w.write_all(b"+OK message follows\r\n").await;
                if n == 5 {
                    // Split terminator across writes to test LineState boundary handling.
                    let (a, b) = body.split_at(body.len() - 2);
                    let _ = w.write_all(a.as_bytes()).await;
                    let _ = w.flush().await;
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    let _ = w.write_all(b.as_bytes()).await;
                } else {
                    let _ = w.write_all(body.as_bytes()).await;
                }
            } else if upper == "QUIT" {
                let _ = w.write_all(b"+OK Bye\r\n").await;
                break;
            } else {
                let _ = w.write_all(b"-ERR Unknown\r\n").await;
            }
        }
    });

    let dir = temp_dir().join(format!("celestial_pipe_ok_{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    let _g = CleanupGuard { dir: dir.clone() };
    let db = Arc::new(MailDatabase::new(dir.join("mail.db")).unwrap());
    create_pop3_account(&db, "acc_pipe", port);
    let engine = SyncEngine::new(db.clone());
    let res = engine
        .sync_account_with_secret("acc_pipe", Some("secret".to_string()))
        .await
        .unwrap();
    assert_eq!(res.status, "up_to_date", "msg={}", res.message);
    assert_eq!(res.messages_retrieved, 12);
    assert_eq!(conn_count.load(Ordering::Relaxed), 1);

    let msgs = db.get_messages("ALL", 50, 0).unwrap();
    assert_eq!(msgs.len(), 12);
    let m3 = msgs.iter().find(|m| m.subject == "Pipe Msg 3").unwrap();
    assert!(
        m3.body_text.contains(".dotted line 3"),
        "body={}",
        m3.body_text
    );
    assert!(
        !m3.body_text.contains("..dotted line 3"),
        "body={}",
        m3.body_text
    );
    let m5 = msgs.iter().find(|m| m.subject == "Pipe Msg 5").unwrap();
    assert!(
        m5.body_text.contains(".dotted line 5"),
        "body={}",
        m5.body_text
    );
}

#[tokio::test]
async fn test_pop3_pipelined_disconnect_recovery_no_duplicates() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let dropped_once = Arc::new(AtomicBool::new(false));
    let dropped_srv = dropped_once.clone();

    tokio::spawn(async move {
        for _ in 0..4 {
            let Ok((socket, _)) = listener.accept().await else {
                break;
            };
            let drop_flag = dropped_srv.clone();
            tokio::spawn(async move {
                let (r, mut w) = socket.into_split();
                let mut reader = BufReader::new(r);
                let _ = w.write_all(b"+OK Drop Pipe Ready\r\n").await;
                let mut line = String::new();
                while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                    let cmd = line.trim().to_string();
                    let upper = cmd.to_ascii_uppercase();
                    line.clear();
                    if upper.starts_with("USER ") || upper.starts_with("PASS ") {
                        let _ = w.write_all(b"+OK\r\n").await;
                    } else if upper == "CAPA" {
                        let _ = w
                            .write_all(
                                b"+OK\r\nUSER\r\nUIDL\r\nPIPELINING\r\nLOGIN-DELAY 300\r\n.\r\n",
                            )
                            .await;
                    } else if upper == "UIDL" {
                        let mut out = String::from("+OK\r\n");
                        for i in 1..=20 {
                            out.push_str(&format!("{i} pdrop-{i:03}\r\n"));
                        }
                        out.push_str(".\r\n");
                        let _ = w.write_all(out.as_bytes()).await;
                    } else if upper == "LIST" {
                        let mut out = String::from("+OK\r\n");
                        for i in 1..=20 {
                            out.push_str(&format!("{i} 140\r\n"));
                        }
                        out.push_str(".\r\n");
                        let _ = w.write_all(out.as_bytes()).await;
                    } else if upper.starts_with("RETR ") {
                        let n: u32 = cmd
                            .split_whitespace()
                            .nth(1)
                            .and_then(|s| s.parse().ok())
                            .unwrap_or(1);
                        if n == 7 && !drop_flag.swap(true, Ordering::SeqCst) {
                            // Truncated body without ".\r\n" terminator!
                            let _ = w
                                .write_all(
                                    b"+OK message follows\r\nSubject: Partial\r\n\r\nTruncated",
                                )
                                .await;
                            let _ = w.shutdown().await;
                            break;
                        }
                        let resp = format!(
                            "+OK message follows\r\nFrom: s@example.org\r\nSubject: PDrop {n}\r\n\r\nComplete body {n}\r\n.\r\n"
                        );
                        if w.write_all(resp.as_bytes()).await.is_err() {
                            break;
                        }
                    } else if upper == "QUIT" {
                        let _ = w.write_all(b"+OK Bye\r\n").await;
                        break;
                    }
                }
            });
        }
    });

    let dir = temp_dir().join(format!("celestial_pipe_drop_{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    let _g = CleanupGuard { dir: dir.clone() };
    let db = Arc::new(MailDatabase::new(dir.join("mail.db")).unwrap());
    create_pop3_account(&db, "acc_pdrop", port);
    let engine = SyncEngine::new(db.clone());
    let res = engine
        .sync_account_with_secret("acc_pdrop", Some("secret".to_string()))
        .await
        .unwrap();
    assert_eq!(res.status, "up_to_date", "msg={}", res.message);
    assert_eq!(res.messages_retrieved, 20);
    let stored = db.get_messages("ALL", 50, 0).unwrap();
    assert_eq!(stored.len(), 20);
    assert!(stored
        .iter()
        .any(|m| m.subject == "PDrop 7" && m.body_text.contains("Complete body 7")));
}

#[tokio::test]
async fn test_pop3_parallel_connections_and_in_use_fallback() {
    // 1. Parallel allowed (CAPA without PIPELINING & LOGIN-DELAY 0)
    let msgs = Arc::new(build_realistic_messages(24, 0, 0));
    let (port_ok, _, max_act_ok) =
        start_latency_pop3_server(msgs.clone(), 15, false, 0, true, false, 0).await;
    let dir_ok = temp_dir().join(format!("celestial_par_ok_{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir_ok).unwrap();
    let _g1 = CleanupGuard {
        dir: dir_ok.clone(),
    };
    let db_ok = Arc::new(MailDatabase::new(dir_ok.join("mail.db")).unwrap());
    SyncPerformanceStore::save_global(
        &db_ok,
        SyncPerformanceConfig::for_mode(SyncSpeedMode::Maximum),
    )
    .unwrap();
    create_pop3_account(&db_ok, "acc_par_ok", port_ok);
    let res_ok = SyncEngine::new(db_ok.clone())
        .sync_account_with_secret("acc_par_ok", Some("secret".to_string()))
        .await
        .unwrap();
    assert_eq!(res_ok.status, "up_to_date");
    assert_eq!(res_ok.messages_retrieved, 24);
    assert!(
        max_act_ok.load(Ordering::Relaxed) >= 2,
        "Expected parallel connections"
    );

    // 2. Concurrent login rejected with -ERR [IN-USE] -> graceful fallback to single connection
    let (port_lock, _, _) = start_latency_pop3_server(msgs, 5, false, 0, true, true, 0).await;
    let dir_lock = temp_dir().join(format!("celestial_par_lock_{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir_lock).unwrap();
    let _g2 = CleanupGuard {
        dir: dir_lock.clone(),
    };
    let db_lock = Arc::new(MailDatabase::new(dir_lock.join("mail.db")).unwrap());
    SyncPerformanceStore::save_global(
        &db_lock,
        SyncPerformanceConfig::for_mode(SyncSpeedMode::Maximum),
    )
    .unwrap();
    create_pop3_account(&db_lock, "acc_par_lock", port_lock);
    let res_lock = SyncEngine::new(db_lock.clone())
        .sync_account_with_secret("acc_par_lock", Some("secret".to_string()))
        .await
        .unwrap();
    assert_eq!(res_lock.status, "up_to_date", "msg={}", res_lock.message);
    assert_eq!(res_lock.messages_retrieved, 24);
    assert_eq!(db_lock.get_messages("ALL", 50, 0).unwrap().len(), 24);
}

#[test]
fn test_html_to_plain_text_and_zero_copy_metadata_parse() {
    let html = "<html><head><style>body{color:red;}</style><script>alert('x');</script></head>\
                <body><p>Hello &amp; welcome — café 🚀</p><br><div>Line &lt;2&gt; &quot;ok&quot; &#39;hi&#39;&nbsp;!</div></body></html>";
    let plain = celestial_mail_engine::protocols::html_to_plain_text(html);
    assert!(plain.contains("Hello & welcome — café 🚀"), "plain={plain}");
    assert!(plain.contains("Line <2> \"ok\" 'hi' !"), "plain={plain}");
    assert!(!plain.contains("color:red"), "plain={plain}");
    assert!(!plain.contains("alert"), "plain={plain}");

    let raw = build_realistic_messages(1, 1, 4096).pop().unwrap();
    let parsed = celestial_mail_engine::protocols::parse_mime_bytes_with_options(
        raw.as_bytes(),
        "msg_meta_only",
        None,
        false,
    );
    assert!(parsed.attachment_payloads.is_empty());
    assert_eq!(parsed.attachments.len(), 2);
    assert_eq!(parsed.cid_attachments.len(), 1);
    assert!(parsed
        .attachments
        .iter()
        .any(|a| a.filename == "invoice_1.pdf" && a.size_bytes == 4096));
}
