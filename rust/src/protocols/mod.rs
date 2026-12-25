pub mod imap;
pub mod pop3;
pub mod smtp;

use std::net::IpAddr;

pub(crate) fn validate_endpoint(host: &str, port: u16, protocol: &str) -> Result<(), String> {
    let host = host.trim();
    if host.is_empty() {
        return Err(format!("{protocol} server host is required"));
    }
    if host.chars().any(char::is_whitespace) || host.contains("://") || host.contains('/') {
        return Err(format!(
            "{protocol} server host must be a hostname or IP address"
        ));
    }
    if port == 0 {
        return Err(format!(
            "{protocol} server port must be between 1 and 65535"
        ));
    }
    Ok(())
}

pub(crate) fn is_loopback_host(host: &str) -> bool {
    let host = host.trim();
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }

    let unwrapped = host
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(host);
    unwrapped
        .parse::<IpAddr>()
        .map(|address| address.is_loopback())
        .unwrap_or(false)
}

pub(crate) fn is_loopback_test_endpoint(host: &str, port: u16) -> bool {
    is_loopback_host(host) && port >= 49_152
}

use crate::attachments::attachment_manager::AttachmentManager;
use crate::storage::models::AttachmentRecord;
use mail_parser::MimeHeaders;
use std::path::Path;
use uuid::Uuid;

pub fn persist_attachments(
    base_dir: &Path,
    message_id: &str,
    payloads: Vec<ParsedAttachment>,
) -> Vec<AttachmentRecord> {
    payloads
        .into_iter()
        .map(|p| {
            let mut rec = p.record;
            if let Ok(saved_path) = AttachmentManager::save_attachment(
                base_dir,
                message_id,
                &rec.id,
                &rec.filename,
                &p.bytes,
            ) {
                rec.local_path = Some(saved_path);
                rec.is_downloaded = true;
            }
            rec
        })
        .collect()
}

pub struct ParsedAttachment {
    pub record: AttachmentRecord,
    pub bytes: Vec<u8>,
}

pub struct ParsedEmailContent {
    pub subject: String,
    pub sender_name: String,
    pub sender_address: String,
    pub to_recipients: Vec<String>,
    pub cc_recipients: Vec<String>,
    pub bcc_recipients: Vec<String>,
    pub body_text: String,
    pub body_html: Option<String>,
    pub snippet: String,
    pub date_millis: Option<i64>,
    pub attachments: Vec<AttachmentRecord>,
    pub attachment_payloads: Vec<ParsedAttachment>,
    pub cid_attachments: Vec<(String, String)>, // (attachment_id, content_id)
}

#[cfg(test)]
mod endpoint_tests {
    use super::{is_loopback_host, is_loopback_test_endpoint, validate_endpoint};

    #[test]
    fn endpoint_validation_rejects_missing_hosts_and_zero_ports() {
        assert!(validate_endpoint("", 993, "IMAP").is_err());
        assert!(validate_endpoint("imap.example.com", 0, "IMAP").is_err());
        assert!(validate_endpoint("https://imap.example.com", 993, "IMAP").is_err());
        assert!(validate_endpoint("imap.example.com", 993, "IMAP").is_ok());
    }

    #[test]
    fn loopback_detection_handles_hostnames_and_ip_addresses() {
        assert!(is_loopback_host("localhost"));
        assert!(is_loopback_host("127.0.0.1"));
        assert!(is_loopback_host("[::1]"));
        assert!(!is_loopback_host("mail.example.com"));
        assert!(is_loopback_test_endpoint("127.0.0.1", 49_152));
        assert!(!is_loopback_test_endpoint("127.0.0.1", 1_143));
    }
}

/// Converts HTML email bodies to readable plain text when a text/plain part is absent.
pub fn html_to_plain_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 2);
    let mut in_tag = false;
    let mut skip_block = false;
    let lower = html.to_lowercase();
    let bytes = html.as_bytes();
    let lower_bytes = lower.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if !in_tag && lower_bytes[i..].starts_with(b"<style") {
            skip_block = true;
            in_tag = true;
        } else if !in_tag && lower_bytes[i..].starts_with(b"<script") {
            skip_block = true;
            in_tag = true;
        } else if skip_block
            && (lower_bytes[i..].starts_with(b"</style>")
                || lower_bytes[i..].starts_with(b"</script>"))
        {
            skip_block = false;
            in_tag = true;
        }

        let ch = html[i..].chars().next().unwrap();
        let ch_len = ch.len_utf8();

        if ch == '<' {
            if !skip_block
                && (lower_bytes[i..].starts_with(b"<br")
                    || lower_bytes[i..].starts_with(b"</p>")
                    || lower_bytes[i..].starts_with(b"</div>")
                    || lower_bytes[i..].starts_with(b"</tr>")
                    || lower_bytes[i..].starts_with(b"</li>"))
            {
                if !out.ends_with('\n') {
                    out.push('\n');
                }
            }
            in_tag = true;
        } else if ch == '>' {
            in_tag = false;
        } else if !in_tag && !skip_block {
            out.push(ch);
        }

        i += ch_len;
    }

    let decoded = out
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'");

    decoded
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Shared RFC 822 / MIME message parser for IMAP and POP3.
pub fn parse_mime_bytes(raw_body: &[u8], message_id: &str) -> ParsedEmailContent {
    parse_mime_bytes_with_dir(raw_body, message_id, None)
}

/// Parses RFC 822 / MIME bytes and, when `attachments_dir` is provided, writes attachment
/// slices directly to disk without copying payload buffers into memory.
pub fn parse_mime_bytes_with_dir(
    raw_body: &[u8],
    message_id: &str,
    attachments_dir: Option<&Path>,
) -> ParsedEmailContent {
    let parser = mail_parser::MessageParser::default();
    let Some(m) = parser.parse(raw_body) else {
        return ParsedEmailContent {
            subject: "Unparsed message".to_string(),
            sender_name: "Unknown sender".to_string(),
            sender_address: String::new(),
            to_recipients: Vec::new(),
            cc_recipients: Vec::new(),
            bcc_recipients: Vec::new(),
            body_text: String::new(),
            body_html: None,
            snippet: String::new(),
            date_millis: None,
            attachments: Vec::new(),
            attachment_payloads: Vec::new(),
            cid_attachments: Vec::new(),
        };
    };

    let subject = m
        .subject()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("(No subject)")
        .to_string();

    let sender_address = m
        .from()
        .and_then(|f| f.first())
        .and_then(|a| a.address())
        .unwrap_or("")
        .to_string();

    let sender_name = m
        .from()
        .and_then(|f| f.first())
        .and_then(|a| a.name())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or(if sender_address.is_empty() {
            "Unknown sender"
        } else {
            &sender_address
        })
        .to_string();

    let body_html = m.body_html(0).map(|h| h.to_string());
    let raw_text = m.body_text(0).unwrap_or_default().to_string();
    let body_text = if raw_text.trim().is_empty() {
        body_html
            .as_deref()
            .map(html_to_plain_text)
            .unwrap_or_default()
    } else {
        raw_text
    };

    let to_recipients = m
        .to()
        .map(|addrs| {
            addrs
                .iter()
                .filter_map(|a| a.address())
                .map(|s| s.to_string())
                .collect()
        })
        .unwrap_or_default();
    let cc_recipients = m
        .cc()
        .map(|addrs| {
            addrs
                .iter()
                .filter_map(|a| a.address())
                .map(|s| s.to_string())
                .collect()
        })
        .unwrap_or_default();
    let bcc_recipients = m
        .bcc()
        .map(|addrs| {
            addrs
                .iter()
                .filter_map(|a| a.address())
                .map(|s| s.to_string())
                .collect()
        })
        .unwrap_or_default();

    let single_line: String = body_text.split_whitespace().collect::<Vec<_>>().join(" ");
    let snippet = if single_line.chars().count() > 120 {
        format!("{}…", single_line.chars().take(120).collect::<String>())
    } else {
        single_line
    };

    let date_millis = m.date().map(|d| d.to_timestamp() * 1000);

    let mut attachments = Vec::new();
    let mut attachment_payloads = Vec::new();
    let mut cid_attachments = Vec::new();
    for att in m.attachments() {
        let contents = att.contents();
        let att_id = format!("att_{}", Uuid::new_v4().simple());
        let cid = att
            .content_id()
            .map(|s| s.trim_matches(|c| c == '<' || c == '>').to_string())
            .filter(|s| !s.is_empty());
        if let Some(ref clean_cid) = cid {
            cid_attachments.push((att_id.clone(), clean_cid.clone()));
        }
        let filename = att
            .attachment_name()
            .map(|s| s.to_string())
            .or_else(|| cid.as_ref().map(|c| format!("cid_{c}")))
            .unwrap_or_else(|| "attachment".to_string());
        let parsed_ct = att
            .content_type()
            .map(|c| c.ctype().to_string())
            .unwrap_or_else(|| "application/octet-stream".to_string());
        let content_type = if parsed_ct == "application/octet-stream" {
            AttachmentManager::detect_mime_type(&filename, contents)
        } else {
            parsed_ct
        };
        let size_bytes = contents.len() as u64;

        if let Some(base_dir) = attachments_dir {
            let mut local_path = None;
            let mut is_downloaded = false;
            let is_valid = !content_type.starts_with("image/")
                || AttachmentManager::validate_bytes(&content_type, contents).is_ok();
            if is_valid {
                if let Ok(saved_path) = AttachmentManager::save_attachment(
                    base_dir, message_id, &att_id, &filename, contents,
                ) {
                    local_path = Some(saved_path);
                    is_downloaded = true;
                }
            }
            attachments.push(AttachmentRecord {
                id: att_id,
                message_id: message_id.to_string(),
                filename,
                content_type,
                size_bytes,
                local_path,
                is_downloaded,
            });
        } else {
            let record = AttachmentRecord {
                id: att_id,
                message_id: message_id.to_string(),
                filename,
                content_type,
                size_bytes,
                local_path: None,
                is_downloaded: false,
            };
            attachments.push(record.clone());
            attachment_payloads.push(ParsedAttachment {
                record,
                bytes: contents.to_vec(),
            });
        }
    }

    ParsedEmailContent {
        subject,
        sender_name,
        sender_address,
        to_recipients,
        cc_recipients,
        bcc_recipients,
        body_text,
        body_html,
        snippet,
        date_millis,
        attachments,
        attachment_payloads,
        cid_attachments,
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MimeExtraMetadata {
    pub message_id_hdr: Option<String>,
    pub in_reply_to: Option<String>,
    pub list_id: Option<String>,
    pub spam_status: String,
    pub raw_headers: String,
    pub cid_filenames: Vec<(String, String)>, // (cid, filename)
}

pub fn extract_mime_extra_metadata(raw_body: &[u8]) -> MimeExtraMetadata {
    let raw_text = String::from_utf8_lossy(raw_body);
    let headers_part = raw_text
        .split("\r\n\r\n")
        .next()
        .or_else(|| raw_text.split("\n\n").next())
        .unwrap_or("");
    let raw_headers: String = headers_part.chars().take(32_768).collect();

    let parser = mail_parser::MessageParser::default();
    let Some(m) = parser.parse(raw_body) else {
        return MimeExtraMetadata {
            message_id_hdr: None,
            in_reply_to: None,
            list_id: None,
            spam_status: "clean".to_string(),
            raw_headers,
            cid_filenames: Vec::new(),
        };
    };

    let message_id_hdr = m.message_id().map(|s| s.to_string());
    let in_reply_to = m.in_reply_to().as_text().map(|s| s.to_string());
    let mut list_id = None;
    let mut spam_status = "clean".to_string();
    for line in raw_headers.lines() {
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("list-id:") {
            list_id = Some(line[8..].trim().to_string());
        } else if lower.starts_with("x-spam-flag:") && lower.contains("yes") {
            spam_status = "spam".to_string();
        } else if lower.starts_with("x-spam-status:") && lower.contains("yes") {
            spam_status = "spam".to_string();
        }
    }

    let mut cid_filenames = Vec::new();
    for att in m.attachments() {
        if let Some(cid) = att.content_id() {
            let clean_cid = cid.trim_matches(|c| c == '<' || c == '>').to_string();
            if !clean_cid.is_empty() {
                let fname = att
                    .attachment_name()
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| format!("cid_{clean_cid}"));
                cid_filenames.push((clean_cid, fname));
            }
        }
    }

    MimeExtraMetadata {
        message_id_hdr,
        in_reply_to,
        list_id,
        spam_status,
        raw_headers,
        cid_filenames,
    }
}
