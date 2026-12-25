//! Transport security policy, certificate validation, and TLS error classification.
//!
//! Adapted from Thunderbird `mailnews_ui_glue/src/transport_sec_alerts.rs` (MPL-2.0).

use crate::account_engine::account_config::SocketSecurity;
use crate::protocols::{is_loopback_host, validate_endpoint};
use native_tls::{Protocol, TlsConnector};
use serde::{Deserialize, Serialize};
use tokio::net::TcpStream;
use tokio_native_tls::{TlsConnector as TokioTlsConnector, TlsStream};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TlsErrorInfo {
    pub kind: String, // "cert_invalid" | "cert_expired" | "hostname_mismatch" | "tls_handshake" | "starttls_unavailable"
    pub host: String,
    pub port: u16,
    pub message: String,
}

/// Validates host, port, and transport security pairing without silently downgrading.
pub fn validate_endpoint_security(
    host: &str,
    port: u16,
    security: SocketSecurity,
    protocol: &str,
) -> Result<(), String> {
    validate_endpoint(host, port, protocol)?;
    let is_local = is_loopback_host(host);
    if matches!(security, SocketSecurity::NoneLocalOnly) && !is_local {
        return Err(format!(
            "{protocol} plaintext connections without TLS are only permitted on localhost/loopback. Select SSL/TLS or STARTTLS for '{host}'."
        ));
    }
    if protocol.eq_ignore_ascii_case("IMAP")
        && port == 993
        && !matches!(security, SocketSecurity::SslTls)
    {
        return Err(
            "IMAP port 993 requires SSL/TLS (implicit TLS). Use port 143 for STARTTLS.".to_string(),
        );
    }
    if protocol.eq_ignore_ascii_case("POP3")
        && port == 995
        && !matches!(security, SocketSecurity::SslTls)
    {
        return Err(
            "POP3 port 995 requires SSL/TLS (implicit TLS). Use port 110 for STARTTLS.".to_string(),
        );
    }
    if protocol.eq_ignore_ascii_case("SMTP")
        && port == 465
        && !matches!(security, SocketSecurity::SslTls)
    {
        return Err(
            "SMTP port 465 requires SSL/TLS (implicit TLS). Use port 587 for STARTTLS.".to_string(),
        );
    }
    if protocol.eq_ignore_ascii_case("SMTP")
        && matches!(port, 587 | 2525)
        && matches!(security, SocketSecurity::SslTls)
    {
        return Err(format!(
            "SMTP port {port} normally uses STARTTLS rather than implicit SSL/TLS. Select STARTTLS or use port 465 for SSL/TLS."
        ));
    }
    Ok(())
}

/// Builds a strict TLS 1.2+ connector verifying certificates against the OS trust store.
pub fn build_tls_connector() -> Result<TokioTlsConnector, String> {
    let connector = TlsConnector::builder()
        .min_protocol_version(Some(Protocol::Tlsv12))
        .danger_accept_invalid_certs(false)
        .danger_accept_invalid_hostnames(false)
        .build()
        .map_err(|e| format!("TLS initialization failed: {e}"))?;
    Ok(TokioTlsConnector::from(connector))
}

/// Upgrades a TCP stream to verified TLS 1.2+ with a bounded handshake timeout.
pub async fn upgrade_tls(
    host: &str,
    port: u16,
    tcp: TcpStream,
    timeout_secs: u64,
) -> Result<TlsStream<TcpStream>, TlsErrorInfo> {
    let connector = build_tls_connector().map_err(|msg| TlsErrorInfo {
        kind: "tls_handshake".to_string(),
        host: host.to_string(),
        port,
        message: msg,
    })?;
    tokio::time::timeout(
        std::time::Duration::from_secs(timeout_secs),
        connector.connect(host, tcp),
    )
    .await
    .map_err(|_| TlsErrorInfo {
        kind: "tls_handshake".to_string(),
        host: host.to_string(),
        port,
        message: format!("TLS handshake timed out with {host}:{port}."),
    })?
    .map_err(|e| classify_tls_error(host, port, &e.to_string()))
}

pub fn classify_tls_error(host: &str, port: u16, raw: &str) -> TlsErrorInfo {
    let lower = raw.to_ascii_lowercase();
    let (kind, message) = if lower.contains("expired") || lower.contains("not yet valid") {
        (
            "cert_expired",
            format!(
                "The TLS certificate presented by {host}:{port} has expired or is not yet valid."
            ),
        )
    } else if lower.contains("cn name")
        || lower.contains("hostname")
        || lower.contains("mismatch")
        || lower.contains("0x800b010f")
    {
        (
            "hostname_mismatch",
            format!("The TLS certificate for {host}:{port} does not match the server hostname."),
        )
    } else if lower.contains("untrusted")
        || lower.contains("certificate verify")
        || lower.contains("self signed")
        || lower.contains("unknown issuer")
        || lower.contains("0x800b0109")
        || lower.contains("0x80090325")
    {
        (
            "cert_invalid",
            format!(
                "The TLS certificate for {host}:{port} is not trusted by Windows certificate validation ({raw})."
            ),
        )
    } else if lower.contains("starttls") || lower.contains("stls") {
        (
            "starttls_unavailable",
            format!("Server {host}:{port} does not support STARTTLS negotiation ({raw})."),
        )
    } else {
        (
            "tls_handshake",
            format!("TLS/SSL handshake failed with {host}:{port}: {raw}"),
        )
    };
    TlsErrorInfo {
        kind: kind.to_string(),
        host: host.to_string(),
        port,
        message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_port_and_security_rules() {
        assert!(validate_endpoint_security(
            "imap.example.com",
            993,
            SocketSecurity::SslTls,
            "IMAP"
        )
        .is_ok());
        assert!(validate_endpoint_security(
            "imap.example.com",
            993,
            SocketSecurity::StartTls,
            "IMAP"
        )
        .is_err());
        assert!(validate_endpoint_security(
            "imap.example.com",
            143,
            SocketSecurity::NoneLocalOnly,
            "IMAP"
        )
        .is_err());
        assert!(validate_endpoint_security(
            "127.0.0.1",
            55143,
            SocketSecurity::NoneLocalOnly,
            "IMAP"
        )
        .is_ok());
        assert!(validate_endpoint_security(
            "smtp.example.com",
            465,
            SocketSecurity::StartTls,
            "SMTP"
        )
        .is_err());
        assert!(validate_endpoint_security(
            "smtp.example.com",
            587,
            SocketSecurity::SslTls,
            "SMTP"
        )
        .is_err());
        assert!(validate_endpoint_security(
            "smtp.example.com",
            587,
            SocketSecurity::StartTls,
            "SMTP"
        )
        .is_ok());
    }
}
