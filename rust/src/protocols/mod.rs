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
        assert!(is_loopback_host("LOCALHOST"));
        assert!(is_loopback_host("127.0.0.1"));
        assert!(is_loopback_host("127.0.0.2"));
        assert!(is_loopback_host("[::1]"));
        assert!(!is_loopback_host("mail.example.com"));
        assert!(!is_loopback_host("localhost.evil.com"));
        assert!(!is_loopback_host("127.0.0.1.nip.io"));
        assert!(!is_loopback_host("[::ffff:127.0.0.1]"));
        assert!(is_loopback_test_endpoint("127.0.0.1", 49_152));
        assert!(!is_loopback_test_endpoint("127.0.0.1", 1_143));
    }

    #[test]
    fn mime_attachment_downloads_preserve_exact_bytes_across_formats_and_encodings() {
        use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
        let tmp = std::env::temp_dir().join(format!(
            "celestial_mime_att_{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&tmp).unwrap();

        let png_bytes: Vec<u8> = vec![
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R', 0,
            0, 0, 2, 0, 0, 0, 2, 8, 2, 0, 0, 0, 0xFD, 0xD4, 0x9A, 0x73,
        ];
        let jpeg_bytes: Vec<u8> = vec![
            0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F', 0x00, 0xFF, 0xD9,
        ];
        let gif_bytes: Vec<u8> = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xFF\xFF\xFF!\xF9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00;".to_vec();
        let webp_bytes: Vec<u8> =
            b"RIFF\x14\x00\x00\x00WEBPVP8 \x08\x00\x00\x00\x30\x01\x00\x9D\x01\x2A\x01\x00"
                .to_vec();
        let qp_text = "Hello=20world=21=0D=0ASecond=20line=20with=20=3D=20sign";

        // Intentionally mislabel PNG as image/jpeg and omit extension on "photo".
        let raw = format!(
            "From: sender@example.org\r\n\
             To: user@example.org\r\n\
             Subject: Multi Image Attachment Test\r\n\
             MIME-Version: 1.0\r\n\
             Content-Type: multipart/mixed; boundary=\"B123\"\r\n\
             \r\n\
             --B123\r\n\
             Content-Type: text/plain; charset=utf-8\r\n\
             \r\n\
             See attached original images.\r\n\
             --B123\r\n\
             Content-Type: image/jpeg; name=\"photo\"\r\n\
             Content-Disposition: attachment; filename=\"photo\"\r\n\
             Content-Transfer-Encoding: base64\r\n\
             \r\n\
             {}\r\n\
             --B123\r\n\
             Content-Type: image/jpeg; name=\"orig.jpg\"\r\n\
             Content-Disposition: attachment; filename=\"orig.jpg\"\r\n\
             Content-Transfer-Encoding: base64\r\n\
             \r\n\
             {}\r\n\
             --B123\r\n\
             Content-Type: image/gif; name=\"anim.gif\"\r\n\
             Content-Disposition: attachment; filename=\"anim.gif\"\r\n\
             Content-Transfer-Encoding: base64\r\n\
             \r\n\
             {}\r\n\
             --B123\r\n\
             Content-Type: image/webp; name=\"pic.webp\"\r\n\
             Content-Disposition: attachment; filename=\"pic.webp\"\r\n\
             Content-Transfer-Encoding: base64\r\n\
             \r\n\
             {}\r\n\
             --B123\r\n\
             Content-Type: text/plain; name=\"notes.txt\"\r\n\
             Content-Disposition: attachment; filename=\"notes.txt\"\r\n\
             Content-Transfer-Encoding: quoted-printable\r\n\
             \r\n\
             {}\r\n\
             --B123--\r\n",
            B64.encode(&png_bytes),
            B64.encode(&jpeg_bytes),
            B64.encode(&gif_bytes),
            B64.encode(&webp_bytes),
            qp_text,
        );

        let parsed = super::parse_mime_bytes_with_options(
            raw.as_bytes(),
            "msg_multi_img",
            Some(&tmp),
            false,
        );
        assert_eq!(parsed.attachments.len(), 5);

        let a_png = parsed
            .attachments
            .iter()
            .find(|a| a.filename == "photo.png")
            .expect("mislabeled PNG must keep bytes and get .png");
        assert!(a_png.is_downloaded);
        assert_eq!(a_png.content_type, "image/png");
        assert_eq!(
            std::fs::read(a_png.local_path.as_ref().unwrap()).unwrap(),
            png_bytes
        );

        let a_jpg = parsed
            .attachments
            .iter()
            .find(|a| a.filename == "orig.jpg")
            .unwrap();
        assert_eq!(
            std::fs::read(a_jpg.local_path.as_ref().unwrap()).unwrap(),
            jpeg_bytes
        );

        let a_gif = parsed
            .attachments
            .iter()
            .find(|a| a.filename == "anim.gif")
            .unwrap();
        assert_eq!(
            std::fs::read(a_gif.local_path.as_ref().unwrap()).unwrap(),
            gif_bytes
        );

        let a_webp = parsed
            .attachments
            .iter()
            .find(|a| a.filename == "pic.webp")
            .unwrap();
        assert_eq!(
            std::fs::read(a_webp.local_path.as_ref().unwrap()).unwrap(),
            webp_bytes
        );

        let a_txt = parsed
            .attachments
            .iter()
            .find(|a| a.filename == "notes.txt")
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(a_txt.local_path.as_ref().unwrap()).unwrap(),
            "Hello world!\r\nSecond line with = sign"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn sync_interval_60_minutes_is_preserved_in_rust() {
        let cfg = crate::synchronization::performance::SyncPerformanceConfig {
            sync_interval_minutes: 60,
            ..Default::default()
        }
        .sanitize();
        assert_eq!(cfg.sync_interval_minutes, 60);
    }
}

/// Converts HTML email bodies to readable plain text when a text/plain part is absent.
/// Single-pass UTF-8-safe scan with inline HTML entity decoding (no full-body lowercase or replace copies).
pub fn html_to_plain_text(html: &str) -> String {
    #[inline]
    fn starts_with_ascii_ic(hay: &[u8], needle_lower: &[u8]) -> bool {
        hay.len() >= needle_lower.len()
            && hay[..needle_lower.len()].eq_ignore_ascii_case(needle_lower)
    }

    #[inline]
    fn push_newline(out: &mut String) {
        if !out.ends_with('\n') && !out.is_empty() {
            out.push('\n');
        }
    }

    let bytes = html.as_bytes();
    let len = bytes.len();
    let mut raw = String::with_capacity(len / 2);
    let mut in_tag = false;
    let mut skip_block = false;
    let mut i = 0;

    while i < len {
        if in_tag {
            match bytes[i..].iter().position(|&b| b == b'>') {
                Some(offset) => {
                    i += offset + 1;
                    in_tag = false;
                }
                None => break,
            }
            continue;
        }

        if bytes[i] == b'<' {
            let rest = &bytes[i..];
            if starts_with_ascii_ic(rest, b"<style") || starts_with_ascii_ic(rest, b"<script") {
                skip_block = true;
            } else if skip_block
                && (starts_with_ascii_ic(rest, b"</style>")
                    || starts_with_ascii_ic(rest, b"</script>"))
            {
                skip_block = false;
            } else if !skip_block
                && (starts_with_ascii_ic(rest, b"<br")
                    || starts_with_ascii_ic(rest, b"</p>")
                    || starts_with_ascii_ic(rest, b"</div>")
                    || starts_with_ascii_ic(rest, b"</tr>")
                    || starts_with_ascii_ic(rest, b"</li>"))
            {
                push_newline(&mut raw);
            }
            in_tag = true;
            i += 1;
            continue;
        }

        if skip_block {
            if let Some(offset) = bytes[i..].iter().position(|&b| b == b'<') {
                let tag_start = i + offset;
                let rest = &bytes[tag_start..];
                if starts_with_ascii_ic(rest, b"</style>")
                    || starts_with_ascii_ic(rest, b"</script>")
                {
                    skip_block = false;
                }
                in_tag = true;
                i = tag_start + 1;
            } else {
                break;
            }
            continue;
        }

        if bytes[i] == b'&' {
            let rest = &bytes[i..];
            if rest.starts_with(b"&nbsp;") {
                raw.push(' ');
                i += 6;
                continue;
            } else if rest.starts_with(b"&amp;") {
                raw.push('&');
                i += 5;
                continue;
            } else if rest.starts_with(b"&lt;") {
                raw.push('<');
                i += 4;
                continue;
            } else if rest.starts_with(b"&gt;") {
                raw.push('>');
                i += 4;
                continue;
            } else if rest.starts_with(b"&quot;") {
                raw.push('"');
                i += 6;
                continue;
            } else if rest.starts_with(b"&#39;") {
                raw.push('\'');
                i += 5;
                continue;
            }
            raw.push('&');
            i += 1;
            continue;
        }

        // Copy contiguous plain-text slice up to next '<' or '&' (both ASCII < 0x80, UTF-8 safe).
        let next_delim = bytes[i..]
            .iter()
            .position(|&b| b == b'<' || b == b'&')
            .unwrap_or(len - i);
        raw.push_str(&html[i..i + next_delim]);
        i += next_delim;
    }

    let mut out = String::with_capacity(raw.len());
    for line in raw.lines() {
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(trimmed);
        }
    }
    out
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
    parse_mime_bytes_with_options(raw_body, message_id, attachments_dir, true)
}

/// Parses RFC 822 / MIME bytes with explicit control over whether attachment payload bytes
/// are copied into memory when `attachments_dir` is `None`.
pub fn parse_mime_bytes_with_options(
    raw_body: &[u8],
    message_id: &str,
    attachments_dir: Option<&Path>,
    collect_payloads: bool,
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

    let mut snippet = String::with_capacity(128);
    let mut snippet_chars = 0usize;
    let mut truncated = false;
    for word in body_text.split_whitespace() {
        if snippet_chars > 0 {
            if snippet_chars >= 120 {
                truncated = true;
                break;
            }
            snippet.push(' ');
            snippet_chars += 1;
        }
        for ch in word.chars() {
            if snippet_chars >= 120 {
                truncated = true;
                break;
            }
            snippet.push(ch);
            snippet_chars += 1;
        }
        if truncated {
            break;
        }
    }
    if truncated {
        snippet.push('…');
    }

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
        let raw_filename = att
            .attachment_name()
            .map(|s| s.to_string())
            .or_else(|| cid.as_ref().map(|c| format!("cid_{c}")))
            .unwrap_or_else(|| "attachment".to_string());
        let parsed_ct = att
            .content_type()
            .map(|c| match c.subtype() {
                Some(sub) if !sub.is_empty() => {
                    format!("{}/{}", c.ctype(), sub).to_ascii_lowercase()
                }
                _ => c.ctype().to_ascii_lowercase(),
            })
            .unwrap_or_else(|| "application/octet-stream".to_string());
        // Trust magic bytes over potentially mislabeled Content-Type headers so valid PNG/JPEG/GIF/WebP
        // attachments are never silently discarded.
        let content_type =
            if let Some(magic_ct) = AttachmentManager::detect_magic_mime_type(contents) {
                if parsed_ct == "application/octet-stream"
                    || parsed_ct.starts_with("image")
                    || parsed_ct == "application"
                {
                    magic_ct.to_string()
                } else {
                    parsed_ct
                }
            } else if parsed_ct == "application/octet-stream" || parsed_ct == "application" {
                AttachmentManager::detect_mime_type(&raw_filename, contents)
            } else {
                parsed_ct
            };
        let filename = AttachmentManager::ensure_filename_extension(&raw_filename, &content_type);
        let size_bytes = contents.len() as u64;

        if let Some(base_dir) = attachments_dir {
            let mut local_path = None;
            let mut is_downloaded = false;
            let is_valid = !contents.is_empty()
                && (!content_type.starts_with("image/")
                    || AttachmentManager::detect_magic_mime_type(contents).is_some()
                    || AttachmentManager::validate_bytes(&content_type, contents).is_ok());
            if is_valid {
                if let Ok(saved_path) = AttachmentManager::save_attachment_fast(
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
            if collect_payloads {
                attachments.push(record.clone());
                attachment_payloads.push(ParsedAttachment {
                    record,
                    bytes: contents.to_vec(),
                });
            } else {
                attachments.push(record);
            }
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
