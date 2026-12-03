use std::path::{Path, PathBuf};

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

    /// Writes decoded attachment bytes to `<base_dir>/Attachments/<msg_id>/<att_id>_<filename>`
    /// and returns the canonical saved local path.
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
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("Failed to create attachments directory: {}", e))?;

        let short_id: String = safe_att.chars().take(12).collect();
        let target_path = dir.join(format!("{}_{}", short_id, safe_name));
        std::fs::write(&target_path, bytes)
            .map_err(|e| format!("Failed to write attachment '{}': {}", safe_name, e))?;

        Ok(target_path.to_string_lossy().into_owned())
    }
}
