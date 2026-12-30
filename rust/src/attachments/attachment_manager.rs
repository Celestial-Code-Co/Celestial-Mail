use crate::storage::cst_format::sha256_hex;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub struct AttachmentManager;

impl AttachmentManager {
    /// Sanitizes an arbitrary filename or path segment for Windows/local filesystem storage.
    pub fn sanitize_filename(raw: &str) -> String {
        let base = raw
            .rsplit(|c| c == '/' || c == '\\')
            .next()
            .unwrap_or("attachment")
            .trim();
        let cleaned: String = base
            .chars()
            .map(|c| {
                if c.is_control()
                    || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
                {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        let trimmed = cleaned.trim_matches(|c| c == '.' || c == ' ');
        if trimmed.is_empty() {
            "attachment".to_string()
        } else if trimmed.len() > 120 {
            trimmed.chars().take(120).collect()
        } else {
            trimmed.to_string()
        }
    }

    /// Sniffs MIME type from magic bytes and filename extension fallback.
    pub fn detect_mime_type(filename: &str, bytes: &[u8]) -> String {
        if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
            return "image/jpeg".to_string();
        }
        if bytes.len() >= 8 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n" {
            return "image/png".to_string();
        }
        if bytes.len() >= 6 && (&bytes[0..6] == b"GIF87a" || &bytes[0..6] == b"GIF89a") {
            return "image/gif".to_string();
        }
        if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
            return "image/webp".to_string();
        }
        if bytes.len() >= 4 && &bytes[0..4] == b"%PDF" {
            return "application/pdf".to_string();
        }
        if bytes.len() >= 4 && &bytes[0..4] == b"PK\x03\x04" {
            let lower = filename.to_ascii_lowercase();
            if lower.ends_with(".docx") {
                return "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
                    .to_string();
            }
            if lower.ends_with(".xlsx") {
                return "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
                    .to_string();
            }
            return "application/zip".to_string();
        }
        let lower = filename.to_ascii_lowercase();
        if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
            "image/jpeg".to_string()
        } else if lower.ends_with(".png") {
            "image/png".to_string()
        } else if lower.ends_with(".gif") {
            "image/gif".to_string()
        } else if lower.ends_with(".webp") {
            "image/webp".to_string()
        } else if lower.ends_with(".ics") {
            "text/calendar".to_string()
        } else if lower.ends_with(".pdf") {
            "application/pdf".to_string()
        } else if lower.ends_with(".txt") {
            "text/plain".to_string()
        } else {
            "application/octet-stream".to_string()
        }
    }

    /// Returns a canonical file extension for common detected MIME types (without leading dot).
    pub fn extension_for_mime(mime: &str) -> Option<&'static str> {
        match mime.trim().to_ascii_lowercase().as_str() {
            "image/jpeg" | "image/jpg" => Some("jpg"),
            "image/png" => Some("png"),
            "image/gif" => Some("gif"),
            "image/webp" => Some("webp"),
            "application/pdf" => Some("pdf"),
            "application/zip" => Some("zip"),
            "text/calendar" => Some("ics"),
            "text/plain" => Some("txt"),
            _ => None,
        }
    }

    /// Ensures a filename safely preserves its original valid extension, or appends one derived
    /// from the detected MIME type when missing (e.g., inline `cid_xxx` or extensionless images).
    pub fn ensure_filename_extension(filename: &str, content_type: &str) -> String {
        let base = Self::sanitize_filename(filename);
        let has_ext = base
            .rsplit_once('.')
            .map(|(stem, ext)| !stem.is_empty() && !ext.is_empty() && ext.len() <= 8)
            .unwrap_or(false);
        if has_ext {
            return base;
        }
        if let Some(ext) = Self::extension_for_mime(content_type) {
            format!("{base}.{ext}")
        } else {
            base
        }
    }

    /// Detects a strong magic-byte MIME signature when present, regardless of header claims.
    pub fn detect_magic_mime_type(bytes: &[u8]) -> Option<&'static str> {
        if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
            return Some("image/jpeg");
        }
        if bytes.len() >= 8 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n" {
            return Some("image/png");
        }
        if bytes.len() >= 6 && (&bytes[0..6] == b"GIF87a" || &bytes[0..6] == b"GIF89a") {
            return Some("image/gif");
        }
        if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
            return Some("image/webp");
        }
        if bytes.len() >= 4 && &bytes[0..4] == b"%PDF" {
            return Some("application/pdf");
        }
        None
    }

    /// Validates that an image or attachment payload is intact before marking persistence complete.
    pub fn validate_bytes(content_type: &str, bytes: &[u8]) -> Result<(), String> {
        if bytes.is_empty() {
            return Err("Attachment payload is empty".to_string());
        }
        let ct = content_type.to_ascii_lowercase();
        if ct == "image/jpeg" || ct == "image/jpg" {
            if !(bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF) {
                return Err("Invalid JPEG header".to_string());
            }
        } else if ct == "image/png" {
            if !(bytes.len() >= 8 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n") {
                return Err("Invalid PNG signature".to_string());
            }
        } else if ct == "image/gif" {
            if !(bytes.len() >= 6 && (&bytes[0..6] == b"GIF87a" || &bytes[0..6] == b"GIF89a")) {
                return Err("Invalid GIF signature".to_string());
            }
        } else if ct == "image/webp" {
            if !(bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP") {
                return Err("Invalid WebP signature".to_string());
            }
        }
        Ok(())
    }

    /// Atomically writes decoded attachment bytes into the structured directory:
    /// `<base_dir>/Attachments/<Account_ID>/<Incoming|Outgoing>/<short_msg>_<short_att>_<filename>`
    /// with flush + sync + SHA-256 readback verification.
    pub fn save_attachment_for_account(
        base_dir: &Path,
        account_id: &str,
        outgoing: bool,
        message_id: &str,
        attachment_id: &str,
        filename: &str,
        bytes: &[u8],
    ) -> Result<String, String> {
        let layout = crate::storage::layout::StorageLayout::new(base_dir);
        let dir = layout.account_attachments_dir(account_id, outgoing);
        let safe_msg: String = Self::sanitize_filename(message_id)
            .chars()
            .take(16)
            .collect();
        let safe_att: String = Self::sanitize_filename(attachment_id)
            .chars()
            .take(12)
            .collect();
        let safe_name = Self::sanitize_filename(filename);
        Self::save_attachment_to_dir(&dir, &format!("{safe_msg}_{safe_att}_{safe_name}"), bytes)
    }

    /// Atomically writes decoded attachment bytes to `<base_dir>/Attachments/<msg_id>/<att_id>_<filename>`
    /// with flush + sync + readback verification before returning the canonical saved local path.
    pub fn save_attachment(
        base_dir: &Path,
        message_id: &str,
        attachment_id: &str,
        filename: &str,
        bytes: &[u8],
    ) -> Result<String, String> {
        let safe_msg = Self::sanitize_filename(message_id);
        let safe_att = Self::sanitize_filename(attachment_id);
        let safe_name = Self::sanitize_filename(filename);
        let dir: PathBuf = base_dir.join("Attachments").join(safe_msg);
        let short_id: String = safe_att.chars().take(12).collect();
        Self::save_attachment_to_dir_mode(&dir, &format!("{short_id}_{safe_name}"), bytes, true)
    }

    /// High-throughput atomic attachment writer for bulk synchronization.
    /// Avoids per-file `fsync` stalls and duplicate full-file SHA-256 readbacks while preserving
    /// temp-file staging, length verification, and atomic rename.
    pub fn save_attachment_fast(
        base_dir: &Path,
        message_id: &str,
        attachment_id: &str,
        filename: &str,
        bytes: &[u8],
    ) -> Result<String, String> {
        let safe_msg = Self::sanitize_filename(message_id);
        let safe_att = Self::sanitize_filename(attachment_id);
        let safe_name = Self::sanitize_filename(filename);
        let dir: PathBuf = base_dir.join("Attachments").join(safe_msg);
        let short_id: String = safe_att.chars().take(12).collect();
        Self::save_attachment_to_dir_mode(&dir, &format!("{short_id}_{safe_name}"), bytes, false)
    }

    fn save_attachment_to_dir(
        dir: &Path,
        target_name: &str,
        bytes: &[u8],
    ) -> Result<String, String> {
        Self::save_attachment_to_dir_mode(dir, target_name, bytes, true)
    }

    fn save_attachment_to_dir_mode(
        dir: &Path,
        target_name: &str,
        bytes: &[u8],
        strict_sync_verify: bool,
    ) -> Result<String, String> {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("Failed to create attachments directory: {}", e))?;

        let target_path = dir.join(target_name);
        let expected_len = bytes.len() as u64;

        if target_path.is_file() {
            if let Ok(meta) = std::fs::metadata(&target_path) {
                if meta.len() == expected_len {
                    if let Ok(existing) = std::fs::read(&target_path) {
                        if existing == bytes {
                            return Ok(target_path.to_string_lossy().into_owned());
                        }
                    }
                }
            }
        }

        let tmp_path = dir.join(format!(".{}.tmp-{}", target_name, Uuid::new_v4().simple()));
        let safe_name = target_name;
        let write_res = (|| -> Result<(), String> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp_path)
                .map_err(|e| format!("Failed to stage attachment '{}': {}", safe_name, e))?;
            file.write_all(bytes)
                .and_then(|_| file.flush())
                .and_then(|_| {
                    if strict_sync_verify {
                        file.sync_all()
                    } else {
                        Ok(())
                    }
                })
                .map_err(|e| format!("Failed to write attachment '{}': {}", safe_name, e))?;
            Ok(())
        })();

        if let Err(err) = write_res {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(err);
        }

        if strict_sync_verify {
            let expected_hash = sha256_hex(bytes);
            let verified_bytes = std::fs::read(&tmp_path).map_err(|e| {
                let _ = std::fs::remove_file(&tmp_path);
                format!(
                    "Failed to verify persisted attachment '{}': {}",
                    safe_name, e
                )
            })?;
            if verified_bytes.len() != bytes.len() || sha256_hex(&verified_bytes) != expected_hash {
                let _ = std::fs::remove_file(&tmp_path);
                return Err(format!(
                    "Attachment '{}' failed post-write integrity check",
                    safe_name
                ));
            }
        } else {
            let actual_len = std::fs::metadata(&tmp_path)
                .map(|m| m.len())
                .unwrap_or(u64::MAX);
            if actual_len != expected_len {
                let _ = std::fs::remove_file(&tmp_path);
                return Err(format!(
                    "Attachment '{}' size mismatch after write (expected {}, got {})",
                    safe_name, expected_len, actual_len
                ));
            }
        }

        if target_path.exists() {
            let _ = std::fs::remove_file(&target_path);
        }
        std::fs::rename(&tmp_path, &target_path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp_path);
            format!("Failed to finalize attachment '{}': {}", safe_name, e)
        })?;

        Ok(target_path.to_string_lossy().into_owned())
    }

    pub fn verify_persisted_attachment(
        path: &Path,
        expected_size: u64,
        content_type: &str,
    ) -> Result<(), String> {
        if !path.is_file() {
            return Err("Attachment file is missing on disk".to_string());
        }
        let bytes = std::fs::read(path).map_err(|e| format!("Cannot read attachment: {e}"))?;
        if expected_size > 0 && bytes.len() as u64 != expected_size {
            return Err(format!(
                "Attachment size mismatch (expected {expected_size} bytes, found {})",
                bytes.len()
            ));
        }
        Self::validate_bytes(content_type, &bytes)
    }
}
