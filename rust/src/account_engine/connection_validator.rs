//! Independent incoming (IMAP/POP3) and outgoing (SMTP) connection validator.
//!
//! Adapted from Thunderbird `ews_xpcom/src/client/check_connectivity.rs`,
//! `mailnews_ui_glue/src/connection_alerts.rs`, and
//! `mailnews_ui_glue/src/authentication_alerts.rs` (MPL-2.0).

use crate::account_engine::account_config::{
    validate_hostname, validate_username, IncomingServerConfig, OutgoingServerConfig,
    SocketSecurity,
};
use crate::account_engine::authentication::{
    describe_credential_metadata, resolve_protocol_credential,
};
use crate::account_engine::{incoming_server::IncomingServer, smtp, tls};
use crate::security::redact_secret_and_sensitive_text;
use serde::{Deserialize, Serialize};
use std::time::Instant;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StructuredErrorAdvice {
    pub error_code: String,
    pub likely_cause: String,
    pub suggestion: String,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SideValidationReport {
    pub ok: bool,
    pub direction: String, // "incoming" | "outgoing"
    pub protocol: String,
    pub host: String,
    pub port: u16,
    pub security: String,
    pub auth_method: String,
    pub username_used: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credential_note: Option<String>,
    pub latency_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub likely_cause: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectionTestReport {
    pub overall_ok: bool,
    pub summary: String,
    pub incoming: SideValidationReport,
    pub outgoing: SideValidationReport,
}

fn is_google_mail_host(host: &str) -> bool {
    let h = host.trim().to_ascii_lowercase();
    h == "imap.gmail.com"
        || h == "pop.gmail.com"
        || h == "smtp.gmail.com"
        || h == "smtp.google.com"
        || h.ends_with(".gmail.com")
        || h.ends_with(".googlemail.com")
}

pub struct ConnectionValidator;

impl ConnectionValidator {
    pub fn describe_error(
        raw: &str,
        use_oauth2: bool,
        protocol: &str,
        host: &str,
        port: u16,
    ) -> StructuredErrorAdvice {
        let lower = raw.to_ascii_lowercase();
        let proto_upper = protocol.to_ascii_uppercase();
        let is_google = is_google_mail_host(host);
        let is_pop3 = proto_upper == "POP3";
        let is_smtp = proto_upper == "SMTP";

        if lower.contains("failed to lookup address")
            || lower.contains("no such host")
            || lower.contains("os error 11001")
            || lower.contains("os error 11004")
            || lower.contains("name or service not known")
            || lower.contains("temporary failure in name resolution")
        {
            return StructuredErrorAdvice {
                error_code: "dns_failure".to_string(),
                likely_cause: format!("Server hostname '{host}' could not be resolved by DNS."),
                suggestion:
                    "Check for typos in the server hostname and confirm internet/DNS connectivity."
                        .to_string(),
                summary: format!("Could not resolve {proto_upper} server '{host}'."),
            };
        }
        if lower.contains("timed out")
            || lower.contains("timeout")
            || lower.contains("os error 10060")
        {
            return StructuredErrorAdvice {
                error_code: "connection_timeout".to_string(),
                likely_cause: format!("{proto_upper} server {host}:{port} did not respond in time."),
                suggestion: "Verify the port and encryption mode (IMAP 993/143, POP3 995/110, SMTP 465/587) and check firewall or VPN rules.".to_string(),
                summary: format!("{proto_upper} connection to {host}:{port} timed out."),
            };
        }
        if lower.contains("unsupported authentication mechanism")
            || lower.contains("does not advertise auth=xoauth2")
            || lower.contains("does not advertise xoauth2")
            || lower.contains("unknown mechanism")
            || lower.contains("no compatible authentication")
            || lower.contains("504 ")
        {
            return StructuredErrorAdvice {
                error_code: "unsupported_auth_mechanism".to_string(),
                likely_cause: format!("{host} does not support the selected authentication method."),
                suggestion: "Switch authentication between App Password and Normal Password, or confirm whether your provider supports custom OAuth2.".to_string(),
                summary: format!("Unsupported authentication mechanism on {host} ({proto_upper})."),
            };
        }
        if lower.contains("oauth access token expired")
            || lower.contains("token_expired")
            || lower.contains("invalid_token")
            || lower.contains("aadsts70008")
            || (use_oauth2 && lower.contains("expired") && !lower.contains("certificate"))
        {
            return StructuredErrorAdvice {
                error_code: "expired_access_token".to_string(),
                likely_cause: "The OAuth2 access token has expired.".to_string(),
                suggestion: "Update the OAuth2 token bundle or switch to an App Password if supported by your provider.".to_string(),
                summary: format!("OAuth2 access token expired for {host} ({proto_upper})."),
            };
        }
        if lower.contains("oauth refresh failed")
            || lower.contains("invalid_grant")
            || lower.contains("consent_required")
            || lower.contains("interaction_required")
            || lower.contains("revoked")
            || lower.contains("aadsts65001")
            || lower.contains("xoauth2")
        {
            return StructuredErrorAdvice {
                error_code: "oauth_failure".to_string(),
                likely_cause: "OAuth2 authorization was rejected or revoked by the provider.".to_string(),
                suggestion: "Verify the custom OAuth2 configuration/token or switch to App Password authentication.".to_string(),
                summary: format!("OAuth2 authorization failed on {host} ({proto_upper})."),
            };
        }
        if lower.contains("starttls") || lower.contains("stls") {
            let info = tls::classify_tls_error(host, port, raw);
            return StructuredErrorAdvice {
                error_code: "starttls_unavailable".to_string(),
                likely_cause: info.message,
                suggestion: "Switch encryption to SSL/TLS on the implicit TLS port (IMAP 993, POP3 995, SMTP 465) or confirm the server supports STARTTLS on this port.".to_string(),
                summary: format!("STARTTLS negotiation failed on {host}:{port} ({proto_upper})."),
            };
        }
        if lower.contains("tls")
            || lower.contains("ssl")
            || lower.contains("certificate")
            || lower.contains("handshake")
            || lower.contains("schannel")
        {
            let info = tls::classify_tls_error(host, port, raw);
            let kind = match info.kind.as_str() {
                "cert_invalid" | "cert_expired" | "hostname_mismatch" => "cert_error",
                _ => "tls_failure",
            };
            return StructuredErrorAdvice {
                error_code: kind.to_string(),
                likely_cause: info.message,
                suggestion: "Confirm the hostname matches the server certificate, check your system clock, and match the port with SSL/TLS vs STARTTLS.".to_string(),
                summary: format!("TLS/SSL handshake failed on {host}:{port} ({proto_upper})."),
            };
        }
        if lower.contains("smtp sending failure")
            || lower.contains("550")
            || lower.contains("551")
            || lower.contains("552")
            || lower.contains("553")
            || lower.contains("554")
            || lower.contains("relay")
        {
            return StructuredErrorAdvice {
                error_code: "smtp_send_failure".to_string(),
                likely_cause: "The SMTP server refused to relay or accept the sender/recipient address.".to_string(),
                suggestion: "Confirm your From address matches the authenticated SMTP account and check provider sending limits.".to_string(),
                summary: format!("SMTP delivery policy rejected the message on {host}."),
            };
        }
        if lower.contains("authenticationfailed")
            || lower.contains("invalid credentials")
            || lower.contains("login failed")
            || lower.contains("password rejected")
            || lower.contains("username rejected")
            || lower.contains("authentication rejected")
            || lower.contains("535")
            || lower.contains("5.7.8")
            || lower.contains("credentials")
            || lower.contains("password is empty")
            || lower.contains("app password is empty")
        {
            if is_smtp && (lower.contains("535") || lower.contains("5.7.8")) {
                let (cause, suggestion) = if is_google {
                    (
                        "Google Workspace / Gmail rejected the SMTP credentials (SMTP 535 5.7.8). Google rejects ordinary account passwords, revoked/wrong-account App Passwords, or accounts where Workspace admin policy disables 2-Step Verification / App Passwords.".to_string(),
                        "Generate a fresh 16-letter App Password directly inside the Google account for this exact email address (not an alias or personal Gmail), confirm 2-Step Verification and App Passwords are allowed by your Google Workspace admin, and select App Password.".to_string(),
                    )
                } else {
                    (
                        "The outgoing SMTP server rejected the username or password (SMTP 535 5.7.8).".to_string(),
                        "Verify the SMTP username (which may differ from the incoming username) and enter a valid password or App Password in Settings > Accounts.".to_string(),
                    )
                };
                return StructuredErrorAdvice {
                    error_code: "auth_rejected".to_string(),
                    likely_cause: cause,
                    suggestion,
                    summary: format!("SMTP authentication rejected on {host} (535 5.7.8)."),
                };
            }
            if is_pop3 {
                let (cause, suggestion) = if is_google {
                    (
                        "pop.gmail.com rejected the POP3 sign-in credentials. Google blocks ordinary passwords and disables POP3 by default.".to_string(),
                        "Enable POP in Gmail Settings (Forwarding and POP/IMAP), enable 2-Step Verification, and use a 16-character Google App Password with App Password selected (or switch to IMAP).".to_string(),
                    )
                } else if lower.contains("username rejected") {
                    (
                        format!("The POP3 server {host} rejected the username."),
                        "Verify the full email address or provider-specific POP3 username in Account Settings.".to_string(),
                    )
                } else {
                    (
                        format!("The POP3 server {host} rejected the password or app password."),
                        "Check your password or App Password, confirm POP3 access is enabled with your provider, and verify the username format.".to_string(),
                    )
                };
                return StructuredErrorAdvice {
                    error_code: "auth_rejected".to_string(),
                    likely_cause: cause,
                    suggestion,
                    summary: format!("Authentication failed on {host} (POP3)."),
                };
            }
            let (cause, suggestion) = if is_google {
                (
                    format!("{host} ({proto_upper}) rejected the credentials. Google blocks ordinary account passwords and may restrict App Passwords by Workspace admin policy."),
                    "Confirm you entered a 16-letter App Password generated for this exact email address (not your normal login password), verify 2-Step Verification & IMAP/App Passwords are permitted in Google Workspace Admin Console, and retry.".to_string(),
                )
            } else {
                (
                    format!("{host} ({proto_upper}) rejected the username or password."),
                    "Double-check the username, password (or App Password if 2FA is enabled), and whether this protocol is enabled by your mail provider.".to_string(),
                )
            };
            return StructuredErrorAdvice {
                error_code: "auth_rejected".to_string(),
                likely_cause: cause,
                suggestion,
                summary: format!("Authentication failed on {host} ({proto_upper})."),
            };
        }
        if lower.contains("connection refused")
            || lower.contains("os error 10061")
            || lower.contains("os error 10051")
            || lower.contains("unreachable")
            || lower.contains("tcp connect error")
            || lower.contains("failed to connect")
            || lower.contains("closed connection")
        {
            return StructuredErrorAdvice {
                error_code: "connection_refused".to_string(),
                likely_cause: format!("Could not establish a TCP connection to {host}:{port}."),
                suggestion:
                    "Verify the hostname, port number, network connection, and firewall settings."
                        .to_string(),
                summary: format!("Could not connect to {host}:{port} ({proto_upper})."),
            };
        }
        StructuredErrorAdvice {
            error_code: "connection_failed".to_string(),
            likely_cause: format!("Unexpected {proto_upper} error on {host}:{port}."),
            suggestion:
                "Check Diagnostics in Settings > Accounts for safe local details and retry."
                    .to_string(),
            summary: format!("{proto_upper} check failed on {host}:{port}."),
        }
    }

    pub fn classify_error(
        raw: &str,
        use_oauth2: bool,
        protocol: &str,
        host: &str,
        port: u16,
    ) -> (&'static str, String) {
        let advice = Self::describe_error(raw, use_oauth2, protocol, host, port);
        let static_kind: &'static str = match advice.error_code.as_str() {
            "dns_failure" => "dns_failure",
            "connection_timeout" => "connection_timeout",
            "unsupported_auth_mechanism" => "unsupported_auth_mechanism",
            "expired_access_token" => "expired_access_token",
            "oauth_failure" => "oauth_failure",
            "starttls_unavailable" => "starttls_unavailable",
            "cert_error" => "cert_error",
            "tls_failure" => "tls_failure",
            "smtp_send_failure" => "smtp_send_failure",
            "auth_rejected" => "auth_rejected",
            "connection_refused" => "connection_refused",
            _ => "connection_failed",
        };
        (
            static_kind,
            format!("{} {}", advice.summary, advice.suggestion),
        )
    }

    pub async fn validate_both(
        incoming_cfg: &IncomingServerConfig,
        incoming_raw_secret: &str,
        outgoing_cfg: &OutgoingServerConfig,
        outgoing_raw_secret: &str,
        account_id: Option<&str>,
    ) -> ConnectionTestReport {
        let in_fut = Self::validate_incoming(incoming_cfg, incoming_raw_secret, account_id);
        let out_fut = Self::validate_outgoing(outgoing_cfg, outgoing_raw_secret, account_id);
        let (incoming, outgoing) = tokio::join!(in_fut, out_fut);
        let overall_ok = incoming.ok && outgoing.ok;
        let summary = if overall_ok {
            format!(
                "Verified incoming ({}) and outgoing (SMTP) connections.",
                incoming.protocol
            )
        } else if !incoming.ok && !outgoing.ok {
            format!(
                "Incoming ({}) failed: {} | Outgoing (SMTP) failed: {}",
                incoming.protocol, incoming.summary, outgoing.summary
            )
        } else if !incoming.ok {
            format!(
                "Incoming ({}) failed: {} (SMTP outgoing succeeded)",
                incoming.protocol, incoming.summary
            )
        } else {
            format!(
                "Outgoing SMTP failed: {} ({} incoming succeeded)",
                outgoing.summary, incoming.protocol
            )
        };
        ConnectionTestReport {
            overall_ok,
            summary,
            incoming,
            outgoing,
        }
    }

    pub async fn validate_incoming(
        cfg: &IncomingServerConfig,
        raw_secret: &str,
        account_id: Option<&str>,
    ) -> SideValidationReport {
        let proto = cfg.protocol.display_name();
        let sec = security_display(cfg.security);
        let auth_label = cfg.auth_method.as_str().to_string();
        let user_used = cfg.username.trim().to_string();
        let is_google = is_google_mail_host(&cfg.hostname);
        if let Err(err) = validate_hostname(&cfg.hostname, proto) {
            return failed(
                "incoming",
                proto,
                &cfg.hostname,
                cfg.port,
                sec,
                &auth_label,
                &user_used,
                None,
                "invalid_settings",
                err.clone(),
                "Enter a valid mail server hostname without a URL scheme or spaces.".to_string(),
                err,
            );
        }
        if let Err(err) =
            tls::validate_endpoint_security(cfg.hostname.trim(), cfg.port, cfg.security, proto)
        {
            return failed(
                "incoming",
                proto,
                &cfg.hostname,
                cfg.port,
                sec,
                &auth_label,
                &user_used,
                None,
                "invalid_settings",
                err.clone(),
                "Match the server port with its required encryption mode (IMAP 993 SSL/TLS or 143 STARTTLS; POP3 995 SSL/TLS or 110 STARTTLS).".to_string(),
                err,
            );
        }
        if let Err(err) = validate_username(&cfg.username, cfg.auth_method, proto) {
            return failed(
                "incoming",
                proto,
                &cfg.hostname,
                cfg.port,
                sec,
                &auth_label,
                &user_used,
                None,
                "invalid_settings",
                err.clone(),
                format!("Enter your {proto} username (usually your full email address)."),
                err,
            );
        }
        let (resolved_secret, use_oauth2) =
            match resolve_protocol_credential(account_id, cfg.auth_method, raw_secret).await {
                Ok(v) => v,
                Err(err) => {
                    let safe_err = redact_secret_and_sensitive_text(&err, &[raw_secret]);
                    let advice = Self::describe_error(
                        &safe_err,
                        cfg.auth_method.uses_oauth2(),
                        proto,
                        &cfg.hostname,
                        cfg.port,
                    );
                    return failed(
                        "incoming",
                        proto,
                        &cfg.hostname,
                        cfg.port,
                        sec,
                        &auth_label,
                        &user_used,
                        None,
                        &advice.error_code,
                        advice.likely_cause,
                        advice.suggestion,
                        advice.summary,
                    );
                }
            };
        let cred_note = Some(describe_credential_metadata(
            cfg.auth_method,
            raw_secret,
            &resolved_secret,
            is_google,
        ));

        let started = Instant::now();
        let server = IncomingServer::new(cfg);
        match server.test_connection(&resolved_secret, use_oauth2).await {
            Ok(()) => {
                let latency_ms = started.elapsed().as_millis() as u64;
                SideValidationReport {
                    ok: true,
                    direction: "incoming".to_string(),
                    protocol: proto.to_string(),
                    host: cfg.hostname.trim().to_string(),
                    port: cfg.port,
                    security: sec.to_string(),
                    auth_method: auth_label,
                    username_used: user_used,
                    credential_note: cred_note,
                    latency_ms: Some(latency_ms),
                    error_kind: None,
                    error_code: None,
                    likely_cause: None,
                    suggestion: None,
                    error: None,
                    summary: format!(
                        "{proto} verified on {}:{} ({sec}, {latency_ms} ms)",
                        cfg.hostname.trim(),
                        cfg.port
                    ),
                }
            }
            Err(err) => {
                let safe_err =
                    redact_secret_and_sensitive_text(&err, &[raw_secret, &resolved_secret]);
                let advice =
                    Self::describe_error(&safe_err, use_oauth2, proto, &cfg.hostname, cfg.port);
                failed(
                    "incoming",
                    proto,
                    &cfg.hostname,
                    cfg.port,
                    sec,
                    &auth_label,
                    &user_used,
                    cred_note,
                    &advice.error_code,
                    advice.likely_cause,
                    advice.suggestion,
                    advice.summary,
                )
            }
        }
    }

    pub async fn validate_outgoing(
        cfg: &OutgoingServerConfig,
        raw_secret: &str,
        account_id: Option<&str>,
    ) -> SideValidationReport {
        let sec = security_display(cfg.security);
        let auth_label = cfg.auth_method.as_str().to_string();
        let user_used = cfg.username.trim().to_string();
        let is_google = is_google_mail_host(&cfg.hostname);
        if let Err(err) = validate_hostname(&cfg.hostname, "SMTP") {
            return failed(
                "outgoing",
                "SMTP",
                &cfg.hostname,
                cfg.port,
                sec,
                &auth_label,
                &user_used,
                None,
                "invalid_settings",
                err.clone(),
                "Enter a valid SMTP server hostname without a URL scheme or spaces.".to_string(),
                err,
            );
        }
        if let Err(err) =
            tls::validate_endpoint_security(cfg.hostname.trim(), cfg.port, cfg.security, "SMTP")
        {
            return failed(
                "outgoing",
                "SMTP",
                &cfg.hostname,
                cfg.port,
                sec,
                &auth_label,
                &user_used,
                None,
                "invalid_settings",
                err.clone(),
                "Match the SMTP port with its required encryption mode (465 SSL/TLS or 587 STARTTLS).".to_string(),
                err,
            );
        }
        if let Err(err) = validate_username(&cfg.username, cfg.auth_method, "SMTP") {
            return failed(
                "outgoing",
                "SMTP",
                &cfg.hostname,
                cfg.port,
                sec,
                &auth_label,
                &user_used,
                None,
                "invalid_settings",
                err.clone(),
                "Enter your SMTP username (usually your full email address, or a separate relay username if required).".to_string(),
                err,
            );
        }
        let (resolved_secret, use_oauth2) =
            match resolve_protocol_credential(account_id, cfg.auth_method, raw_secret).await {
                Ok(v) => v,
                Err(err) => {
                    let safe_err = redact_secret_and_sensitive_text(&err, &[raw_secret]);
                    let advice = Self::describe_error(
                        &safe_err,
                        cfg.auth_method.uses_oauth2(),
                        "SMTP",
                        &cfg.hostname,
                        cfg.port,
                    );
                    return failed(
                        "outgoing",
                        "SMTP",
                        &cfg.hostname,
                        cfg.port,
                        sec,
                        &auth_label,
                        &user_used,
                        None,
                        &advice.error_code,
                        advice.likely_cause,
                        advice.suggestion,
                        advice.summary,
                    );
                }
            };
        let cred_note = Some(describe_credential_metadata(
            cfg.auth_method,
            raw_secret,
            &resolved_secret,
            is_google,
        ));

        let started = Instant::now();
        match smtp::test_connection(cfg, &resolved_secret, use_oauth2).await {
            Ok(()) => {
                let latency_ms = started.elapsed().as_millis() as u64;
                SideValidationReport {
                    ok: true,
                    direction: "outgoing".to_string(),
                    protocol: "SMTP".to_string(),
                    host: cfg.hostname.trim().to_string(),
                    port: cfg.port,
                    security: sec.to_string(),
                    auth_method: auth_label,
                    username_used: user_used,
                    credential_note: cred_note,
                    latency_ms: Some(latency_ms),
                    error_kind: None,
                    error_code: None,
                    likely_cause: None,
                    suggestion: None,
                    error: None,
                    summary: format!(
                        "SMTP verified on {}:{} ({sec}, {latency_ms} ms)",
                        cfg.hostname.trim(),
                        cfg.port
                    ),
                }
            }
            Err(err) => {
                let safe_err =
                    redact_secret_and_sensitive_text(&err, &[raw_secret, &resolved_secret]);
                let advice =
                    Self::describe_error(&safe_err, use_oauth2, "SMTP", &cfg.hostname, cfg.port);
                failed(
                    "outgoing",
                    "SMTP",
                    &cfg.hostname,
                    cfg.port,
                    sec,
                    &auth_label,
                    &user_used,
                    cred_note,
                    &advice.error_code,
                    advice.likely_cause,
                    advice.suggestion,
                    advice.summary,
                )
            }
        }
    }
}

fn security_display(sec: SocketSecurity) -> &'static str {
    sec.display_name()
}

#[allow(clippy::too_many_arguments)]
fn failed(
    direction: &str,
    protocol: &str,
    host: &str,
    port: u16,
    security: &str,
    auth_method: &str,
    username_used: &str,
    credential_note: Option<String>,
    kind: &str,
    likely_cause: String,
    suggestion: String,
    summary: String,
) -> SideValidationReport {
    SideValidationReport {
        ok: false,
        direction: direction.to_string(),
        protocol: protocol.to_string(),
        host: host.trim().to_string(),
        port,
        security: security.to_string(),
        auth_method: auth_method.to_string(),
        username_used: username_used.to_string(),
        credential_note,
        latency_ms: None,
        error_kind: Some(kind.to_string()),
        error_code: Some(kind.to_string()),
        likely_cause: Some(likely_cause),
        suggestion: Some(suggestion),
        error: Some(summary.clone()),
        summary,
    }
}
