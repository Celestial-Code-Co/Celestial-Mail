//! Integration tests covering POP3/IMAP/SMTP authentication, app passwords,
//! separate incoming/outgoing usernames, configuration validation, secret
//! redaction, TLS failure classification, multi-account simultaneous sync,
//! cancellation isolation, and retry after authentication failure.
//!
//! All protocol tests run against real controlled loopback TCP servers
//! (`127.0.0.1:0`). They do not claim verification against live external
//! mail providers (Gmail/Outlook/etc.).

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use celestial_mail_engine::account_engine::account_config::{
    AccountConfig, AuthMethod, IncomingProtocol, IncomingServerConfig, OutgoingServerConfig,
    SocketSecurity,
};
use celestial_mail_engine::account_engine::authentication::{
    normalize_secret_for_auth, resolve_protocol_credential,
};
use celestial_mail_engine::account_engine::connection_validator::ConnectionValidator;
use celestial_mail_engine::account_engine::server_discovery::{
    DiscoveryTransport, ServerDiscovery, SrvRecord,
};
use celestial_mail_engine::security::redact_secret_and_sensitive_text;
use celestial_mail_engine::storage::db::MailDatabase;
use celestial_mail_engine::storage::models::AccountRecord;
use celestial_mail_engine::synchronization::engine::SyncEngine;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use uuid::Uuid;

fn make_db_account(id: &str, email: &str, proto: &str, port: u16, smtp_port: u16) -> AccountRecord {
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
        auth_mode: "app_password".to_string(),
        imap_host: "127.0.0.1".to_string(),
        imap_port: port,
        imap_ssl: false,
        smtp_host: "127.0.0.1".to_string(),
        smtp_port,
        smtp_ssl: false,
        is_active: true,
        created_at: 1_700_000_000_000,
        incoming_username: Some(email.to_string()),
        incoming_security: "none".to_string(),
        smtp_username: Some(email.to_string()),
        smtp_security: "none".to_string(),
        smtp_auth_mode: "app_password".to_string(),
        leave_on_server: true,
        oauth_config_json: None,
    }
}

async fn spawn_pop3_server(
    expected_user: &'static str,
    expected_pass: &'static str,
    delay_ms: u64,
    fail_once_flag: Option<Arc<AtomicBool>>,
) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let flag = fail_once_flag.clone();
            tokio::spawn(async move {
                let (r, mut w) = socket.into_split();
                let mut reader = BufReader::new(r);
                let _ = w.write_all(b"+OK Controlled POP3 ready\r\n").await;
                let mut line = String::new();
                let mut authed_user = String::new();
                while let Ok(n) = reader.read_line(&mut line).await {
                    if n == 0 {
                        break;
                    }
                    let trimmed = line.trim_end_matches(&['\r', '\n'][..]).to_string();
                    line.clear();
                    let upper = trimmed.to_ascii_uppercase();
                    if upper.starts_with("USER ") {
                        let u = trimmed[5..].trim().to_string();
                        if u == expected_user {
                            authed_user = u;
                            let _ = w.write_all(b"+OK user accepted\r\n").await;
                        } else {
                            let _ = w.write_all(b"-ERR unknown username\r\n").await;
                        }
                    } else if upper.starts_with("PASS ") {
                        let p = &trimmed[5..];
                        let force_fail = flag
                            .as_ref()
                            .is_some_and(|f| f.swap(false, Ordering::SeqCst));
                        if !force_fail && authed_user == expected_user && p == expected_pass {
                            if delay_ms > 0 {
                                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                            }
                            let _ = w.write_all(b"+OK logged in\r\n").await;
                        } else {
                            let resp = format!(
                                "-ERR [AUTH] Username and password not accepted (echo={p})\r\n"
                            );
                            let _ = w.write_all(resp.as_bytes()).await;
                        }
                    } else if upper == "STAT" {
                        let _ = w.write_all(b"+OK 0 0\r\n").await;
                    } else if upper == "UIDL" || upper == "LIST" {
                        let _ = w.write_all(b"+OK\r\n.\r\n").await;
                    } else if upper == "QUIT" {
                        let _ = w.write_all(b"+OK bye\r\n").await;
                        break;
                    } else {
                        let _ = w.write_all(b"-ERR unsupported\r\n").await;
                    }
                }
            });
        }
    });
    port
}

async fn spawn_imap_server(expected_user: &'static str, expected_pass: &'static str) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let (r, mut w) = socket.into_split();
                let mut reader = BufReader::new(r);
                let _ = w.write_all(b"* OK Controlled IMAP ready\r\n").await;
                let mut line = String::new();
                while let Ok(n) = reader.read_line(&mut line).await {
                    if n == 0 {
                        break;
                    }
                    let trimmed = line.trim_end_matches(&['\r', '\n'][..]).to_string();
                    line.clear();
                    let mut parts = trimmed.splitn(3, ' ');
                    let tag = parts.next().unwrap_or("");
                    let cmd = parts.next().unwrap_or("").to_ascii_uppercase();
                    let args = parts.next().unwrap_or("");
                    match cmd.as_str() {
                        "CAPABILITY" => {
                            let _ = w
                                .write_all(
                                    format!("* CAPABILITY IMAP4rev1 AUTH=PLAIN\r\n{tag} OK\r\n")
                                        .as_bytes(),
                                )
                                .await;
                        }
                        "LOGIN" => {
                            let expected = format!("\"{expected_user}\" \"{expected_pass}\"");
                            let expected_plain = format!("{expected_user} {expected_pass}");
                            if args == expected || args == expected_plain {
                                let _ = w
                                    .write_all(format!("{tag} OK LOGIN completed\r\n").as_bytes())
                                    .await;
                            } else {
                                let _ = w
                                    .write_all(
                                        format!(
                                            "{tag} NO [AUTHENTICATIONFAILED] Invalid credentials\r\n"
                                        )
                                        .as_bytes(),
                                    )
                                    .await;
                            }
                        }
                        "LOGOUT" => {
                            let _ = w
                                .write_all(format!("* BYE\r\n{tag} OK Logout\r\n").as_bytes())
                                .await;
                            break;
                        }
                        _ => {
                            let _ = w
                                .write_all(format!("{tag} OK ignored\r\n").as_bytes())
                                .await;
                        }
                    }
                }
            });
        }
    });
    port
}

async fn spawn_smtp_server(expected_user: &'static str, expected_pass: &'static str) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let expected_plain = BASE64.encode(format!("\0{expected_user}\0{expected_pass}").as_bytes());
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let expected_plain = expected_plain.clone();
            tokio::spawn(async move {
                let (r, mut w) = socket.into_split();
                let mut reader = BufReader::new(r);
                let _ = w
                    .write_all(b"220 controlled.smtp.test ESMTP ready\r\n")
                    .await;
                let mut line = String::new();
                while let Ok(n) = reader.read_line(&mut line).await {
                    if n == 0 {
                        break;
                    }
                    let trimmed = line.trim_end_matches(&['\r', '\n'][..]).to_string();
                    line.clear();
                    let upper = trimmed.to_ascii_uppercase();
                    if upper.starts_with("EHLO ") || upper.starts_with("HELO ") {
                        let _ = w
                            .write_all(
                                b"250-controlled.smtp.test\r\n250-AUTH PLAIN LOGIN\r\n250 OK\r\n",
                            )
                            .await;
                    } else if upper.starts_with("AUTH PLAIN ") {
                        let token = trimmed[11..].trim();
                        if token == expected_plain {
                            let _ = w
                                .write_all(b"235 2.7.0 Authentication successful\r\n")
                                .await;
                        } else {
                            let _ = w
                                .write_all(b"535 5.7.8 Username and Password not accepted\r\n")
                                .await;
                        }
                    } else if upper == "AUTH LOGIN" {
                        let _ = w.write_all(b"334 VXNlcm5hbWU6\r\n").await;
                        let mut u = String::new();
                        let _ = reader.read_line(&mut u).await;
                        let _ = w.write_all(b"334 UGFzc3dvcmQ6\r\n").await;
                        let mut p = String::new();
                        let _ = reader.read_line(&mut p).await;
                        let u_dec = BASE64
                            .decode(u.trim())
                            .ok()
                            .and_then(|b| String::from_utf8(b).ok())
                            .unwrap_or_default();
                        let p_dec = BASE64
                            .decode(p.trim())
                            .ok()
                            .and_then(|b| String::from_utf8(b).ok())
                            .unwrap_or_default();
                        if u_dec == expected_user && p_dec == expected_pass {
                            let _ = w
                                .write_all(b"235 2.7.0 Authentication successful\r\n")
                                .await;
                        } else {
                            let _ = w
                                .write_all(b"535 5.7.8 Username and Password not accepted\r\n")
                                .await;
                        }
                    } else if upper == "QUIT" {
                        let _ = w.write_all(b"221 Bye\r\n").await;
                        break;
                    } else {
                        let _ = w.write_all(b"250 OK\r\n").await;
                    }
                }
            });
        }
    });
    port
}

#[test]
fn app_password_normalization_strips_spaces_only_for_app_password() {
    use celestial_mail_engine::account_engine::authentication::describe_credential_metadata;
    assert_eq!(
        normalize_secret_for_auth(AuthMethod::AppPassword, "abcd efgh ijkl mnop").unwrap(),
        "abcdefghijklmnop"
    );
    // Invisible Unicode spacing/format chars copied from portals (NBSP, ZWSP, BOM)
    assert_eq!(
        normalize_secret_for_auth(
            AuthMethod::AppPassword,
            "\u{FEFF}abcd\u{00A0}efgh\u{200B}ijkl\u{202F}mnop"
        )
        .unwrap(),
        "abcdefghijklmnop"
    );
    // Printable symbols are never stripped
    assert_eq!(
        normalize_secret_for_auth(AuthMethod::AppPassword, "ab!d ef#h ij$l mn@p").unwrap(),
        "ab!def#hij$lmn@p"
    );
    assert_eq!(
        normalize_secret_for_auth(AuthMethod::PasswordCleartext, "pass with spaces").unwrap(),
        "pass with spaces"
    );
    assert!(normalize_secret_for_auth(AuthMethod::PasswordCleartext, "bad\r\npass").is_err());
    assert!(normalize_secret_for_auth(AuthMethod::AppPassword, "   \u{00A0}\u{200B}").is_err());

    let meta_ok = describe_credential_metadata(
        AuthMethod::AppPassword,
        "abcd\u{00A0}efgh ijkl mnop",
        "abcdefghijklmnop",
        true,
    );
    assert!(meta_ok.contains("16 chars"));
    assert!(meta_ok.contains("3 spacing/format"));
    assert!(!meta_ok.contains("abcd"));

    let meta_warn = describe_credential_metadata(
        AuthMethod::AppPassword,
        "MyNormalPass!99",
        "MyNormalPass!99",
        true,
    );
    assert!(meta_warn.contains("16 lowercase letters"));
    assert!(!meta_warn.contains("MyNormalPass"));
}

#[test]
fn configuration_validator_and_account_association_checks() {
    let valid = AccountConfig {
        id: "acc_1".to_string(),
        email: "alice@example.test".to_string(),
        display_name: "Alice".to_string(),
        provider_name: "Example".to_string(),
        incoming: IncomingServerConfig {
            protocol: IncomingProtocol::Pop3,
            hostname: "pop.example.test".to_string(),
            port: 995,
            security: SocketSecurity::SslTls,
            auth_method: AuthMethod::AppPassword,
            username: "alice.in".to_string(),
            leave_on_server: true,
        },
        outgoing: OutgoingServerConfig {
            hostname: "smtp.example.test".to_string(),
            port: 465,
            security: SocketSecurity::SslTls,
            auth_method: AuthMethod::AppPassword,
            username: "alice.smtp".to_string(),
        },
        oauth2: None,
        is_active: true,
        created_at: 0,
    };
    assert!(valid
        .validate_account_association("acc_1", "alice@example.test")
        .is_ok());
    assert!(valid
        .validate_account_association("acc_other", "alice@example.test")
        .is_err());
    assert!(valid
        .validate_account_association("acc_1", "other@example.test")
        .is_err());

    let mut bad_host = valid.clone();
    bad_host.incoming.hostname = "https://pop.example.test".to_string();
    assert!(bad_host.validate().is_err());

    let mut bad_user = valid.clone();
    bad_user.outgoing.username = "alice\r\nsmtp".to_string();
    assert!(bad_user.validate().is_err());

    let mut remote_plain = valid;
    remote_plain.incoming.security = SocketSecurity::NoneLocalOnly;
    assert!(remote_plain.validate().is_err());
}

#[test]
fn gmail_discovery_defaults_to_app_password_and_structured_error_advice() {
    struct StubTransport;
    impl DiscoveryTransport for StubTransport {
        async fn fetch_text(&self, _url: &str) -> Result<Option<String>, String> {
            Ok(None)
        }
        async fn lookup_mx(&self, _domain: &str) -> Result<Vec<String>, String> {
            Ok(vec![])
        }
        async fn lookup_srv(&self, _srv: &str) -> Result<Vec<SrvRecord>, String> {
            Ok(vec![])
        }
        async fn probe_banner(
            &self,
            _host: &str,
            _port: u16,
            _sec: SocketSecurity,
            _prefix: &str,
        ) -> bool {
            false
        }
    }

    let rt = tokio::runtime::Runtime::new().unwrap();
    let report = rt.block_on(ServerDiscovery::discover_with_transport(
        "user@gmail.com",
        IncomingProtocol::Pop3,
        &StubTransport,
    ));
    assert!(report.found);
    assert_eq!(
        report.recommended_incoming.as_ref().unwrap().auth_method,
        AuthMethod::AppPassword
    );
    assert_eq!(
        report.recommended_outgoing.as_ref().unwrap().auth_method,
        AuthMethod::AppPassword
    );

    let pop_advice = ConnectionValidator::describe_error(
        "POP3 password rejected for user@gmail.com: -ERR [AUTH] Username and password not accepted",
        false,
        "POP3",
        "pop.gmail.com",
        995,
    );
    assert_eq!(pop_advice.error_code, "auth_rejected");
    assert!(pop_advice.likely_cause.contains("pop.gmail.com"));
    assert!(pop_advice.suggestion.contains("App Password"));

    let smtp_advice = ConnectionValidator::describe_error(
        "SMTP authentication rejected for user@gmail.com: 535 5.7.8 Username and Password not accepted",
        false,
        "SMTP",
        "smtp.gmail.com",
        465,
    );
    assert_eq!(smtp_advice.error_code, "auth_rejected");
    assert!(smtp_advice.likely_cause.contains("535 5.7.8"));
    assert!(smtp_advice.suggestion.contains("App Password"));

    let tls_advice = ConnectionValidator::describe_error(
        "TLS handshake failed: certificate verify failed",
        false,
        "IMAP",
        "imap.example.test",
        993,
    );
    assert!(matches!(
        tls_advice.error_code.as_str(),
        "tls_failure" | "cert_error"
    ));

    let redacted = redact_secret_and_sensitive_text(
        "PASS abcd efgh ijkl mnop\nserver echoed abcdefghijklmnop",
        &["abcd efgh ijkl mnop"],
    );
    assert!(!redacted.contains("abcdefghijklmnop"));
    assert!(!redacted.contains("abcd efgh ijkl mnop"));
}

#[tokio::test]
async fn controlled_pop3_imap_smtp_auth_separate_usernames_and_redaction() {
    let pop_port = spawn_pop3_server("alice.in@example.test", "abcdefghijklmnop", 0, None).await;
    let imap_port = spawn_imap_server("alice.in@example.test", "abcdefghijklmnop").await;
    let smtp_port = spawn_smtp_server("alice.smtp@example.test", "smtpappsecret123").await;

    // 1. Valid POP3 + SMTP with space-grouped app password and separate usernames
    let pop_cfg = IncomingServerConfig {
        protocol: IncomingProtocol::Pop3,
        hostname: "127.0.0.1".to_string(),
        port: pop_port,
        security: SocketSecurity::NoneLocalOnly,
        auth_method: AuthMethod::AppPassword,
        username: "alice.in@example.test".to_string(),
        leave_on_server: true,
    };
    let smtp_cfg = OutgoingServerConfig {
        hostname: "127.0.0.1".to_string(),
        port: smtp_port,
        security: SocketSecurity::NoneLocalOnly,
        auth_method: AuthMethod::AppPassword,
        username: "alice.smtp@example.test".to_string(),
    };
    let ok_report = ConnectionValidator::validate_both(
        &pop_cfg,
        "abcd efgh ijkl mnop",
        &smtp_cfg,
        "smtp apps ecre t123",
        None,
    )
    .await;
    assert!(ok_report.overall_ok, "expected OK: {:?}", ok_report);
    assert_eq!(ok_report.incoming.direction, "incoming");
    assert_eq!(ok_report.outgoing.direction, "outgoing");

    // 2. Valid IMAP with space-grouped app password
    let imap_cfg = IncomingServerConfig {
        protocol: IncomingProtocol::Imap,
        hostname: "127.0.0.1".to_string(),
        port: imap_port,
        security: SocketSecurity::NoneLocalOnly,
        auth_method: AuthMethod::AppPassword,
        username: "alice.in@example.test".to_string(),
        leave_on_server: true,
    };
    let imap_ok =
        ConnectionValidator::validate_incoming(&imap_cfg, "abcd efgh ijkl mnop", None).await;
    assert!(imap_ok.ok, "expected IMAP OK: {:?}", imap_ok);

    // 3. Incorrect POP3 password + SMTP 535 + secret never leaked in report
    let leaked_candidate = "wrongpass123456";
    let bad_report = ConnectionValidator::validate_both(
        &pop_cfg,
        leaked_candidate,
        &smtp_cfg,
        leaked_candidate,
        None,
    )
    .await;
    assert!(!bad_report.overall_ok);
    assert!(!bad_report.incoming.ok);
    assert!(!bad_report.outgoing.ok);
    assert_eq!(
        bad_report.incoming.error_code.as_deref(),
        Some("auth_rejected")
    );
    assert_eq!(
        bad_report.outgoing.error_code.as_deref(),
        Some("auth_rejected")
    );
    assert!(bad_report.outgoing.summary.contains("535 5.7.8"));
    let serialized = serde_json::to_string(&bad_report).unwrap();
    assert!(!serialized.contains(leaked_candidate));

    // 4. Incorrect POP3 username
    let mut bad_user_pop = pop_cfg.clone();
    bad_user_pop.username = "wrong.user@example.test".to_string();
    let bad_user_report =
        ConnectionValidator::validate_incoming(&bad_user_pop, "abcdefghijklmnop", None).await;
    assert!(!bad_user_report.ok);
    assert!(bad_user_report.likely_cause.unwrap().contains("username"));

    // 5. resolve_protocol_credential rejects CRLF
    assert!(
        resolve_protocol_credential(None, AuthMethod::PasswordCleartext, "a\nb")
            .await
            .is_err()
    );
}

#[tokio::test]
async fn sync_engine_multi_account_parallel_lock_cancel_isolation_and_retry() {
    let dir = std::env::temp_dir().join(format!("sync-lock-{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = Arc::new(MailDatabase::new(&dir.join("test.db")).unwrap());

    let fail_first_a = Arc::new(AtomicBool::new(true));
    let port_a = spawn_pop3_server("a@example.test", "secretpassa", 250, Some(fail_first_a)).await;
    let port_b = spawn_pop3_server("b@example.test", "secretpassb", 250, None).await;
    let smtp_port = spawn_smtp_server("a@example.test", "secretpassa").await;

    db.insert_account(&make_db_account(
        "acc_a",
        "a@example.test",
        "pop3",
        port_a,
        smtp_port,
    ))
    .unwrap();
    db.insert_account(&make_db_account(
        "acc_b",
        "b@example.test",
        "pop3",
        port_b,
        smtp_port,
    ))
    .unwrap();

    let engine = Arc::new(SyncEngine::new(db.clone()));

    // First sync on acc_a fails authentication; lock MUST be released immediately.
    let res_a_fail = engine
        .sync_account_with_secret("acc_a", Some("secretpassa".to_string()))
        .await
        .unwrap();
    assert_eq!(res_a_fail.status, "auth_required");
    assert!(!engine.is_syncing("acc_a"));

    // Simultaneous sync of acc_a (retry) and acc_b must both succeed without cross-account lock error!
    let e1 = engine.clone();
    let e2 = engine.clone();
    let e_dup = engine.clone();
    let h1 = tokio::spawn(async move {
        e1.sync_account_with_secret("acc_a", Some("secretpassa".to_string()))
            .await
    });
    let h2 = tokio::spawn(async move {
        e2.sync_account_with_secret("acc_b", Some("secretpassb".to_string()))
            .await
    });
    tokio::time::sleep(Duration::from_millis(40)).await;
    // Duplicate sync on the SAME account is still safely rejected.
    let dup_err = e_dup
        .sync_account_with_secret("acc_a", Some("secretpassa".to_string()))
        .await;
    assert!(dup_err
        .as_ref()
        .is_err_and(|e| e.contains("already in progress")));
    // Cancelling acc_b flag must NOT mark acc_a as cancel-requested.
    engine.cancel_sync(Some("acc_b"));
    assert!(engine.is_cancel_requested("acc_b"));
    assert!(!engine.is_cancel_requested("acc_a"));

    let r1 = h1.await.unwrap().unwrap();
    let r2 = h2.await.unwrap().unwrap();
    assert_eq!(
        r1.status, "up_to_date",
        "acc_a must not be cancelled when acc_b is cancelled"
    );
    assert_eq!(
        r2.status, "cancelled",
        "acc_b cancel flag should cancel only acc_b"
    );
    assert!(!engine.is_syncing("acc_a"));
    assert!(!engine.is_syncing("acc_b"));

    let _ = std::fs::remove_dir_all(&dir);
}
