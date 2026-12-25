use native_tls::TlsConnector;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio_native_tls::TlsConnector as TokioTlsConnector;

use crate::authentication::credentials::CredentialVault;

static REFRESH_LOCKS: OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = OnceLock::new();

async fn account_refresh_lock(account_id: &str) -> Arc<Mutex<()>> {
    let map_mutex = REFRESH_LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = map_mutex.lock().await;
    map.entry(account_id.to_string())
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OAuthTokenBundle {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub token_endpoint: Option<String>,
    #[serde(default)]
    pub client_id: Option<String>,
    #[serde(default)]
    pub client_secret: Option<String>,
    #[serde(default)]
    pub expires_at: Option<i64>,
}

pub struct OAuthTokenManager;

impl OAuthTokenManager {
    fn is_expired_soon(bundle: &OAuthTokenBundle) -> bool {
        let now_secs = chrono::Utc::now().timestamp();
        bundle
            .expires_at
            .map(|exp| now_secs >= exp.saturating_sub(120))
            .unwrap_or(false)
    }

    /// Resolves the credential string to send over IMAP/POP3/SMTP.
    /// Returns `(secret_to_send, use_oauth2)`.
    /// If `auth_mode == "oauth2"` and the stored secret is an OAuth token bundle JSON
    /// whose access token is expired (or within 120 seconds of expiry), refreshes it via
    /// the provider's token endpoint under a per-account async lock and persists the
    /// updated bundle in Windows Credential Manager.
    pub async fn resolve_secret(
        account_id: Option<&str>,
        auth_mode: &str,
        stored_secret: &str,
    ) -> Result<(String, bool), String> {
        if !auth_mode.eq_ignore_ascii_case("oauth2") {
            return Ok((stored_secret.to_string(), false));
        }

        let trimmed = stored_secret.trim();
        let Ok(mut bundle) = serde_json::from_str::<OAuthTokenBundle>(trimmed) else {
            // Raw access token (e.g., passed directly to test_connection)
            return Ok((trimmed.to_string(), true));
        };

        if !Self::is_expired_soon(&bundle) && !bundle.access_token.trim().is_empty() {
            return Ok((bundle.access_token, true));
        }

        // Serialize concurrent refresh attempts for the same account to avoid rotating
        // or invalidating refresh tokens across parallel sync and send operations.
        let _guard = if let Some(acc_id) = account_id {
            let lock = account_refresh_lock(acc_id).await;
            let guard = lock.lock_owned().await;
            if let Ok(latest_secret) = CredentialVault::get_secret(acc_id) {
                if let Ok(latest_bundle) =
                    serde_json::from_str::<OAuthTokenBundle>(latest_secret.trim())
                {
                    if !Self::is_expired_soon(&latest_bundle)
                        && !latest_bundle.access_token.trim().is_empty()
                    {
                        return Ok((latest_bundle.access_token, true));
                    }
                    bundle = latest_bundle;
                }
            }
            Some(guard)
        } else {
            None
        };

        let refresh_token = bundle
            .refresh_token
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                "OAuth access token expired and no refresh token is stored. Sign in again with OAuth."
                    .to_string()
            })?;
        let token_endpoint = bundle
            .token_endpoint
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                "OAuth token endpoint missing from stored credentials. Sign in again with OAuth."
                    .to_string()
            })?;
        let client_id = bundle
            .client_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                "OAuth Client ID missing from stored credentials. Sign in again with OAuth."
                    .to_string()
            })?;

        let refreshed = Self::refresh_access_token_with_secret(
            token_endpoint,
            client_id,
            bundle.client_secret.as_deref(),
            refresh_token,
        )
        .await?;
        bundle.access_token = refreshed.access_token;
        if let Some(new_rt) = refreshed.refresh_token {
            if !new_rt.trim().is_empty() {
                bundle.refresh_token = Some(new_rt);
            }
        }
        if let Some(exp) = refreshed.expires_at {
            bundle.expires_at = Some(exp);
        }

        if let Some(acc_id) = account_id {
            let serialized = serde_json::to_string(&bundle)
                .map_err(|e| format!("Failed to serialize refreshed OAuth token: {}", e))?;
            CredentialVault::store_secret(acc_id, &serialized)?;
        }

        Ok((bundle.access_token, true))
    }

    pub async fn refresh_access_token(
        token_endpoint: &str,
        client_id: &str,
        refresh_token: &str,
    ) -> Result<OAuthTokenBundle, String> {
        Self::refresh_access_token_with_secret(token_endpoint, client_id, None, refresh_token).await
    }

    pub async fn refresh_access_token_with_secret(
        token_endpoint: &str,
        client_id: &str,
        client_secret: Option<&str>,
        refresh_token: &str,
    ) -> Result<OAuthTokenBundle, String> {
        let parsed = parse_http_url(token_endpoint)?;

        let mut form_body = format!(
            "client_id={}&refresh_token={}&grant_type=refresh_token",
            url_encode(client_id),
            url_encode(refresh_token)
        );
        if let Some(secret) = client_secret.map(str::trim).filter(|s| !s.is_empty()) {
            form_body.push_str("&client_secret=");
            form_body.push_str(&url_encode(secret));
        }

        let request = format!(
            "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/x-www-form-urlencoded\r\nAccept: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            parsed.path_and_query,
            parsed.host_header,
            form_body.len(),
            form_body
        );

        let addr = format!("{}:{}", parsed.host, parsed.port);
        let tcp_stream = tokio::time::timeout(
            std::time::Duration::from_secs(20),
            TcpStream::connect(&addr),
        )
        .await
        .map_err(|_| {
            format!(
                "Timed out connecting to OAuth token endpoint {}",
                parsed.host
            )
        })?
        .map_err(|e| {
            format!(
                "Failed to connect to OAuth token endpoint {}: {}",
                parsed.host, e
            )
        })?;

        let raw_response = if parsed.use_tls {
            let tls = TlsConnector::builder()
                .build()
                .map_err(|e| format!("TLS builder error for OAuth: {}", e))?;
            let tokio_tls = TokioTlsConnector::from(tls);
            let mut tls_stream = tokio::time::timeout(
                std::time::Duration::from_secs(20),
                tokio_tls.connect(&parsed.host, tcp_stream),
            )
            .await
            .map_err(|_| format!("TLS handshake timed out for {}", parsed.host))?
            .map_err(|e| format!("TLS handshake failed for {}: {}", parsed.host, e))?;

            tls_stream
                .write_all(request.as_bytes())
                .await
                .map_err(|e| format!("Failed sending OAuth refresh request: {}", e))?;
            tls_stream
                .flush()
                .await
                .map_err(|e| format!("Failed flushing OAuth refresh request: {}", e))?;

            let mut buf = Vec::new();
            tokio::time::timeout(
                std::time::Duration::from_secs(20),
                tls_stream.read_to_end(&mut buf),
            )
            .await
            .map_err(|_| "Timed out reading OAuth refresh response".to_string())?
            .map_err(|e| format!("Failed reading OAuth refresh response: {}", e))?;
            buf
        } else {
            let mut stream = tcp_stream;
            stream
                .write_all(request.as_bytes())
                .await
                .map_err(|e| format!("Failed sending OAuth refresh request: {}", e))?;
            stream
                .flush()
                .await
                .map_err(|e| format!("Failed flushing OAuth refresh request: {}", e))?;

            let mut buf = Vec::new();
            tokio::time::timeout(
                std::time::Duration::from_secs(20),
                stream.read_to_end(&mut buf),
            )
            .await
            .map_err(|_| "Timed out reading OAuth refresh response".to_string())?
            .map_err(|e| format!("Failed reading OAuth refresh response: {}", e))?;
            buf
        };

        let response_str = String::from_utf8_lossy(&raw_response);
        let (headers_raw, body_raw) = response_str
            .split_once("\r\n\r\n")
            .ok_or_else(|| "Malformed HTTP response from OAuth token endpoint".to_string())?;

        let status_code = headers_raw
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(0);

        let is_chunked = headers_raw.lines().any(|l| {
            l.to_ascii_lowercase().contains("transfer-encoding")
                && l.to_ascii_lowercase().contains("chunked")
        });
        let decoded_body = if is_chunked {
            decode_chunked_body(body_raw)
        } else {
            body_raw.to_string()
        };

        let json: serde_json::Value = serde_json::from_str(&decoded_body).map_err(|_| {
            format!(
                "OAuth token endpoint returned HTTP {} with non-JSON body",
                status_code
            )
        })?;

        if !(200..300).contains(&status_code) {
            let err_code = json
                .get("error")
                .and_then(|v| v.as_str())
                .unwrap_or("oauth_error");
            let err_desc = json
                .get("error_description")
                .and_then(|v| v.as_str())
                .unwrap_or("Token refresh rejected by provider");
            let lower_code = err_code.to_ascii_lowercase();
            let lower_desc = err_desc.to_ascii_lowercase();
            if lower_code == "invalid_grant"
                || lower_code == "consent_required"
                || lower_code == "interaction_required"
                || lower_desc.contains("revoked")
                || lower_desc.contains("expired")
                || lower_desc.contains("aadsts70008")
                || lower_desc.contains("aadsts65001")
            {
                return Err(format!(
                    "OAuth refresh failed ({}): {}. Reconnect your account in Settings > Accounts.",
                    err_code, err_desc
                ));
            }
            return Err(format!("OAuth refresh failed ({}): {}", err_code, err_desc));
        }

        let access_token = json
            .get("access_token")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| "OAuth refresh response did not include an access_token".to_string())?
            .to_string();

        let new_refresh = json
            .get("refresh_token")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        let expires_in = json
            .get("expires_in")
            .and_then(|v| v.as_i64())
            .unwrap_or(3600);
        let expires_at = chrono::Utc::now().timestamp() + expires_in;

        Ok(OAuthTokenBundle {
            access_token,
            refresh_token: new_refresh,
            token_endpoint: Some(token_endpoint.to_string()),
            client_id: Some(client_id.to_string()),
            client_secret: client_secret
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string()),
            expires_at: Some(expires_at),
        })
    }

    /// Revokes an OAuth refresh/access token at a provider revocation endpoint (e.g. Google).
    pub async fn revoke_token(revoke_endpoint: &str, token: &str) -> Result<(), String> {
        let trimmed_token = token.trim();
        if trimmed_token.is_empty() {
            return Err("OAuth token to revoke is empty".to_string());
        }
        let parsed = parse_http_url(revoke_endpoint)?;
        let form_body = format!("token={}", url_encode(trimmed_token));
        let request = format!(
            "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/x-www-form-urlencoded\r\nAccept: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            parsed.path_and_query,
            parsed.host_header,
            form_body.len(),
            form_body
        );

        let addr = format!("{}:{}", parsed.host, parsed.port);
        let tcp_stream = tokio::time::timeout(
            std::time::Duration::from_secs(15),
            TcpStream::connect(&addr),
        )
        .await
        .map_err(|_| {
            format!(
                "Timed out connecting to OAuth revocation endpoint {}",
                parsed.host
            )
        })?
        .map_err(|e| {
            format!(
                "Failed to connect to OAuth revocation endpoint {}: {}",
                parsed.host, e
            )
        })?;

        let raw_response = if parsed.use_tls {
            let tls = TlsConnector::builder()
                .build()
                .map_err(|e| format!("TLS builder error for OAuth revocation: {}", e))?;
            let tokio_tls = TokioTlsConnector::from(tls);
            let mut tls_stream = tokio::time::timeout(
                std::time::Duration::from_secs(15),
                tokio_tls.connect(&parsed.host, tcp_stream),
            )
            .await
            .map_err(|_| format!("TLS handshake timed out for {}", parsed.host))?
            .map_err(|e| format!("TLS handshake failed for {}: {}", parsed.host, e))?;
            tls_stream
                .write_all(request.as_bytes())
                .await
                .map_err(|e| format!("Failed sending OAuth revocation request: {}", e))?;
            tls_stream
                .flush()
                .await
                .map_err(|e| format!("Failed flushing OAuth revocation request: {}", e))?;
            let mut buf = Vec::new();
            tokio::time::timeout(
                std::time::Duration::from_secs(15),
                tls_stream.read_to_end(&mut buf),
            )
            .await
            .map_err(|_| "Timed out reading OAuth revocation response".to_string())?
            .map_err(|e| format!("Failed reading OAuth revocation response: {}", e))?;
            buf
        } else {
            let mut stream = tcp_stream;
            stream
                .write_all(request.as_bytes())
                .await
                .map_err(|e| format!("Failed sending OAuth revocation request: {}", e))?;
            stream
                .flush()
                .await
                .map_err(|e| format!("Failed flushing OAuth revocation request: {}", e))?;
            let mut buf = Vec::new();
            tokio::time::timeout(
                std::time::Duration::from_secs(15),
                stream.read_to_end(&mut buf),
            )
            .await
            .map_err(|_| "Timed out reading OAuth revocation response".to_string())?
            .map_err(|e| format!("Failed reading OAuth revocation response: {}", e))?;
            buf
        };

        let response_str = String::from_utf8_lossy(&raw_response);
        let (headers_raw, _) = response_str
            .split_once("\r\n\r\n")
            .ok_or_else(|| "Malformed HTTP response from OAuth revocation endpoint".to_string())?;
        let status_code = headers_raw
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(0);
        if (200..300).contains(&status_code) {
            Ok(())
        } else {
            Err(format!(
                "OAuth token revocation rejected by provider (HTTP {})",
                status_code
            ))
        }
    }

    pub fn revocation_endpoint_for_bundle(_bundle: &OAuthTokenBundle) -> Option<&'static str> {
        None
    }
}

struct ParsedHttpUrl {
    use_tls: bool,
    host: String,
    port: u16,
    host_header: String,
    path_and_query: String,
}

fn parse_http_url(raw: &str) -> Result<ParsedHttpUrl, String> {
    let (use_tls, rest) = if let Some(r) = raw.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = raw.strip_prefix("http://") {
        (false, r)
    } else {
        return Err("OAuth token endpoint must use HTTPS".to_string());
    };

    let (authority, path_and_query) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };

    let (host, port) = if let Some((h, p)) = authority.rsplit_once(':') {
        let port = p
            .parse::<u16>()
            .map_err(|_| "Invalid port in OAuth token endpoint".to_string())?;
        (h.to_string(), port)
    } else {
        (authority.to_string(), if use_tls { 443 } else { 80 })
    };

    if !use_tls && host != "127.0.0.1" && !host.eq_ignore_ascii_case("localhost") {
        return Err(
            "Plain HTTP OAuth token endpoint is only allowed for loopback tests".to_string(),
        );
    }

    Ok(ParsedHttpUrl {
        use_tls,
        host,
        port,
        host_header: authority.to_string(),
        path_and_query: path_and_query.to_string(),
    })
}

fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => {
                out.push_str(&format!("%{:02X}", byte));
            }
        }
    }
    out
}

fn decode_chunked_body(raw: &str) -> String {
    let mut out = String::new();
    let mut rest = raw;
    loop {
        let Some((size_line, after_size)) = rest.split_once("\r\n") else {
            break;
        };
        let size_hex = size_line.split(';').next().unwrap_or("").trim();
        let Ok(len) = usize::from_str_radix(size_hex, 16) else {
            break;
        };
        if len == 0 || after_size.len() < len {
            break;
        }
        out.push_str(&after_size[..len]);
        rest = after_size[len..]
            .strip_prefix("\r\n")
            .unwrap_or(&after_size[len..]);
    }
    if out.is_empty() {
        raw.to_string()
    } else {
        out
    }
}
