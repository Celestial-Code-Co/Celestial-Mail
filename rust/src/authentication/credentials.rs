use keyring::{Entry, Error as KeyringError};
use std::sync::MutexGuard;

const SERVICE_NAME: &str = "CelestialMail";
const RESERVED_OTA_PREFIX: &str = "ota_anchor_";
const MANIFEST_PREFIX: &str = "CELESTIAL_MAIL_CREDENTIAL_CHUNKS_V1:";

// Leave margin below Windows Credential Manager's 2560-byte (1280 UTF-16 code unit) blob limit.
const INLINE_SECRET_UTF16_LIMIT: usize = 1200;
const CHUNK_UTF16_LIMIT: usize = 900;
const MAX_CHUNK_COUNT: usize = 8192;
const MAX_SECRET_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
struct ChunkManifest {
    generation: String,
    chunk_count: usize,
    byte_len: usize,
}

enum CredentialReadError {
    Missing,
    Failed(String),
}

trait CredentialStore {
    fn get_password(&self, username: &str) -> Result<String, CredentialReadError>;
    fn set_password(&self, username: &str, secret: &str) -> Result<(), String>;
    fn delete_credential(&self, username: &str) -> Result<(), String>;
}

struct WindowsCredentialStore;

impl CredentialStore for WindowsCredentialStore {
    fn get_password(&self, username: &str) -> Result<String, CredentialReadError> {
        let entry = Entry::new(SERVICE_NAME, username)
            .map_err(|error| CredentialReadError::Failed(format!("Keyring init error: {error}")))?;
        entry.get_password().map_err(|error| match error {
            KeyringError::NoEntry => CredentialReadError::Missing,
            error => CredentialReadError::Failed(format!(
                "Failed to read secret from Windows Credential Manager: {error}"
            )),
        })
    }

    fn set_password(&self, username: &str, secret: &str) -> Result<(), String> {
        let entry = Entry::new(SERVICE_NAME, username)
            .map_err(|error| format!("Keyring init error: {error}"))?;
        entry.set_password(secret).map_err(|error| {
            format!("Failed to store secret in Windows Credential Manager: {error}")
        })
    }

    fn delete_credential(&self, username: &str) -> Result<(), String> {
        let entry = Entry::new(SERVICE_NAME, username)
            .map_err(|error| format!("Keyring init error: {error}"))?;
        match entry.delete_credential() {
            Ok(()) | Err(KeyringError::NoEntry) => Ok(()),
            Err(error) => Err(format!(
                "Failed to remove secret from Windows Credential Manager: {error}"
            )),
        }
    }
}

fn vault_lock() -> Result<MutexGuard<'static, ()>, String> {
    crate::updates::cross_process_lock::global_keyring_mutex()
        .lock()
        .map_err(|_| "Credential vault lock is poisoned".to_string())
}

fn reject_reserved_ota_key(account_id: &str) -> Result<(), String> {
    if account_id
        .trim_start()
        .to_ascii_lowercase()
        .starts_with(RESERVED_OTA_PREFIX)
    {
        return Err(
            "Refusing access to reserved OTA trust-store credential namespace.".to_string(),
        );
    }
    Ok(())
}

fn utf16_len(value: &str) -> usize {
    value.encode_utf16().count()
}

fn requires_chunking(secret: &str) -> bool {
    utf16_len(secret) > INLINE_SECRET_UTF16_LIMIT
}

fn split_secret(secret: &str) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut current_utf16_len = 0;

    for character in secret.chars() {
        let character_len = character.len_utf16();
        if current_utf16_len + character_len > CHUNK_UTF16_LIMIT && !current.is_empty() {
            chunks.push(std::mem::take(&mut current));
            current_utf16_len = 0;
        }
        current.push(character);
        current_utf16_len += character_len;
    }

    if !current.is_empty() {
        chunks.push(current);
    }

    chunks
}

fn encode_manifest(manifest: &ChunkManifest) -> String {
    format!(
        "{MANIFEST_PREFIX}{}:{}:{}",
        manifest.generation, manifest.chunk_count, manifest.byte_len
    )
}

fn parse_manifest(secret: &str) -> Result<Option<ChunkManifest>, String> {
    let Some(metadata) = secret.strip_prefix(MANIFEST_PREFIX) else {
        return Ok(None);
    };

    let mut parts = metadata.split(':');
    let generation = parts.next().unwrap_or_default();
    let chunk_count = parts
        .next()
        .and_then(|part| part.parse::<usize>().ok())
        .ok_or_else(|| "Stored credential chunk manifest is invalid".to_string())?;
    let byte_len = parts
        .next()
        .and_then(|part| part.parse::<usize>().ok())
        .ok_or_else(|| "Stored credential chunk manifest is invalid".to_string())?;

    if parts.next().is_some()
        || generation.len() != 32
        || !generation
            .chars()
            .all(|character| character.is_ascii_hexdigit())
        || chunk_count == 0
        || chunk_count > MAX_CHUNK_COUNT
        || byte_len == 0
        || byte_len > MAX_SECRET_BYTES
        || chunk_count > byte_len
    {
        return Err("Stored credential chunk manifest is invalid".to_string());
    }

    Ok(Some(ChunkManifest {
        generation: generation.to_ascii_lowercase(),
        chunk_count,
        byte_len,
    }))
}

fn chunk_entry_name(account_id: &str, generation: &str, index: usize) -> String {
    format!("{account_id}.celestial.oauth.{generation}.{index}")
}

fn read_manifest_for_replacement<S: CredentialStore>(
    store: &S,
    username: &str,
) -> Result<Option<ChunkManifest>, String> {
    match store.get_password(username) {
        Ok(secret) => parse_manifest(&secret),
        Err(CredentialReadError::Missing) => Ok(None),
        // Some Credential Manager configurations report a platform failure rather than
        // NoEntry for an unset target. The subsequent set_password call is authoritative;
        // if it also fails, it returns the write error without disturbing the old entry.
        Err(CredentialReadError::Failed(error)) => {
            tracing::warn!("Could not inspect prior credential before replacement: {error}");
            Ok(None)
        }
    }
}

fn remove_generation<S: CredentialStore>(
    store: &S,
    account_id: &str,
    manifest: &ChunkManifest,
) -> Result<(), String> {
    let mut first_error = None;

    for index in 0..manifest.chunk_count {
        let entry_name = chunk_entry_name(account_id, &manifest.generation, index);
        if let Err(error) = store.delete_credential(&entry_name) {
            first_error.get_or_insert(error);
        }
    }

    match first_error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

fn remove_generation_best_effort<S: CredentialStore>(
    store: &S,
    account_id: &str,
    manifest: &ChunkManifest,
) {
    if let Err(error) = remove_generation(store, account_id, manifest) {
        // The active credential has already been committed. Keep the operation
        // usable and report cleanup problems without logging secret material.
        tracing::warn!("Could not remove obsolete credential fragments: {error}");
    }
}

fn store_secret_with_store<S: CredentialStore>(
    store: &S,
    account_id: &str,
    secret: &str,
) -> Result<(), String> {
    if secret.len() > MAX_SECRET_BYTES {
        return Err("Credential secret exceeds the supported secure-storage size".to_string());
    }

    let previous_manifest = read_manifest_for_replacement(store, account_id)?;

    if !requires_chunking(secret) {
        store.set_password(account_id, secret)?;
        if let Some(previous_manifest) = previous_manifest {
            remove_generation_best_effort(store, account_id, &previous_manifest);
        }
        return Ok(());
    }

    let chunks = split_secret(secret);
    if chunks.len() > MAX_CHUNK_COUNT {
        return Err("Credential secret exceeds the supported secure-storage size".to_string());
    }

    let manifest = ChunkManifest {
        generation: uuid::Uuid::new_v4().simple().to_string(),
        chunk_count: chunks.len(),
        byte_len: secret.len(),
    };

    for (index, chunk) in chunks.iter().enumerate() {
        let entry_name = chunk_entry_name(account_id, &manifest.generation, index);
        if let Err(error) = store.set_password(&entry_name, chunk) {
            remove_generation_best_effort(store, account_id, &manifest);
            return Err(format!(
                "Failed to store encrypted credential fragment: {error}"
            ));
        }
    }

    if let Err(error) = store.set_password(account_id, &encode_manifest(&manifest)) {
        remove_generation_best_effort(store, account_id, &manifest);
        return Err(format!("Failed to commit credential manifest: {error}"));
    }

    if let Some(previous_manifest) = previous_manifest {
        remove_generation_best_effort(store, account_id, &previous_manifest);
    }

    Ok(())
}

fn get_secret_opt_with_store<S: CredentialStore>(
    store: &S,
    account_id: &str,
) -> Result<Option<String>, String> {
    let stored = match store.get_password(account_id) {
        Ok(value) => value,
        Err(CredentialReadError::Missing) => return Ok(None),
        Err(CredentialReadError::Failed(error)) => return Err(error),
    };
    let Some(manifest) = parse_manifest(&stored)? else {
        return Ok(Some(stored));
    };

    let mut secret = String::with_capacity(manifest.byte_len);
    for index in 0..manifest.chunk_count {
        let entry_name = chunk_entry_name(account_id, &manifest.generation, index);
        let chunk = store
            .get_password(&entry_name)
            .map_err(|error| match error {
                CredentialReadError::Missing => {
                    "Stored credential fragments are incomplete or invalid".to_string()
                }
                CredentialReadError::Failed(error) => error,
            })?;

        if chunk.is_empty()
            || utf16_len(&chunk) > CHUNK_UTF16_LIMIT
            || secret.len().saturating_add(chunk.len()) > manifest.byte_len
        {
            return Err("Stored credential fragments are incomplete or invalid".to_string());
        }
        secret.push_str(&chunk);
    }

    if secret.len() != manifest.byte_len {
        return Err("Stored credential fragments are incomplete or invalid".to_string());
    }

    Ok(Some(secret))
}

fn get_secret_with_store<S: CredentialStore>(
    store: &S,
    account_id: &str,
) -> Result<String, String> {
    get_secret_opt_with_store(store, account_id)?.ok_or_else(|| {
        "Failed to read secret from Windows Credential Manager: No matching entry found".to_string()
    })
}

fn delete_secret_with_store<S: CredentialStore>(store: &S, account_id: &str) -> Result<(), String> {
    let manifest = match store.get_password(account_id) {
        Ok(secret) => match parse_manifest(&secret) {
            Ok(manifest) => manifest,
            Err(error) => {
                tracing::warn!("Could not inspect credential fragments during deletion: {error}");
                None
            }
        },
        Err(CredentialReadError::Missing) => None,
        Err(CredentialReadError::Failed(error)) => {
            tracing::warn!("Could not inspect credential before deletion: {error}");
            None
        }
    };
    if let Some(manifest) = manifest {
        remove_generation_best_effort(store, account_id, &manifest);
    }
    // Preserve the existing idempotent deletion behavior: account removal has historically
    // ignored missing or inaccessible Credential Manager entries.
    let _ = store.delete_credential(account_id);
    Ok(())
}

pub struct CredentialVault;

impl CredentialVault {
    /// Securely stores a password or OAuth token bundle using Windows Credential Manager.
    /// Small secrets retain the existing single-entry format. Large secrets are split into
    /// independently DPAPI-protected entries, with the primary entry switched last.
    pub fn store_secret(account_id: &str, secret: &str) -> Result<(), String> {
        reject_reserved_ota_key(account_id)?;
        let _guard = vault_lock()?;
        store_secret_with_store(&WindowsCredentialStore, account_id, secret)
    }

    /// Retrieves a stored password or reconstructs a chunked OAuth token bundle.
    /// Existing single-entry credentials are returned unchanged for compatibility.
    pub fn get_secret(account_id: &str) -> Result<String, String> {
        reject_reserved_ota_key(account_id)?;
        let _guard = vault_lock()?;
        get_secret_with_store(&WindowsCredentialStore, account_id)
    }

    /// Distinguishes an absent credential (`Ok(None)`) from a real platform error (`Err`).
    pub fn get_secret_opt(account_id: &str) -> Result<Option<String>, String> {
        reject_reserved_ota_key(account_id)?;
        let _guard = vault_lock()?;
        get_secret_opt_with_store(&WindowsCredentialStore, account_id)
    }

    /// Removes a stored secret and its active encrypted fragments when an account is deleted.
    pub fn delete_secret(account_id: &str) -> Result<(), String> {
        reject_reserved_ota_key(account_id)?;
        let _guard = vault_lock()?;
        delete_secret_with_store(&WindowsCredentialStore, account_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[derive(Default)]
    struct MemoryCredentialStore(Mutex<HashMap<String, String>>);

    impl CredentialStore for MemoryCredentialStore {
        fn get_password(&self, username: &str) -> Result<String, CredentialReadError> {
            self.0
                .lock()
                .unwrap()
                .get(username)
                .cloned()
                .ok_or(CredentialReadError::Missing)
        }

        fn set_password(&self, username: &str, secret: &str) -> Result<(), String> {
            // Mirror keyring's Windows CRED_MAX_CREDENTIAL_BLOB_SIZE (2560 bytes = 1280 UTF-16 code units) check.
            if utf16_len(secret) * 2 > 2560 {
                return Err(
                    "Attribute 'password encoded as UTF-16' is longer than platform limit of 2560 chars"
                        .to_string(),
                );
            }
            self.0
                .lock()
                .map_err(|_| "Test credential store lock is poisoned".to_string())?
                .insert(username.to_string(), secret.to_string());
            Ok(())
        }

        fn delete_credential(&self, username: &str) -> Result<(), String> {
            self.0
                .lock()
                .map_err(|_| "Test credential store lock is poisoned".to_string())?
                .remove(username);
            Ok(())
        }
    }

    #[test]
    fn chunking_preserves_unicode_and_respects_windows_limit() {
        let secret = format!(
            "{}{}{}",
            "x".repeat(1799),
            "🛰️".repeat(950),
            "尾".repeat(1200)
        );
        let chunks = split_secret(&secret);

        assert!(chunks.len() > 1);
        assert!(chunks
            .iter()
            .all(|chunk| utf16_len(chunk) <= CHUNK_UTF16_LIMIT));
        assert_eq!(chunks.concat(), secret);
    }

    #[test]
    fn manifest_round_trips_and_rejects_invalid_metadata() {
        let manifest = ChunkManifest {
            generation: "0123456789abcdef0123456789abcdef".to_string(),
            chunk_count: 3,
            byte_len: 4500,
        };
        let encoded = encode_manifest(&manifest);

        assert_eq!(parse_manifest(&encoded).unwrap(), Some(manifest));
        assert_eq!(parse_manifest("ordinary-password").unwrap(), None);
        assert!(parse_manifest(&format!("{MANIFEST_PREFIX}broken")).is_err());
    }

    #[test]
    fn only_secrets_over_inline_utf16_limit_are_chunked() {
        assert!(!requires_chunking(&"g".repeat(INLINE_SECRET_UTF16_LIMIT)));
        assert!(requires_chunking(
            &"g".repeat(INLINE_SECRET_UTF16_LIMIT + 1)
        ));
        assert!(requires_chunking(
            &"🛰".repeat(INLINE_SECRET_UTF16_LIMIT / 2 + 1)
        ));
    }

    #[test]
    fn large_oauth_credentials_round_trip_and_rotate_without_losing_legacy_entries() {
        let store = MemoryCredentialStore::default();
        let account_id = "acc_test_large_oauth";

        // Existing short Google credentials keep their legacy inline representation.
        store
            .set_password(account_id, "google-app-password")
            .unwrap();
        assert_eq!(
            get_secret_with_store(&store, account_id).unwrap(),
            "google-app-password"
        );

        let initial_json = serde_json::json!({
            "access_token": "microsoft-access-token-".repeat(180),
            "refresh_token": "microsoft-refresh-token-".repeat(120),
            "token_endpoint": "https://login.microsoftonline.com/common/oauth2/v2.0/token",
            "client_id": "test-microsoft-client",
            "expires_at": 1_800_000_000_i64,
        })
        .to_string();
        assert!(utf16_len(&initial_json) > 2560);

        // This is the JSON value written after the initial OAuth callback.
        store_secret_with_store(&store, account_id, &initial_json).unwrap();
        assert_eq!(
            get_secret_with_store(&store, account_id).unwrap(),
            initial_json
        );
        let stored_entries = store.0.lock().unwrap();
        assert!(stored_entries[account_id].starts_with(MANIFEST_PREFIX));
        assert!(!stored_entries.values().any(|value| value == &initial_json));
        let first_generation_count = stored_entries.len();
        assert!(first_generation_count > 1);
        drop(stored_entries);

        let rotated_json = serde_json::json!({
            "access_token": "rotated-access-token-".repeat(170),
            "refresh_token": "rotated-refresh-token-".repeat(115),
            "token_endpoint": "https://login.microsoftonline.com/common/oauth2/v2.0/token",
            "client_id": "test-microsoft-client",
            "expires_at": 1_800_003_600_i64,
        })
        .to_string();
        store_secret_with_store(&store, account_id, &rotated_json).unwrap();
        assert_eq!(
            get_secret_with_store(&store, account_id).unwrap(),
            rotated_json
        );
        assert_eq!(
            store.0.lock().unwrap().len(),
            1 + split_secret(&rotated_json).len(),
            "rotation should clean the prior encrypted generation"
        );

        // Secrets between 1281 and 2400 UTF-16 code units exceed Windows's 2560-byte blob limit
        // and must also be chunked.
        let medium_secret = "m".repeat(1500);
        store_secret_with_store(&store, account_id, &medium_secret).unwrap();
        assert_eq!(
            get_secret_with_store(&store, account_id).unwrap(),
            medium_secret
        );

        store_secret_with_store(&store, account_id, "short-rotated-secret").unwrap();
        assert_eq!(
            get_secret_with_store(&store, account_id).unwrap(),
            "short-rotated-secret"
        );
        assert_eq!(store.0.lock().unwrap().len(), 1);
        delete_secret_with_store(&store, account_id).unwrap();
        assert!(store.0.lock().unwrap().is_empty());
    }
}
