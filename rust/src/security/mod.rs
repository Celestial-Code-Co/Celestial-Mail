use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecurityAnalysisReport {
    pub risk_level: String, // "safe" | "caution" | "high"
    pub tracking_pixels_detected: usize,
    pub external_images_count: usize,
    pub suspicious_links: Vec<SuspiciousLinkFinding>,
    pub suspicious_attachments: Vec<SuspiciousAttachmentFinding>,
    pub phishing_indicators: Vec<String>,
    pub summary_warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SuspiciousLinkFinding {
    pub url: String,
    pub display_text: Option<String>,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SuspiciousAttachmentFinding {
    pub filename: String,
    pub content_type: String,
    pub reason: String,
    pub severity: String, // "warning" | "high"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncryptionLayerStatus {
    pub at_rest_cst: String,
    pub at_rest_credentials: String,
    pub transport_tls: String,
    pub e2ee_openpgp_smime: String,
}

pub fn get_encryption_layer_status() -> EncryptionLayerStatus {
    EncryptionLayerStatus {
        at_rest_cst: "ChaCha20-Poly1305 AEAD (.cst v1) with HKDF-SHA256".to_string(),
        at_rest_credentials: "Windows Credential Manager (DPAPI)".to_string(),
        transport_tls: "TLS 1.2+ / STARTTLS with system certificate verification".to_string(),
        e2ee_openpgp_smime: "Optional OpenPGP / S/MIME key management planned (kept separate from rest and transport encryption)".to_string(),
    }
}

/// Redacts passwords, bearer tokens, OAuth secrets, and sensitive header credentials from diagnostic logs.
pub fn redact_sensitive_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for line in input.lines() {
        let lower = line.to_ascii_lowercase();
        if lower.contains("authorization:")
            || lower.contains("xoauth2")
            || lower.contains("access_token")
            || lower.contains("refresh_token")
            || lower.contains("client_secret")
            || lower.contains("password=")
            || lower.contains("app_password")
            || lower.starts_with("pass ")
            || lower.contains(" pass ")
            || lower.starts_with("auth plain ")
            || lower.starts_with("auth login ")
        {
            if let Some((prefix, _)) = line.split_once(':') {
                out.push_str(prefix);
                out.push_str(": [REDACTED]\n");
            } else if let Some((prefix, _)) = line.split_once('=') {
                out.push_str(prefix);
                out.push_str("=[REDACTED]\n");
            } else {
                out.push_str("[REDACTED LINE]\n");
            }
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    if !input.ends_with('\n') && out.ends_with('\n') {
        out.pop();
    }
    out
}

/// Redacts explicit secret values (including whitespace-stripped app-password variants)
/// in addition to header/token line patterns.
pub fn redact_secret_and_sensitive_text(input: &str, secrets: &[&str]) -> String {
    let mut sanitized = input.to_string();
    for secret in secrets {
        let s = secret.trim();
        if s.len() >= 3 {
            sanitized = sanitized.replace(s, "[REDACTED]");
            let compact: String = s.chars().filter(|c| !c.is_ascii_whitespace()).collect();
            if compact.len() >= 3 && compact != s {
                sanitized = sanitized.replace(&compact, "[REDACTED]");
            }
        }
    }
    redact_sensitive_text(&sanitized)
}

pub fn inspect_attachment_security(
    filename: &str,
    content_type: &str,
    bytes: Option<&[u8]>,
) -> Option<SuspiciousAttachmentFinding> {
    let lower = filename.trim().to_ascii_lowercase();
    let dangerous_exts = [
        ".exe", ".bat", ".cmd", ".com", ".scr", ".pif", ".ps1", ".vbs", ".vbe", ".js", ".jse",
        ".wsf", ".wsh", ".msi", ".msp", ".hta", ".cpl", ".reg", ".jar", ".lnk", ".iso", ".img",
    ];
    let macro_exts = [".docm", ".xlsm", ".pptm", ".dotm", ".xltm"];

    // Double extension check e.g. invoice.pdf.exe
    let parts: Vec<&str> = lower.split('.').collect();
    if parts.len() >= 3 {
        let last_ext = format!(".{}", parts.last().unwrap_or(&""));
        if dangerous_exts.contains(&last_ext.as_str()) {
            return Some(SuspiciousAttachmentFinding {
                filename: filename.to_string(),
                content_type: content_type.to_string(),
                reason: "Double file extension ending in an executable type".to_string(),
                severity: "high".to_string(),
            });
        }
    }

    if dangerous_exts.iter().any(|ext| lower.ends_with(ext)) {
        return Some(SuspiciousAttachmentFinding {
            filename: filename.to_string(),
            content_type: content_type.to_string(),
            reason: "Executable or script file type may carry malware".to_string(),
            severity: "high".to_string(),
        });
    }

    if macro_exts.iter().any(|ext| lower.ends_with(ext)) {
        return Some(SuspiciousAttachmentFinding {
            filename: filename.to_string(),
            content_type: content_type.to_string(),
            reason: "Macro-enabled Office document".to_string(),
            severity: "warning".to_string(),
        });
    }

    if let Some(raw) = bytes {
        if raw.len() >= 2 && &raw[0..2] == b"MZ" && !lower.ends_with(".dll") {
            return Some(SuspiciousAttachmentFinding {
                filename: filename.to_string(),
                content_type: content_type.to_string(),
                reason:
                    "File contents start with Windows PE executable signature (MZ) despite filename"
                        .to_string(),
                severity: "high".to_string(),
            });
        }
        if raw.len() >= 4 && &raw[0..4] == b"\x7fELF" {
            return Some(SuspiciousAttachmentFinding {
                filename: filename.to_string(),
                content_type: content_type.to_string(),
                reason: "File contents contain an ELF executable header".to_string(),
                severity: "high".to_string(),
            });
        }
    }

    None
}

pub fn analyze_email_security(
    sender_address: &str,
    sender_name: &str,
    subject: &str,
    body_text: &str,
    body_html: Option<&str>,
    attachments: &[(String, String)],
) -> SecurityAnalysisReport {
    let mut tracking_pixels_detected = 0usize;
    let mut external_images_count = 0usize;
    let mut suspicious_links = Vec::new();
    let mut phishing_indicators = Vec::new();
    let mut suspicious_attachments = Vec::new();

    for (fname, ctype) in attachments {
        if let Some(finding) = inspect_attachment_security(fname, ctype, None) {
            suspicious_attachments.push(finding);
        }
    }

    if let Some(html) = body_html {
        let lower_html = html.to_ascii_lowercase();
        // Count remote <img> tags & 1x1 tracking pixels
        let mut search_idx = 0;
        while let Some(pos) = lower_html[search_idx..].find("<img") {
            let abs = search_idx + pos;
            if let Some(end) = lower_html[abs..].find('>') {
                let tag = &lower_html[abs..abs + end + 1];
                if tag.contains("http://") || tag.contains("https://") {
                    external_images_count += 1;
                }
                let is_tiny = (tag.contains("width=\"1\"")
                    || tag.contains("width='1'")
                    || tag.contains("width=1")
                    || tag.contains("width=\"0\"")
                    || tag.contains("width:1px"))
                    && (tag.contains("height=\"1\"")
                        || tag.contains("height='1'")
                        || tag.contains("height=1")
                        || tag.contains("height=\"0\"")
                        || tag.contains("height:1px"));
                if is_tiny || tag.contains("display:none") || tag.contains("visibility:hidden") {
                    tracking_pixels_detected += 1;
                }
                search_idx = abs + end + 1;
            } else {
                break;
            }
        }

        // Inspect <a href="..."> links
        let mut link_idx = 0;
        while let Some(pos) = lower_html[link_idx..].find("href=") {
            let abs = link_idx + pos + 5;
            let rest = &html[abs..];
            let (url, advance) = extract_quoted_attr(rest);
            if !url.is_empty() {
                check_url_suspicious(&url, None, &mut suspicious_links);
            }
            link_idx = abs + advance.max(1);
        }
    }

    // Check display name spoofing: e.g. display name looks like a different email address
    if let Some(at_pos) = sender_name.find('@') {
        if sender_name[..at_pos].chars().any(|c| c.is_alphanumeric())
            && !sender_name
                .to_ascii_lowercase()
                .contains(&sender_address.to_ascii_lowercase())
        {
            phishing_indicators.push(format!(
                "Sender display name '{}' contains an email address different from '{}'",
                sender_name, sender_address
            ));
        }
    }

    // Credential harvesting heuristics
    let combined = format!("{} {}", subject, body_text).to_ascii_lowercase();
    let urgency_terms = [
        "verify your account immediately",
        "account suspended",
        "urgent password reset",
        "confirm your banking",
        "wire transfer immediately",
        "unusual sign-in activity",
    ];
    let urgency_hits = urgency_terms
        .iter()
        .filter(|term| combined.contains(**term))
        .count();
    if urgency_hits > 0 && !suspicious_links.is_empty() {
        phishing_indicators.push(
            "Combines urgent credential/account action language with suspicious external links"
                .to_string(),
        );
    }

    let mut summary_warnings = Vec::new();
    if tracking_pixels_detected > 0 {
        summary_warnings.push(format!(
            "{tracking_pixels_detected} tracking pixel(s) detected"
        ));
    }
    if !suspicious_links.is_empty() {
        summary_warnings.push(format!(
            "{} suspicious link(s) detected",
            suspicious_links.len()
        ));
    }
    if !suspicious_attachments.is_empty() {
        summary_warnings.push(format!(
            "{} risky attachment(s) detected",
            suspicious_attachments.len()
        ));
    }
    for p in &phishing_indicators {
        summary_warnings.push(p.clone());
    }

    let risk_level = if !phishing_indicators.is_empty()
        || suspicious_attachments.iter().any(|a| a.severity == "high")
        || suspicious_links.len() >= 2
    {
        "high"
    } else if !suspicious_links.is_empty()
        || !suspicious_attachments.is_empty()
        || tracking_pixels_detected > 0
    {
        "caution"
    } else {
        "safe"
    };

    SecurityAnalysisReport {
        risk_level: risk_level.to_string(),
        tracking_pixels_detected,
        external_images_count,
        suspicious_links,
        suspicious_attachments,
        phishing_indicators,
        summary_warnings,
    }
}

fn extract_quoted_attr(s: &str) -> (String, usize) {
    let trimmed = s.trim_start();
    let offset = s.len() - trimmed.len();
    if let Some(quote) = trimmed.chars().next().filter(|c| *c == '"' || *c == '\'') {
        let inner = &trimmed[1..];
        if let Some(end) = inner.find(quote) {
            return (inner[..end].to_string(), offset + end + 2);
        }
    } else {
        let end = trimmed
            .find(|c: char| c.is_whitespace() || c == '>')
            .unwrap_or(trimmed.len());
        return (trimmed[..end].to_string(), offset + end);
    }
    (String::new(), 1)
}

fn check_url_suspicious(
    url: &str,
    display_text: Option<&str>,
    out: &mut Vec<SuspiciousLinkFinding>,
) {
    let lower = url.trim().to_ascii_lowercase();
    if lower.starts_with("javascript:")
        || lower.starts_with("vbscript:")
        || lower.starts_with("data:")
    {
        out.push(SuspiciousLinkFinding {
            url: url.to_string(),
            display_text: display_text.map(|s| s.to_string()),
            reason: "Dangerous script or data URI scheme".to_string(),
        });
        return;
    }
    if lower.starts_with("http://") {
        let host = lower
            .trim_start_matches("http://")
            .split('/')
            .next()
            .unwrap_or("");
        let host_no_port = host.split(':').next().unwrap_or("");
        if host_no_port.parse::<std::net::IpAddr>().is_ok() {
            out.push(SuspiciousLinkFinding {
                url: url.to_string(),
                display_text: display_text.map(|s| s.to_string()),
                reason: "Unencrypted HTTP link pointing directly to an IP address".to_string(),
            });
            return;
        }
    }
    if lower.contains("xn--") {
        out.push(SuspiciousLinkFinding {
            url: url.to_string(),
            display_text: display_text.map(|s| s.to_string()),
            reason: "Punycode/IDN domain (potential homograph lookalike)".to_string(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_secrets_and_detects_double_extension() {
        let redacted =
            redact_sensitive_text("Authorization: Bearer abc12345\nHost: imap.example.com");
        assert!(redacted.contains("[REDACTED]"));
        assert!(!redacted.contains("abc12345"));

        let finding =
            inspect_attachment_security("invoice.pdf.exe", "application/octet-stream", None);
        assert!(finding.is_some());
        assert_eq!(finding.unwrap().severity, "high");
    }
}
