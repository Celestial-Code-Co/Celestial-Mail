//! Stateful serverless OTA Update Manager.
//! Stores update metadata strictly under `<storage_dir>/Updates/state.json` (never modifies user mail DB,
//! encryption keys, accounts, or `.cst` containers).
//!
//! Security & integrity architecture:
//! - Atomic file writes (`temp -> flush -> sync_all -> rename`) prevent torn/partial files on crash
//!   (they do NOT by themselves stop malicious local modification!).
//! - Independent trust boundary via [`AnchorTrustStore`]: on Windows, `KeyringAnchorTrustStore`
//!   stores BOTH a random 32-byte HMAC-SHA256 key AND a mirrored monotonic high-water replay floor
//!   (plus consumed recovery authorization nonces) inside Windows Credential Manager (DPAPI) —
//!   NEVER beside `state.json` or `.replay_anchor.json`.
//! - When the OS vault is available (`anchor_protection_mode == "os_vault_hmac"`):
//!   - `.replay_anchor.json` is authenticated as `celestial-anchor-v1` (HMAC-SHA256 over exact
//!     base64 payload bytes); tampering with sequence, version, build, or downgrading to legacy
//!     unauthenticated JSON triggers immediate fail-closed `state_corrupted` + `recovery_required`.
//!   - Simultaneously modifying BOTH `state.json` and `.replay_anchor.json` (or deleting all local
//!     files) is STILL detected and blocked against the independent OS-vault replay floor.
//! - On platforms or sandboxes where the OS vault backend is unavailable, no key is ever written
//!   next to the files; `anchor_protection_mode` honestly reports `"unauthenticated_local"`.
//! - Cross-file deletion checks detect missing `.initialized` with remaining anchor/state, missing
//!   `.replay_anchor.json` with remaining state, and missing `state.json` with prior markers.
//! - Explicit recovery (`authorize_state_recovery`) requires acknowledgement, reason, a unique
//!   non-replayed `authorization_id`, preserves all quarantined files, rejects lowered or
//!   artificially extreme floors, and clearly records `"signed_manifest"` vs `"external_trusted_floor"`.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
#[cfg(unix)]
use std::fs::File;
use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use serde::{Deserialize, Serialize};

use crate::updates::cross_process_lock::{
    acquire_tx_lock, acquire_vault_lock, canonicalize_for_lock_identity, clamp_lock_timeout,
    global_keyring_mutex, run_with_tx_lock_async, DownloadLease, OtaTxContext,
    DEFAULT_DOWNLOAD_LOCK_TIMEOUT, DEFAULT_TX_LOCK_TIMEOUT, DEFAULT_VAULT_LOCK_TIMEOUT,
};

use crate::updates::crypto::{
    constant_time_eq, parse_ed25519_signature_hex, random_bytes_32, sha256_bytes, sha256_file_hex,
    verify_ed25519, verify_hmac_sha256_hex,
};
use crate::updates::fs_safety::{
    ensure_dir_no_reparse, is_contained_file_no_reparse, open_regular_file_read_no_reparse,
    open_regular_file_read_no_reparse_optional, verify_dir_no_reparse, verify_file_no_reparse,
};
use crate::updates::http::{download_file_resumable_with_async_etag, fetch_manifest_bytes};
use crate::updates::installer::{
    clear_install_status, launch_verified_install, read_install_status,
    validate_install_compatibility, verify_staged_package, InstallPlan,
};
use crate::updates::manifest::{
    cmp_version_with_build, current_arch, current_os, default_revoked_key_ids,
    default_trusted_key_config_error, default_trusted_public_keys, parse_semver_strict,
    select_best_asset, validate_safe_filename, verify_and_decode_manifest_ctx,
    ManifestValidationContext, UpdateAsset, UpdateChannel, UpdateManifest, APP_BUILD_NUMBER,
    APP_VERSION, DEFAULT_MANIFEST_BASE_URL, RUST_ENGINE_VERSION,
};

use crate::updates::recovery_protocol::{
    apply_channel_delta, build_channel_delta, build_deterministic_anchor_from_vault_floor,
    channel_maps_from_floors, compute_entry_hash_bytes, compute_recovery_binding_hash_v2_bytes,
    compute_recovery_id_hash_bytes, compute_vault_key_id, compute_vault_key_id_hex,
    decode_canonical_b64_std, is_valid_sha256_hex_anycase, last_entry_hash_or_zero,
    normalize_semver_canonical, parse_sha256_hex_anycase, parse_sha256_hex_lower,
    reconstruct_pending_target_ledger, seal_recovery_ledger_v2, seal_replay_anchor_v2,
    validate_auth_id, validate_channel_floor_map, validate_reason, verify_key_id_matches,
    verify_recovery_ledger_v2_bytes, verify_replay_anchor_v2_bytes, AuthState, ChannelDelta,
    ChannelFloor, LedgerMigrationMeta, MigrationOrigin, PendingMode, PendingRecoveryTx,
    PendingTxKind, PendingTxState, RecoveryEntryMode, RecoveryLedgerEntryV2, RecoveryLedgerV2,
    ReplayAnchorV2, SealedLedgerV2, VaultFloorV2, VaultKeyState, ANCHOR_ENVELOPE_FORMAT_V1,
    ANCHOR_ENVELOPE_FORMAT_V2, MAX_ANCHOR_FILE_BYTES, MAX_CHANNELS, MAX_CONSUMED_RECOVERY_IDS,
    MAX_MANUAL_INITIAL_SEQUENCE, MAX_MANUAL_SEQUENCE_STEP, MAX_RECOVERY_CHANNEL_MAP_INPUT,
    MAX_RECOVERY_LEDGER_BYTES, MAX_RECOVERY_LEDGER_ENTRIES, MAX_RECOVERY_MANIFEST_BYTES,
    MAX_STATE_FILE_BYTES, MAX_VAULT_FLOOR_UTF16_BYTES, RECOVERY_LEDGER_FORMAT_V1,
    RECOVERY_LEDGER_FORMAT_V2, ZERO_HASH_32, ZERO_HASH_HEX,
};

const STATE_FILE_NAME: &str = "state.json";
const INITIALIZED_SENTINEL_NAME: &str = ".initialized";
const REPLAY_ANCHOR_NAME: &str = ".replay_anchor.json";
const RECOVERY_LEDGER_NAME: &str = ".recovery_ledger.json";
const RECOVERY_LEDGER_STAGED_NAME: &str = ".recovery_ledger.json.staged";
const KEYRING_SERVICE_NAME: &str = "CelestialMail";
/// Prefix used by `AnchorTrustStore` implementations to distinguish corrupted/ambiguous stored
/// secrets (must fail closed as `vault_corrupted`) from unreachable/locked vault services.
pub const VAULT_CORRUPTED_PREFIX: &str = "VAULT_SECRET_CORRUPTED:";

/// Independent trust boundary storing the replay-anchor HMAC key and mirrored monotonic floor
/// outside `<storage_dir>/Updates/`. Never stores keys beside the files they authenticate.
pub trait AnchorTrustStore: Send + Sync {
    fn mode_label(&self) -> &'static str;
    fn backend_label(&self) -> &'static str {
        "custom_store"
    }
    fn load_key(&self, namespace: &str) -> Result<Option<[u8; 32]>, String>;
    fn store_key(&self, namespace: &str, key: &[u8; 32]) -> Result<(), String>;
    fn load_floor(&self, namespace: &str) -> Result<Option<String>, String>;
    fn store_floor(&self, namespace: &str, floor_json: &str) -> Result<(), String>;
}

/// Default platform-backed store using OS-native persistent credential stores via `keyring`:
/// - Windows: Credential Manager (DPAPI)
/// - Linux: FreeDesktop Secret Service over D-Bus (`async-secret-service` + `async-io` + `crypto-rust`,
///   invoked on a dedicated thread so it cannot deadlock ambient async runtimes)
///
/// Never falls back to storing an authentication key in ordinary files beside `.replay_anchor.json`.
pub struct KeyringAnchorTrustStore;

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn classify_keyring_error(op: &str, err: keyring::Error) -> String {
    match err {
        keyring::Error::BadEncoding(_) => {
            format!("{VAULT_CORRUPTED_PREFIX} Non-UTF-8 secret encountered during {op}.")
        }
        keyring::Error::Ambiguous(items) => format!(
            "{VAULT_CORRUPTED_PREFIX} Ambiguous duplicate vault entries ({}) matched during {op}.",
            items.len()
        ),
        keyring::Error::NoStorageAccess(e) => {
            format!("OS credential vault locked or inaccessible during {op}: {e}")
        }
        keyring::Error::PlatformFailure(e) => {
            format!("OS credential vault unavailable during {op}: {e}")
        }
        keyring::Error::TooLong(attr, limit) => {
            format!("OS credential vault rejected {op}: attribute '{attr}' exceeded {limit} chars")
        }
        keyring::Error::Invalid(attr, reason) => {
            format!("OS credential vault rejected {op}: invalid attribute '{attr}' ({reason})")
        }
        other => format!("OS credential vault error during {op}: {other}"),
    }
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn platform_keyring_entry(user: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new(KEYRING_SERVICE_NAME, user)
        .map_err(|e| classify_keyring_error("keyring init", e))
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn run_keyring_op<T, F>(op_name: &'static str, namespace: &str, f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    // Strict lock ordering: OtaVaultLock (rank 4) -> global_keyring_mutex() (rank 5).
    let _ipc_guard = acquire_vault_lock(namespace, DEFAULT_VAULT_LOCK_TIMEOUT)?;
    let _guard = global_keyring_mutex()
        .lock()
        .map_err(|_| format!("OS credential vault lock poisoned during {op_name}."))?;
    #[cfg(target_os = "linux")]
    {
        std::thread::Builder::new()
            .name("celestial-ota-keyring".to_string())
            .spawn(f)
            .map_err(|e| format!("Failed spawning keyring worker thread for {op_name}: {e}"))?
            .join()
            .map_err(|_| format!("Keyring worker thread panicked during {op_name}."))?
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = op_name;
        f()
    }
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn decode_vault_key_hex(hex_str: &str) -> Result<[u8; 32], String> {
    let bytes = hex::decode(hex_str.trim())
        .map_err(|_| format!("{VAULT_CORRUPTED_PREFIX} Stored OTA anchor key is malformed hex."))?;
    bytes.try_into().map_err(|_| {
        format!("{VAULT_CORRUPTED_PREFIX} Stored OTA anchor key has invalid byte length.")
    })
}

impl AnchorTrustStore for KeyringAnchorTrustStore {
    fn mode_label(&self) -> &'static str {
        if cfg!(any(target_os = "windows", target_os = "linux")) {
            "os_vault_hmac"
        } else {
            "unauthenticated_local"
        }
    }

    fn backend_label(&self) -> &'static str {
        if cfg!(target_os = "windows") {
            "windows_credential_manager"
        } else if cfg!(target_os = "linux") {
            "linux_secret_service"
        } else {
            "unavailable"
        }
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    fn load_key(&self, namespace: &str) -> Result<Option<[u8; 32]>, String> {
        let user = format!("ota_anchor_key_v1_{namespace}");
        run_keyring_op("load_key", namespace, move || {
            let entry = platform_keyring_entry(&user)?;
            match entry.get_password() {
                Ok(hex_str) => decode_vault_key_hex(&hex_str).map(Some),
                Err(keyring::Error::NoEntry) => Ok(None),
                Err(e) => Err(classify_keyring_error("load_key", e)),
            }
        })
    }

    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    fn load_key(&self, _namespace: &str) -> Result<Option<[u8; 32]>, String> {
        let _ = KEYRING_SERVICE_NAME;
        Err("OS credential vault backend is not compiled for this platform target.".to_string())
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    fn store_key(&self, namespace: &str, key: &[u8; 32]) -> Result<(), String> {
        let user = format!("ota_anchor_key_v1_{namespace}");
        let encoded = hex::encode(key);
        run_keyring_op("store_key", namespace, move || {
            let entry = platform_keyring_entry(&user)?;
            entry
                .set_password(&encoded)
                .map_err(|e| classify_keyring_error("store_key", e))
        })
    }

    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    fn store_key(&self, _namespace: &str, _key: &[u8; 32]) -> Result<(), String> {
        Err("OS credential vault backend is not compiled for this platform target.".to_string())
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    fn load_floor(&self, namespace: &str) -> Result<Option<String>, String> {
        let user = format!("ota_anchor_floor_v1_{namespace}");
        run_keyring_op("load_floor", namespace, move || {
            let entry = platform_keyring_entry(&user)?;
            match entry.get_password() {
                Ok(s) => {
                    if s.is_empty() {
                        return Err(format!(
                            "{VAULT_CORRUPTED_PREFIX} Stored OS vault replay floor is empty."
                        ));
                    }
                    let utf16_bytes = s.encode_utf16().count() * 2;
                    if utf16_bytes > MAX_VAULT_FLOOR_UTF16_BYTES {
                        return Err(format!(
                            "{VAULT_CORRUPTED_PREFIX} Stored OS vault replay floor exceeds {MAX_VAULT_FLOOR_UTF16_BYTES} UTF-16 bytes ({utf16_bytes})."
                        ));
                    }
                    Ok(Some(s))
                }
                Err(keyring::Error::NoEntry) => Ok(None),
                Err(e) => Err(classify_keyring_error("load_floor", e)),
            }
        })
    }

    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    fn load_floor(&self, _namespace: &str) -> Result<Option<String>, String> {
        Err("OS credential vault backend is not compiled for this platform target.".to_string())
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    fn store_floor(&self, namespace: &str, floor_json: &str) -> Result<(), String> {
        if floor_json.is_empty() {
            return Err("Refusing to store empty OS vault replay floor.".to_string());
        }
        let utf16_bytes = floor_json.encode_utf16().count() * 2;
        if utf16_bytes > MAX_VAULT_FLOOR_UTF16_BYTES {
            return Err(format!(
                "Refusing to store OS vault replay floor exceeding {MAX_VAULT_FLOOR_UTF16_BYTES} UTF-16 bytes ({utf16_bytes})."
            ));
        }
        let user = format!("ota_anchor_floor_v1_{namespace}");
        let payload = floor_json.to_string();
        run_keyring_op("store_floor", namespace, move || {
            let entry = platform_keyring_entry(&user)?;
            entry
                .set_password(&payload)
                .map_err(|e| classify_keyring_error("store_floor", e))
        })
    }

    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    fn store_floor(&self, _namespace: &str, _floor_json: &str) -> Result<(), String> {
        Err("OS credential vault backend is not compiled for this platform target.".to_string())
    }
}

/// Computes a deterministic namespace derived from the canonicalized updates directory path so
/// path aliases (`..`, `\\?\`, symlinks, relative paths) always map to the same OS vault slot
/// and `OtaVaultLock`, while preserving filesystem case sensitivity on Unix.
fn compute_vault_namespace(updates_dir: &Path) -> String {
    let canonical = canonicalize_for_lock_identity(updates_dir);
    let digest = sha256_bytes(canonical.as_bytes());
    hex::encode(&digest[..8])
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateManagerConfig {
    pub manifest_base_url: String,
    pub trusted_public_keys: Vec<(String, [u8; 32])>,
    #[serde(default)]
    pub revoked_key_ids: Vec<String>,
    pub installed_version: String,
    pub installed_build: u64,
    #[serde(default = "default_engine_version")]
    pub installed_engine_version: String,
    pub target_os: String,
    pub target_arch: String,
    pub running_as_appimage: bool,
    pub allow_insecure_loopback: bool,
    #[serde(default)]
    pub require_asset_signature: bool,
    /// When `true`, update checks, downloads, installs, and recovery fail closed whenever the
    /// platform OS credential vault is unavailable or locked.
    #[serde(default)]
    pub require_authenticated_trust_store: bool,
}

fn default_engine_version() -> String {
    RUST_ENGINE_VERSION.to_string()
}

impl UpdateManagerConfig {
    /// Explicit fail-closed production configuration.
    /// Always requires detached Ed25519 asset signatures and an authenticated OS trust store,
    /// and forbids insecure loopback HTTP. Never falls back to insecure defaults.
    pub fn production() -> Self {
        Self {
            manifest_base_url: DEFAULT_MANIFEST_BASE_URL.to_string(),
            trusted_public_keys: default_trusted_public_keys(),
            revoked_key_ids: default_revoked_key_ids(),
            installed_version: APP_VERSION.to_string(),
            installed_build: APP_BUILD_NUMBER,
            installed_engine_version: RUST_ENGINE_VERSION.to_string(),
            target_os: current_os().to_string(),
            target_arch: current_arch().to_string(),
            running_as_appimage: std::env::var_os("APPIMAGE").is_some(),
            allow_insecure_loopback: false,
            require_asset_signature: true,
            require_authenticated_trust_store: true,
        }
    }

    /// Strict production configuration check that returns an error when compile-time OTA
    /// public-key configuration is missing, malformed, conflicting, or revoked.
    pub fn production_checked() -> Result<Self, String> {
        if let Some(err) = default_trusted_key_config_error() {
            return Err(format!("Invalid production OTA key configuration: {err}"));
        }
        let cfg = Self::production();
        if cfg.trusted_public_keys.is_empty() {
            return Err(
                "Missing production OTA trusted public key (CELESTIAL_UPDATE_PUBKEY_HEX)."
                    .to_string(),
            );
        }
        Ok(cfg)
    }
}

impl Default for UpdateManagerConfig {
    fn default() -> Self {
        Self {
            manifest_base_url: DEFAULT_MANIFEST_BASE_URL.to_string(),
            trusted_public_keys: default_trusted_public_keys(),
            revoked_key_ids: default_revoked_key_ids(),
            installed_version: APP_VERSION.to_string(),
            installed_build: APP_BUILD_NUMBER,
            installed_engine_version: RUST_ENGINE_VERSION.to_string(),
            target_os: current_os().to_string(),
            target_arch: current_arch().to_string(),
            running_as_appimage: std::env::var_os("APPIMAGE").is_some(),
            allow_insecure_loopback: false,
            require_asset_signature: false,
            require_authenticated_trust_store: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct ReplayAnchor {
    #[serde(default)]
    last_sequence_by_channel: HashMap<String, u64>,
    #[serde(default)]
    last_version_by_channel: HashMap<String, String>,
    #[serde(default)]
    last_build_by_channel: HashMap<String, u64>,
    #[serde(default)]
    recovery_generation: u64,
    #[serde(default)]
    consumed_recovery_count: u64,
    #[serde(default)]
    consumed_recovery_ledger_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    consumed_recovery_ids: Vec<String>,
    #[serde(default)]
    updated_at_ms: i64,
}

/// Legacy v1 compact floor layout retained solely for verified v1->v2 migration.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct VaultFloorSnapshot {
    #[serde(default)]
    last_sequence_by_channel: HashMap<String, u64>,
    #[serde(default)]
    last_version_by_channel: HashMap<String, String>,
    #[serde(default)]
    last_build_by_channel: HashMap<String, u64>,
    #[serde(default)]
    recovery_generation: u64,
    #[serde(default)]
    consumed_recovery_count: u64,
    #[serde(default)]
    consumed_recovery_ledger_sha256: Option<String>,
    #[serde(default)]
    updated_at_ms: i64,
}

impl VaultFloorSnapshot {
    fn into_replay_anchor(self) -> ReplayAnchor {
        ReplayAnchor {
            last_sequence_by_channel: self.last_sequence_by_channel,
            last_version_by_channel: self.last_version_by_channel,
            last_build_by_channel: self.last_build_by_channel,
            recovery_generation: self.recovery_generation,
            consumed_recovery_count: self.consumed_recovery_count,
            consumed_recovery_ledger_sha256: self.consumed_recovery_ledger_sha256,
            consumed_recovery_ids: Vec::new(),
            updated_at_ms: self.updated_at_ms,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct RecoveryLedgerEntry {
    id_hash: String,
    generation: u64,
    channel: String,
    mode: String,
    binding_hash: String,
    committed_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct RecoveryLedger {
    #[serde(default)]
    entries: Vec<RecoveryLedgerEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AuthenticatedRecoveryLedger {
    format: String,
    payload_b64: String,
    #[serde(default)]
    mac_hex: Option<String>,
}

#[derive(Debug, Clone)]
enum ParsedVaultFloor {
    None,
    LegacyV1(Box<ReplayAnchor>),
    V2(Box<VaultFloorV2>),
}

impl ParsedVaultFloor {
    fn is_some(&self) -> bool {
        !matches!(self, ParsedVaultFloor::None)
    }

    fn as_v2(&self) -> Option<&VaultFloorV2> {
        match self {
            ParsedVaultFloor::V2(vf) => Some(vf.as_ref()),
            _ => None,
        }
    }

    fn as_replay_anchor(&self) -> Option<ReplayAnchor> {
        match self {
            ParsedVaultFloor::None => None,
            ParsedVaultFloor::LegacyV1(a) => Some(a.as_ref().clone()),
            ParsedVaultFloor::V2(vf) => {
                let (seqs, vers, builds) = channel_maps_from_floors(&vf.committed_channels);
                Some(ReplayAnchor {
                    last_sequence_by_channel: seqs.into_iter().collect(),
                    last_version_by_channel: vers.into_iter().collect(),
                    last_build_by_channel: builds.into_iter().collect(),
                    recovery_generation: vf.committed_recovery_generation,
                    consumed_recovery_count: vf.committed_consumed_recovery_count,
                    consumed_recovery_ledger_sha256: vf
                        .committed_ledger_env_sha256
                        .map(hex::encode),
                    consumed_recovery_ids: Vec::new(),
                    updated_at_ms: vf.committed_updated_at_ms,
                })
            }
        }
    }

    fn pending_tx(&self) -> Option<&PendingRecoveryTx> {
        self.as_v2().and_then(|vf| vf.pending_tx.as_ref())
    }
}

enum VaultProbeState {
    Ready,
    PendingRecovery(String),
    MissingKey(String),
    Unavailable(String),
    Corrupted(String),
}

struct VaultProbeResult {
    key: Option<[u8; 32]>,
    floor: ParsedVaultFloor,
    mode: String,
    backend: String,
    error: Option<String>,
    state: VaultProbeState,
}

#[derive(Debug, Clone)]
enum LoadedAnchorKind {
    V2(ReplayAnchorV2, AuthState, [u8; 32]),
    LegacyV1(ReplayAnchor),
}

impl LoadedAnchorKind {
    fn as_replay_anchor(&self) -> ReplayAnchor {
        match self {
            LoadedAnchorKind::V2(a, _, _) => ReplayAnchor {
                last_sequence_by_channel: a
                    .last_sequence_by_channel
                    .iter()
                    .map(|(k, v)| (k.clone(), *v))
                    .collect(),
                last_version_by_channel: a
                    .last_version_by_channel
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
                last_build_by_channel: a
                    .last_build_by_channel
                    .iter()
                    .map(|(k, v)| (k.clone(), *v))
                    .collect(),
                recovery_generation: a.recovery_generation,
                consumed_recovery_count: a.consumed_recovery_count,
                consumed_recovery_ledger_sha256: a.consumed_recovery_ledger_sha256.clone(),
                consumed_recovery_ids: a.consumed_recovery_ids.clone(),
                updated_at_ms: a.updated_at_ms,
            },
            LoadedAnchorKind::LegacyV1(a) => a.clone(),
        }
    }
}

enum LedgerAuthMode<'a> {
    /// Normal authenticated path: HMAC-SHA256 verification with the live OS vault key is mandatory.
    RequireHmac(&'a [u8; 32]),
    /// Recovery-only path when the vault key disappeared while a vault-stored SHA-256 ledger pin survived.
    RequireVaultPin,
    /// Authentication is required, yet neither a vault key nor a vault-stored ledger pin is available.
    RequireAuthUnavailable,
    /// No vault key and no prior authentication evidence exist.
    UnauthenticatedLocal,
}

fn is_valid_sha256_hex(raw: &str) -> bool {
    is_valid_sha256_hex_anycase(raw.trim())
}

fn validate_channel_maps_strict(
    seqs: &HashMap<String, u64>,
    vers: &HashMap<String, String>,
    builds: &HashMap<String, u64>,
    context: &str,
) -> Result<(), String> {
    if seqs.len() > MAX_CHANNELS || vers.len() > MAX_CHANNELS || builds.len() > MAX_CHANNELS {
        return Err(format!(
            "{context} exceeds maximum channel count ({MAX_CHANNELS})."
        ));
    }
    for ch in seqs.keys() {
        UpdateChannel::parse_canonical(ch)
            .map_err(|e| format!("Invalid channel key '{ch}' in {context}: {e}"))?;
    }
    for (ch, ver) in vers {
        UpdateChannel::parse_canonical(ch)
            .map_err(|e| format!("Invalid channel key '{ch}' in {context}: {e}"))?;
        parse_semver_strict(ver).map_err(|e| {
            format!("Malformed version metadata for channel '{ch}' in {context}: {e}")
        })?;
    }
    for ch in builds.keys() {
        UpdateChannel::parse_canonical(ch)
            .map_err(|e| format!("Invalid channel key '{ch}' in {context}: {e}"))?;
    }
    Ok(())
}

fn validate_replay_anchor_fields(anchor: &ReplayAnchor) -> Result<(), String> {
    validate_channel_maps_strict(
        &anchor.last_sequence_by_channel,
        &anchor.last_version_by_channel,
        &anchor.last_build_by_channel,
        "replay anchor/floor",
    )?;
    if let Some(ref digest) = anchor.consumed_recovery_ledger_sha256 {
        if !is_valid_sha256_hex(digest) {
            return Err("Malformed recovery ledger SHA-256 digest in replay anchor/floor.".into());
        }
    }
    if anchor.consumed_recovery_count > MAX_RECOVERY_LEDGER_ENTRIES as u64 {
        return Err("Recovery ledger count exceeds maximum bound in replay anchor/floor.".into());
    }
    if anchor.consumed_recovery_count > 0 && anchor.consumed_recovery_ledger_sha256.is_none() {
        return Err(format!(
            "Missing recovery ledger SHA-256 digest while consumed_recovery_count is {}.",
            anchor.consumed_recovery_count
        ));
    }
    if anchor.consumed_recovery_ids.len() > MAX_CONSUMED_RECOVERY_IDS {
        return Err("Replay anchor consumed_recovery_ids exceeds maximum bound.".into());
    }
    for id in &anchor.consumed_recovery_ids {
        validate_auth_id(id)?;
    }
    Ok(())
}

fn validate_recovery_ledger_entries(ledger: &RecoveryLedger, min_count: u64) -> Result<(), String> {
    if ledger.entries.len() > MAX_RECOVERY_LEDGER_ENTRIES {
        return Err(format!(
            "Recovery ledger exceeds maximum entry count ({} > {MAX_RECOVERY_LEDGER_ENTRIES}).",
            ledger.entries.len()
        ));
    }
    if (ledger.entries.len() as u64) < min_count {
        return Err(format!(
            "Recovery ledger entry count ({}) is lower than trusted count ({min_count}).",
            ledger.entries.len()
        ));
    }
    let mut seen_ids = HashSet::with_capacity(ledger.entries.len());
    let mut prev_gen: u64 = 0;
    for (idx, entry) in ledger.entries.iter().enumerate() {
        let id_norm = entry.id_hash.trim().to_ascii_lowercase();
        if !is_valid_sha256_hex(&id_norm) {
            return Err(format!(
                "Recovery ledger entry #{idx} has malformed id_hash."
            ));
        }
        if !seen_ids.insert(id_norm) {
            return Err(format!(
                "Recovery ledger contains duplicate id_hash at entry #{idx}."
            ));
        }
        UpdateChannel::parse_canonical(&entry.channel).map_err(|e| {
            format!(
                "Recovery ledger entry #{idx} has invalid channel '{}': {e}",
                entry.channel
            )
        })?;
        if !matches!(
            entry.mode.as_str(),
            "signed_manifest" | "external_trusted_floor" | "legacy_migrated"
        ) {
            return Err(format!(
                "Recovery ledger entry #{idx} has invalid recovery mode '{}'.",
                entry.mode
            ));
        }
        if entry.generation < prev_gen {
            return Err(format!(
                "Recovery ledger generation regressed at entry #{idx} ({} < {prev_gen}).",
                entry.generation
            ));
        }
        prev_gen = entry.generation;
        if entry.committed_at_ms < 0 {
            return Err(format!(
                "Recovery ledger entry #{idx} has negative committed_at_ms."
            ));
        }
        if entry.mode != "legacy_migrated" {
            if entry.generation == 0 {
                return Err(format!(
                    "Recovery ledger entry #{idx} has invalid zero generation."
                ));
            }
            if !is_valid_sha256_hex(&entry.binding_hash) {
                return Err(format!(
                    "Recovery ledger entry #{idx} has malformed binding_hash."
                ));
            }
        } else if !entry.binding_hash.is_empty() && !is_valid_sha256_hex(&entry.binding_hash) {
            return Err(format!(
                "Recovery ledger entry #{idx} has malformed binding_hash."
            ));
        }
    }
    Ok(())
}

fn channel_floors_from_maps(
    seqs: &HashMap<String, u64>,
    vers: &HashMap<String, String>,
    builds: &HashMap<String, u64>,
) -> Result<BTreeMap<String, ChannelFloor>, String> {
    validate_channel_maps_strict(seqs, vers, builds, "channel floors")?;
    let mut keys: HashSet<&String> = HashSet::new();
    keys.extend(seqs.keys());
    keys.extend(vers.keys());
    keys.extend(builds.keys());
    let mut out = BTreeMap::new();
    for ch in keys {
        let seq = seqs.get(ch).copied().unwrap_or(0);
        let version = match vers.get(ch) {
            Some(v) => Some(normalize_semver_canonical(v)?),
            None => None,
        };
        let build = builds.get(ch).copied();
        if seq == 0 && (version.is_some() || build.is_some()) {
            return Err(format!(
                "Channel '{ch}' carries version/build metadata with zero sequence."
            ));
        }
        out.insert(
            ch.clone(),
            ChannelFloor {
                seq,
                version,
                build,
            },
        );
    }
    validate_channel_floor_map(&out)?;
    Ok(out)
}

fn convert_v1_ledger_to_v2(
    v1: &RecoveryLedger,
    v1_env_sha256: [u8; 32],
    v1_gen: u64,
    origin: MigrationOrigin,
    entry_auth_state: AuthState,
    entry_key_id: Option<&[u8; 32]>,
) -> Result<RecoveryLedgerV2, String> {
    validate_recovery_ledger_entries(v1, 0)?;
    let mut entries_v2 = Vec::with_capacity(v1.entries.len());
    let mut prev_entry_hash = ZERO_HASH_HEX.to_string();
    for e in &v1.entries {
        let mode = match e.mode.as_str() {
            "signed_manifest" => RecoveryEntryMode::SignedManifest,
            "external_trusted_floor" => RecoveryEntryMode::ExternalTrustedFloor,
            "legacy_migrated" => RecoveryEntryMode::LegacyMigrated,
            other => {
                return Err(format!("Unsupported v1 recovery ledger mode '{other}'."));
            }
        };
        let id_hash = hex::encode(parse_sha256_hex_anycase(&e.id_hash)?);
        let binding_hash = if e.binding_hash.is_empty() && mode == RecoveryEntryMode::LegacyMigrated
        {
            String::new()
        } else {
            hex::encode(parse_sha256_hex_anycase(&e.binding_hash)?)
        };
        let target_key_id = match entry_auth_state {
            AuthState::HmacBound => Some(
                entry_key_id
                    .map(hex::encode)
                    .ok_or_else(|| "HmacBound v1 migration requires key_id.".to_string())?,
            ),
            AuthState::VaultPinned => entry_key_id.map(hex::encode),
            AuthState::KeylessVaultPinned | AuthState::LegacyUnauthenticated => None,
        };
        let v2_entry = RecoveryLedgerEntryV2 {
            entry_version: 1,
            id_hash,
            generation: e.generation,
            channel: e.channel.clone(),
            mode,
            auth_state: entry_auth_state,
            target_key_id,
            binding_hash,
            prev_entry_hash: prev_entry_hash.clone(),
            prev_ledger_sha256: None,
            committed_at_ms: e.committed_at_ms,
        };
        prev_entry_hash = hex::encode(compute_entry_hash_bytes(&v2_entry)?);
        entries_v2.push(v2_entry);
    }
    let max_entry_gen = entries_v2.iter().map(|e| e.generation).max().unwrap_or(0);
    let ledger_v2 = RecoveryLedgerV2 {
        schema_version: 2,
        migration: Some(LedgerMigrationMeta {
            from_format: RECOVERY_LEDGER_FORMAT_V1.to_string(),
            origin,
            v1_ledger_sha256: Some(hex::encode(v1_env_sha256)),
            v1_entry_count: entries_v2.len() as u64,
            v1_generation: v1_gen.max(max_entry_gen),
        }),
        entries: entries_v2,
    };
    let count = ledger_v2.entries.len() as u64;
    crate::updates::recovery_protocol::validate_recovery_ledger_v2(
        &ledger_v2,
        Some(count),
        count,
        None,
    )?;
    Ok(ledger_v2)
}

fn unique_quarantine_name(base_name: &str) -> String {
    let ts = chrono::Utc::now().timestamp_millis();
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    format!("{base_name}.corrupt-{ts}-{}", &suffix[..12])
}

fn unique_v1_backup_name(base_name: &str) -> String {
    let ts = chrono::Utc::now().timestamp_millis();
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    format!("{base_name}.v1-migrated-{ts}-{}", &suffix[..12])
}

fn unique_unauth_v2_backup_name(base_name: &str) -> String {
    let ts = chrono::Utc::now().timestamp_millis();
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    format!("{base_name}.v2-unauth-migrated-{ts}-{}", &suffix[..12])
}

#[derive(Deserialize)]
struct EnvelopeFormatPeek {
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    key_id: Option<String>,
}

fn verify_asset_signature_bound_to_key(
    trusted_keys: &[(String, [u8; 32])],
    revoked_key_ids: &[String],
    expected_key_id: Option<&str>,
    digest_bytes: &[u8],
    sig_hex: &str,
) -> Result<(), String> {
    let key_id = expected_key_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            "Missing manifest signing key_id required to verify detached asset signature."
                .to_string()
        })?;
    if revoked_key_ids.iter().any(|r| r.trim() == key_id) {
        return Err(format!(
            "Update signing key '{key_id}' has been revoked; refusing detached asset signature."
        ));
    }
    let (_, pubkey) = trusted_keys
        .iter()
        .find(|(kid, _)| kid.trim() == key_id)
        .ok_or_else(|| {
            format!("Untrusted update signing key id '{key_id}' for detached asset signature.")
        })?;
    let sig_bytes = parse_ed25519_signature_hex(sig_hex)?;
    if !verify_ed25519(pubkey, digest_bytes, &sig_bytes) {
        return Err("Asset Ed25519 signature verification failed.".to_string());
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn validate_staged_update_anti_rollback(
    channel: UpdateChannel,
    staged_version: &str,
    staged_build: u64,
    staged_sequence: u64,
    installed_version: &str,
    installed_build: u64,
    persisted: &PersistedUpdateState,
    vault_floor: &ParsedVaultFloor,
) -> Result<(), String> {
    if staged_sequence == 0 {
        return Err(
            "Staged update metadata is invalid: staged_sequence must be >= 1; refusing installation."
                .to_string(),
        );
    }
    let staged_ver = parse_semver_strict(staged_version).map_err(|e| {
        format!("Staged update version '{staged_version}' failed SemVer validation: {e}")
    })?;
    let installed_ver = parse_semver_strict(installed_version).map_err(|e| {
        format!("Installed version '{installed_version}' failed SemVer validation: {e}")
    })?;
    // A manifest sequence alone never authorizes installing an equal or older version/build.
    if cmp_version_with_build(&staged_ver, staged_build, &installed_ver, installed_build)
        != Ordering::Greater
    {
        return Err(format!(
            "Refusing to install stale or downgraded staged update ({staged_version} build {staged_build} is not newer than installed {installed_version} build {installed_build})."
        ));
    }

    let ch_key = channel.as_str();
    let check_floor = |source_label: &str,
                       floor_seq: u64,
                       floor_ver_opt: Option<&str>,
                       floor_build_opt: Option<u64>|
     -> Result<(), String> {
        if floor_seq == 0 && (floor_ver_opt.is_some() || floor_build_opt.is_some()) {
            return Err(format!(
                "Inconsistent anti-rollback floor in {source_label} for channel '{ch_key}': version/build metadata present with zero sequence."
            ));
        }
        let parsed_floor_ver = match floor_ver_opt {
            Some(fv_s) => Some(parse_semver_strict(fv_s).map_err(|e| {
                format!(
                    "Malformed anti-rollback floor version '{fv_s}' in {source_label} for channel '{ch_key}': {e}"
                )
            })?),
            None => None,
        };
        if staged_sequence < floor_seq {
            return Err(format!(
                "Refusing to install stale staged update for channel '{ch_key}': staged_sequence ({staged_sequence}) < trusted floor sequence ({floor_seq}) in {source_label}."
            ));
        }
        if staged_sequence == floor_seq {
            let floor_build = floor_build_opt.unwrap_or(0);
            if let Some(ref fv) = parsed_floor_ver {
                if cmp_version_with_build(&staged_ver, staged_build, fv, floor_build)
                    == Ordering::Less
                {
                    return Err(format!(
                        "Refusing to install staged update violating '{ch_key}' channel anti-rollback floor at sequence {floor_seq} in {source_label} ({staged_version} build {staged_build} < {fv} build {floor_build})."
                    ));
                }
            } else if staged_build < floor_build {
                return Err(format!(
                    "Refusing to install staged update violating '{ch_key}' channel anti-rollback build floor at sequence {floor_seq} in {source_label} (build {staged_build} < {floor_build})."
                ));
            }
        }
        Ok(())
    };

    check_floor(
        "state",
        persisted
            .last_sequence_by_channel
            .get(ch_key)
            .copied()
            .unwrap_or(0),
        persisted
            .last_version_by_channel
            .get(ch_key)
            .map(String::as_str),
        persisted.last_build_by_channel.get(ch_key).copied(),
    )?;
    if let Some(vf_anchor) = vault_floor.as_replay_anchor() {
        check_floor(
            "OS vault floor",
            vf_anchor
                .last_sequence_by_channel
                .get(ch_key)
                .copied()
                .unwrap_or(0),
            vf_anchor
                .last_version_by_channel
                .get(ch_key)
                .map(String::as_str),
            vf_anchor.last_build_by_channel.get(ch_key).copied(),
        )?;
    }
    Ok(())
}

fn validate_manifest_against_fresh_state(
    manifest: &UpdateManifest,
    fresh: &PersistedUpdateState,
    channel: UpdateChannel,
    now_ms: i64,
) -> Result<(), String> {
    if manifest.expires_at_ms <= now_ms {
        return Err(
            "Cached update manifest has expired; check for updates again before downloading."
                .to_string(),
        );
    }
    let ch_key = channel.as_str();
    let fresh_seq = fresh
        .last_sequence_by_channel
        .get(ch_key)
        .copied()
        .unwrap_or(0);
    if manifest.sequence < fresh_seq {
        return Err(format!(
            "Cached update manifest sequence ({}) is older than latest accepted sequence ({fresh_seq}); check for updates again.",
            manifest.sequence
        ));
    }
    if manifest.sequence == fresh_seq {
        let fresh_build = fresh
            .last_build_by_channel
            .get(ch_key)
            .copied()
            .unwrap_or(0);
        if let Some(ref fresh_ver_s) = fresh.last_version_by_channel.get(ch_key) {
            let fv = parse_semver_strict(fresh_ver_s)?;
            let mv = parse_semver_strict(&manifest.version)?;
            if cmp_version_with_build(&mv, manifest.build_number, &fv, fresh_build)
                == Ordering::Less
            {
                return Err(format!(
                    "Cached update manifest ({} build {}) is superseded by ({} build {fresh_build}) at sequence {fresh_seq}.",
                    manifest.version, manifest.build_number, fresh_ver_s
                ));
            }
        } else if manifest.build_number < fresh_build {
            return Err(format!(
                "Cached update manifest build ({}) is older than ({fresh_build}) at sequence {fresh_seq}.",
                manifest.build_number
            ));
        }
    }
    Ok(())
}

struct LoadedLedgerUnified {
    ledger: RecoveryLedgerV2,
    env_sha256: [u8; 32],
    payload_sha256: [u8; 32],
    is_v1: bool,
}

fn read_bounded_bytes(path: &Path, max_bytes: u64) -> Result<Vec<u8>, String> {
    let file = open_regular_file_read_no_reparse(path)?;
    let mut buf = Vec::new();
    let limit = max_bytes.saturating_add(1);
    file.take(limit)
        .read_to_end(&mut buf)
        .map_err(|e| format!("Failed reading '{}': {e}", path.display()))?;
    if buf.len() as u64 > max_bytes {
        return Err(format!(
            "File '{}' exceeds maximum allowed size ({max_bytes} bytes).",
            path.display()
        ));
    }
    Ok(buf)
}

fn read_bounded_string(path: &Path, max_bytes: u64) -> Result<String, String> {
    let bytes = read_bounded_bytes(path, max_bytes)?;
    String::from_utf8(bytes).map_err(|_| format!("File '{}' is not valid UTF-8.", path.display()))
}

fn read_bounded_bytes_optional(path: &Path, max_bytes: u64) -> Result<Option<Vec<u8>>, String> {
    let Some(file) = open_regular_file_read_no_reparse_optional(path)? else {
        return Ok(None);
    };
    let mut buf = Vec::new();
    let limit = max_bytes.saturating_add(1);
    file.take(limit)
        .read_to_end(&mut buf)
        .map_err(|e| format!("Failed reading '{}': {e}", path.display()))?;
    if buf.len() as u64 > max_bytes {
        return Err(format!(
            "File '{}' exceeds maximum allowed size ({max_bytes} bytes).",
            path.display()
        ));
    }
    Ok(Some(buf))
}

fn cleanup_pending_install_artifacts(updates_dir: &Path) {
    if verify_dir_no_reparse(updates_dir).is_err() {
        return;
    }
    let pending_dir = updates_dir.join("pending_install");
    if verify_dir_no_reparse(&pending_dir).is_ok() {
        if let Ok(entries) = std::fs::read_dir(&pending_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with("pkg-")
                    && name.ends_with(".exe")
                    && verify_file_no_reparse(&p).is_ok()
                {
                    let _ = std::fs::remove_file(&p);
                }
            }
        }
    }
    if let Ok(entries) = std::fs::read_dir(updates_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("apply_update_")
                && name.ends_with(".ps1")
                && verify_file_no_reparse(&p).is_ok()
            {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
}

fn sync_parent_dir(dir: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        let dir_f = File::open(dir).map_err(|e| {
            format!(
                "Failed opening directory '{}' for durability sync: {e}",
                dir.display()
            )
        })?;
        dir_f.sync_all().map_err(|e| {
            format!(
                "Failed syncing directory '{}' for durability: {e}",
                dir.display()
            )
        })?;
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AuthenticatedReplayAnchor {
    format: String,
    payload_b64: String,
    #[serde(default)]
    mac_hex: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedUpdateState {
    pub channel: UpdateChannel,
    pub auto_check: bool,
    #[serde(default)]
    pub last_sequence_by_channel: HashMap<String, u64>,
    #[serde(default)]
    pub last_version_by_channel: HashMap<String, String>,
    #[serde(default)]
    pub last_build_by_channel: HashMap<String, u64>,
    #[serde(default)]
    pub last_checked_at_ms: i64,
    #[serde(default)]
    pub deferred_version: Option<String>,
    #[serde(default)]
    pub partial_etag: Option<String>,
    #[serde(default)]
    pub partial_file_name: Option<String>,
    #[serde(default)]
    pub partial_sha256: Option<String>,
    #[serde(default)]
    pub staged_version: Option<String>,
    #[serde(default)]
    pub staged_build: Option<u64>,
    #[serde(default)]
    pub staged_sequence: Option<u64>,
    #[serde(default)]
    pub staged_path: Option<String>,
    #[serde(default)]
    pub staged_sha256: Option<String>,
    #[serde(default)]
    pub staged_package_kind: Option<String>,
    #[serde(default)]
    pub staged_signature_hex: Option<String>,
    #[serde(default)]
    pub staged_key_id: Option<String>,
    #[serde(default)]
    pub rollback_available_version: Option<String>,
    #[serde(default)]
    pub rollback_path: Option<String>,
    #[serde(default)]
    pub pending_install_version: Option<String>,
    #[serde(default)]
    pub pending_install_build: Option<u64>,
    #[serde(default)]
    pub pending_install_previous_version: Option<String>,
    #[serde(default)]
    pub pending_install_started_at_ms: i64,
    #[serde(default)]
    pub install_outcome: Option<String>,
    #[serde(default)]
    pub state_corrupted: bool,
    #[serde(default)]
    pub recovery_required: bool,
    #[serde(default)]
    pub recovery_reason: Option<String>,
    #[serde(default)]
    pub quarantined_state_files: Vec<String>,
    #[serde(default)]
    pub recovered_at_ms: i64,
    #[serde(default)]
    pub last_recovery_mode: Option<String>,
    #[serde(default)]
    pub consumed_recovery_ids: Vec<String>,
    #[serde(default)]
    pub recovery_generation: u64,
    #[serde(default)]
    pub consumed_recovery_count: u64,
    #[serde(default)]
    pub consumed_recovery_ledger_sha256: Option<String>,
    #[serde(default)]
    pub consumed_recovery_ledger_payload_sha256: Option<String>,
    #[serde(default)]
    pub vault_key_id: Option<String>,
    /// Defense-in-depth marker recorded whenever state has been authenticated via the OS vault.
    /// Defaults to `false` for compatibility with legacy unauthenticated local installations.
    #[serde(default)]
    pub anchor_authenticated: bool,
}

impl Default for PersistedUpdateState {
    fn default() -> Self {
        Self {
            channel: UpdateChannel::Stable,
            auto_check: true,
            last_sequence_by_channel: HashMap::new(),
            last_version_by_channel: HashMap::new(),
            last_build_by_channel: HashMap::new(),
            last_checked_at_ms: 0,
            deferred_version: None,
            partial_etag: None,
            partial_file_name: None,
            partial_sha256: None,
            staged_version: None,
            staged_build: None,
            staged_sequence: None,
            staged_path: None,
            staged_sha256: None,
            staged_package_kind: None,
            staged_signature_hex: None,
            staged_key_id: None,
            rollback_available_version: None,
            rollback_path: None,
            pending_install_version: None,
            pending_install_build: None,
            pending_install_previous_version: None,
            pending_install_started_at_ms: 0,
            install_outcome: None,
            state_corrupted: false,
            recovery_required: false,
            recovery_reason: None,
            quarantined_state_files: Vec::new(),
            recovered_at_ms: 0,
            last_recovery_mode: None,
            consumed_recovery_ids: Vec::new(),
            recovery_generation: 0,
            consumed_recovery_count: 0,
            consumed_recovery_ledger_sha256: None,
            consumed_recovery_ledger_payload_sha256: None,
            vault_key_id: None,
            anchor_authenticated: false,
        }
    }
}

/// Explicit authorization required to recover from corrupted or tampered OTA state.
/// Recovery can never be triggered passively by downloading or checking a manifest,
/// and each `authorization_id` nonce is durably recorded in `.recovery_ledger.json`
/// (pinned by SHA-256 + count in the OS vault) so it can never be reused even after > 64 recoveries.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RecoveryAuthorization {
    pub explicit_acknowledge_quarantine: bool,
    /// One-time authorization nonce/ID (non-empty, <= 128 chars) preventing replay of old approvals.
    #[serde(default)]
    pub authorization_id: Option<String>,
    /// Optional monotonic recovery generation expected at the time of approval (binds approval
    /// strictly to a single recovery step).
    #[serde(default)]
    pub expected_recovery_generation: Option<u64>,
    pub reason: String,
    /// Optional base64-encoded signed update envelope (`celestial-ota-v1`) used to re-anchor
    /// the active channel after full signature, expiry, replay-floor, and anti-downgrade checks.
    #[serde(default)]
    pub signed_manifest_b64: Option<String>,
    /// Explicit minimum anti-replay sequence floor per channel (used when recovering without a
    /// signed manifest; strictly bounded above surviving floors to prevent DoS lockouts).
    #[serde(default)]
    pub minimum_sequence_by_channel: HashMap<String, u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateStatusSnapshot {
    pub phase: String,
    pub channel: String,
    pub auto_check: bool,
    pub installed_version: String,
    pub installed_build: u64,
    pub rust_engine_version: String,
    pub os: String,
    pub arch: String,
    pub has_trusted_key: bool,
    pub available_version: Option<String>,
    pub available_build: Option<u64>,
    pub available_engine_version: Option<String>,
    pub release_notes: String,
    pub critical: bool,
    pub asset_file_name: Option<String>,
    pub asset_package_kind: Option<String>,
    pub asset_size_bytes: u64,
    pub downloaded_bytes: u64,
    pub progress_fraction: f64,
    pub staged_ready: bool,
    pub deferred_version: Option<String>,
    pub last_checked_at_ms: i64,
    pub last_error: Option<String>,
    pub message: String,
    pub rollback_available_version: Option<String>,
    #[serde(default)]
    pub pending_install_version: Option<String>,
    #[serde(default)]
    pub install_outcome: Option<String>,
    #[serde(default)]
    pub state_corrupted: bool,
    #[serde(default)]
    pub recovery_required: bool,
    #[serde(default)]
    pub persistence_error: Option<String>,
    #[serde(default)]
    pub quarantined_state_files: Vec<String>,
    /// `"os_vault_hmac"` | `"vault_corrupted"` | `"unauthenticated_local"`
    #[serde(default)]
    pub anchor_protection_mode: String,
    /// `"windows_credential_manager"` | `"linux_secret_service"` | `"custom_store"` | `"unavailable"`
    #[serde(default)]
    pub trust_store_backend: String,
    #[serde(default)]
    pub trust_store_error: Option<String>,
    #[serde(default)]
    pub require_authenticated_trust_store: bool,
    #[serde(default)]
    pub recovery_generation: u64,
    /// `"signed_manifest"` | `"external_trusted_floor"`
    #[serde(default)]
    pub last_recovery_mode: Option<String>,
    #[serde(default)]
    pub pending_recovery_state: Option<String>,
    #[serde(default)]
    pub pending_recovery_target_generation: Option<u64>,
}

struct RuntimeState {
    phase: String,
    persisted: PersistedUpdateState,
    latest_manifest: Option<UpdateManifest>,
    latest_manifest_key_id: Option<String>,
    latest_asset: Option<UpdateAsset>,
    downloaded_bytes: u64,
    total_bytes: u64,
    last_error: Option<String>,
    message: String,
    state_corrupted: bool,
    recovery_required: bool,
    vault_auth_unavailable: bool,
    persistence_error: Option<String>,
    anchor_protection_mode: String,
    trust_store_backend: String,
    trust_store_error: Option<String>,
    pending_recovery_state: Option<String>,
    pending_recovery_target_generation: Option<u64>,
}

struct OperationGuard {
    slot: Arc<Mutex<Option<String>>>,
}

impl OperationGuard {
    fn try_acquire(slot: &Arc<Mutex<Option<String>>>, name: &str) -> Result<Self, String> {
        let mut g = slot
            .lock()
            .map_err(|_| "Update operation lock poisoned".to_string())?;
        if let Some(ref current) = *g {
            return Err(format!(
                "Another update operation is already running ({current})."
            ));
        }
        *g = Some(name.to_string());
        Ok(Self { slot: slot.clone() })
    }
}

impl Drop for OperationGuard {
    fn drop(&mut self) {
        if let Ok(mut g) = self.slot.lock() {
            *g = None;
        }
    }
}

#[derive(Clone)]
pub struct UpdateManager {
    updates_dir: PathBuf,
    vault_namespace: String,
    trust_store: Arc<dyn AnchorTrustStore>,
    config: Arc<UpdateManagerConfig>,
    key_config_error: Option<String>,
    runtime: Arc<Mutex<RuntimeState>>,
    active_op: Arc<Mutex<Option<String>>>,
    cancel_flag: Arc<AtomicBool>,
    lock_timeout: Duration,
}

impl UpdateManager {
    pub fn new(storage_dir: &Path) -> Self {
        Self::with_config(storage_dir, UpdateManagerConfig::production())
            .with_key_config_error(default_trusted_key_config_error())
    }

    pub fn try_new(storage_dir: &Path) -> Result<Self, String> {
        Ok(
            Self::try_with_config(storage_dir, UpdateManagerConfig::production())?
                .with_key_config_error(default_trusted_key_config_error()),
        )
    }

    /// Attaches a compile-time trusted-key configuration error so the manager fails closed
    /// and surfaces the exact misconfiguration via `UpdateStatusSnapshot`.
    pub fn with_key_config_error(mut self, err: Option<String>) -> Self {
        if let Some(ref msg) = err {
            let mut g = self.runtime.lock().unwrap();
            let full =
                format!("OTA trusted public key configuration error (updates disabled): {msg}");
            g.last_error = Some(full.clone());
            if g.message.is_empty() || g.phase == "idle" {
                g.message = full;
            }
        }
        self.key_config_error = err;
        self
    }

    pub fn with_config(storage_dir: &Path, config: UpdateManagerConfig) -> Self {
        Self::init_internal(
            storage_dir,
            config,
            Arc::new(KeyringAnchorTrustStore),
            false,
            DEFAULT_TX_LOCK_TIMEOUT,
        )
        .unwrap_or_else(|_| unreachable!())
    }

    pub fn try_with_config(
        storage_dir: &Path,
        config: UpdateManagerConfig,
    ) -> Result<Self, String> {
        Self::init_internal(
            storage_dir,
            config,
            Arc::new(KeyringAnchorTrustStore),
            true,
            DEFAULT_TX_LOCK_TIMEOUT,
        )
    }

    pub fn with_config_and_trust_store(
        storage_dir: &Path,
        config: UpdateManagerConfig,
        trust_store: Arc<dyn AnchorTrustStore>,
    ) -> Self {
        Self::init_internal(
            storage_dir,
            config,
            trust_store,
            false,
            DEFAULT_TX_LOCK_TIMEOUT,
        )
        .unwrap_or_else(|_| unreachable!())
    }

    pub fn try_with_config_and_trust_store(
        storage_dir: &Path,
        config: UpdateManagerConfig,
        trust_store: Arc<dyn AnchorTrustStore>,
    ) -> Result<Self, String> {
        Self::init_internal(
            storage_dir,
            config,
            trust_store,
            true,
            DEFAULT_TX_LOCK_TIMEOUT,
        )
    }

    /// Initializes with an explicit bounded cross-process lock timeout (clamped to
    /// `MAX_LOCK_TIMEOUT`; locking is never disabled).
    pub fn try_with_config_and_trust_store_timeout(
        storage_dir: &Path,
        config: UpdateManagerConfig,
        trust_store: Arc<dyn AnchorTrustStore>,
        lock_timeout: Duration,
    ) -> Result<Self, String> {
        Self::init_internal(storage_dir, config, trust_store, true, lock_timeout)
    }

    /// Sets a bounded cross-process lock timeout for subsequent OTA transactions on this handle.
    pub fn with_lock_timeout(mut self, timeout: Duration) -> Self {
        self.lock_timeout = clamp_lock_timeout(timeout);
        self
    }

    fn init_internal(
        storage_dir: &Path,
        config: UpdateManagerConfig,
        trust_store: Arc<dyn AnchorTrustStore>,
        fail_on_persistence_error: bool,
        lock_timeout: Duration,
    ) -> Result<Self, String> {
        let updates_dir = storage_dir.join("Updates");
        let vault_namespace = compute_vault_namespace(&updates_dir);
        let bounded_timeout = clamp_lock_timeout(lock_timeout);

        // Acquire the cross-process OTA transaction lock (rank 3) BEFORE touching any directory,
        // state file, anchor, ledger, or OS credential vault entry. Never fall back to unlocked
        // or process-local execution.
        let tx_guard = match acquire_tx_lock(&updates_dir, bounded_timeout) {
            Ok(g) => g,
            Err(lock_err) => {
                let msg = format!(
                    "OTA cross-process lock unavailable during startup; updates disabled fail-closed: {lock_err}"
                );
                tracing::error!(target: "celestial_ota", "{msg}");
                if fail_on_persistence_error {
                    return Err(msg);
                }
                let backend = trust_store.backend_label().to_string();
                return Ok(Self {
                    updates_dir,
                    vault_namespace,
                    trust_store,
                    config: Arc::new(config),
                    key_config_error: None,
                    runtime: Arc::new(Mutex::new(RuntimeState {
                        phase: "error".to_string(),
                        persisted: PersistedUpdateState::default(),
                        latest_manifest: None,
                        latest_manifest_key_id: None,
                        latest_asset: None,
                        downloaded_bytes: 0,
                        total_bytes: 0,
                        last_error: Some(msg.clone()),
                        message: msg.clone(),
                        state_corrupted: false,
                        recovery_required: false,
                        vault_auth_unavailable: false,
                        persistence_error: Some(msg),
                        anchor_protection_mode: "unauthenticated_local".to_string(),
                        trust_store_backend: backend,
                        trust_store_error: None,
                        pending_recovery_state: None,
                        pending_recovery_target_generation: None,
                    })),
                    active_op: Arc::new(Mutex::new(None)),
                    cancel_flag: Arc::new(AtomicBool::new(false)),
                    lock_timeout: bounded_timeout,
                });
            }
        };
        let tx_ctx = OtaTxContext::from_guard(&tx_guard);
        let mut persistence_error: Option<String> = None;

        if let Err(e) = ensure_dir_no_reparse(&updates_dir) {
            let msg = format!(
                "Unsafe or inaccessible OTA directory '{}': {e}",
                updates_dir.display()
            );
            tracing::error!(target: "celestial_ota", "{msg}");
            if fail_on_persistence_error {
                return Err(msg);
            }
            persistence_error = Some(msg);
        } else {
            for sub in ["downloads", "staged", "backups"] {
                let sub_path = updates_dir.join(sub);
                if let Err(e) = ensure_dir_no_reparse(&sub_path) {
                    let msg = format!(
                        "Failed creating/verifying OTA directory '{}': {e}",
                        sub_path.display()
                    );
                    tracing::error!(target: "celestial_ota", "{msg}");
                    if fail_on_persistence_error {
                        return Err(msg);
                    }
                    persistence_error = Some(msg);
                    break;
                }
            }
        }

        let probe = Self::probe_trust_store(trust_store.as_ref(), &vault_namespace);
        let mut vault_key = probe.key;
        let mut vault_floor = probe.floor;
        let mut anchor_mode = probe.mode;
        let trust_store_backend = probe.backend;
        let mut trust_store_error = probe.error;
        let mut vault_corrupted = matches!(probe.state, VaultProbeState::Corrupted(_));
        let vault_unavailable = matches!(probe.state, VaultProbeState::Unavailable(_));
        let mut vault_pending = matches!(probe.state, VaultProbeState::PendingRecovery(_));
        let mut pending_recovery_state = vault_floor
            .pending_tx()
            .map(|tx| tx.state.as_str().to_string());
        let mut pending_recovery_target_generation =
            vault_floor.pending_tx().map(|tx| tx.target_gen);
        let existing_anchor_authenticated = Self::anchor_has_mac(&updates_dir);
        let existing_ledger_authenticated = Self::ledger_has_mac(&updates_dir);
        let persisted_anchor_authenticated =
            Self::peek_persisted_anchor_authenticated(&updates_dir);
        let existing_auth_evidence = existing_anchor_authenticated
            || existing_ledger_authenticated
            || vault_floor.is_some()
            || persisted_anchor_authenticated;
        let vault_key_missing_msg = match probe.state {
            VaultProbeState::MissingKey(ref msg) => Some(msg.clone()),
            VaultProbeState::Ready if vault_key.is_none() && existing_auth_evidence => Some(
                "OS credential vault OTA anchor key is missing on a previously authenticated installation (fail-closed). Explicit recovery authorization is required."
                    .to_string(),
            ),
            _ => None,
        };
        let mut vault_key_missing = vault_key_missing_msg.is_some();
        if let Some(ref msg) = vault_key_missing_msg {
            anchor_mode = "vault_corrupted".to_string();
            trust_store_error = Some(msg.clone());
        }
        let vault_policy_blocked = vault_unavailable
            && (config.require_authenticated_trust_store || existing_auth_evidence);
        let auth_required = vault_key.is_some()
            || existing_auth_evidence
            || config.require_authenticated_trust_store
            || vault_corrupted
            || vault_key_missing
            || vault_pending;
        let mut allow_state_quarantine = persistence_error.is_none() && !vault_pending;
        let mut allow_anchor_quarantine = persistence_error.is_none()
            && !vault_unavailable
            && !vault_corrupted
            && !vault_key_missing
            && !vault_pending;

        // Startup crash reconciliation for already-VaultCommitted transactions and healthy HmacV1
        // migrations: only runs when OS vault itself already authenticated the exact state!
        let mut startup_sync_err: Option<String> = None;
        if persistence_error.is_none() && !vault_unavailable && !vault_corrupted {
            if let ParsedVaultFloor::V2(ref vf) = vault_floor {
                if let Some(ref tx) = vf.pending_tx {
                    let can_auto_finish = match tx.state {
                        PendingTxState::VaultCommitted => {
                            (vf.key_state == VaultKeyState::Bound && vault_key.is_some())
                                || (vf.key_state == VaultKeyState::KeylessVaultPinned
                                    && vault_key.is_none())
                        }
                        _ => {
                            tx.tx_kind == PendingTxKind::V1ToV2Migration
                                && tx.migration_origin == Some(MigrationOrigin::HmacV1)
                                && vault_key.is_some()
                        }
                    };
                    if can_auto_finish {
                        let tmp_mgr = Self {
                            updates_dir: updates_dir.clone(),
                            vault_namespace: vault_namespace.clone(),
                            trust_store: trust_store.clone(),
                            config: Arc::new(config.clone()),
                            key_config_error: None,
                            runtime: Arc::new(Mutex::new(RuntimeState {
                                phase: "idle".to_string(),
                                persisted: PersistedUpdateState::default(),
                                latest_manifest: None,
                                latest_manifest_key_id: None,
                                latest_asset: None,
                                downloaded_bytes: 0,
                                total_bytes: 0,
                                last_error: None,
                                message: String::new(),
                                state_corrupted: true,
                                recovery_required: true,
                                vault_auth_unavailable: false,
                                persistence_error: None,
                                anchor_protection_mode: anchor_mode.clone(),
                                trust_store_backend: trust_store_backend.clone(),
                                trust_store_error: None,
                                pending_recovery_state: pending_recovery_state.clone(),
                                pending_recovery_target_generation,
                            })),
                            active_op: Arc::new(Mutex::new(None)),
                            cancel_flag: Arc::new(AtomicBool::new(false)),
                            lock_timeout: bounded_timeout,
                        };
                        let keep_locked = vf.key_state == VaultKeyState::KeylessVaultPinned;
                        let clear_reason = if tx.tx_kind == PendingTxKind::V1ToV2Migration {
                            None
                        } else {
                            Some(format!(
                                "Completed committed recovery transaction (gen={}).",
                                vf.committed_recovery_generation
                            ))
                        };
                        match tmp_mgr.finalize_pending_tx_inner(
                            &tx_ctx,
                            vf,
                            vault_key.as_ref(),
                            tx,
                            keep_locked,
                            clear_reason,
                            None,
                            Vec::new(),
                        ) {
                            Ok(_) => {
                                let re =
                                    Self::probe_trust_store(trust_store.as_ref(), &vault_namespace);
                                vault_key = re.key;
                                vault_floor = re.floor;
                                anchor_mode = re.mode;
                                trust_store_error = re.error;
                                vault_corrupted = matches!(re.state, VaultProbeState::Corrupted(_));
                                vault_pending =
                                    matches!(re.state, VaultProbeState::PendingRecovery(_));
                                vault_key_missing =
                                    matches!(re.state, VaultProbeState::MissingKey(_));
                                pending_recovery_state = vault_floor
                                    .pending_tx()
                                    .map(|p| p.state.as_str().to_string());
                                pending_recovery_target_generation =
                                    vault_floor.pending_tx().map(|p| p.target_gen);
                                allow_state_quarantine =
                                    persistence_error.is_none() && !vault_pending;
                                allow_anchor_quarantine = persistence_error.is_none()
                                    && !vault_corrupted
                                    && !vault_key_missing
                                    && !vault_pending;
                            }
                            Err(e) => {
                                startup_sync_err = Some(e);
                            }
                        }
                    }
                }
            }
        }

        let (mut persisted, load_corrupted, load_err) = Self::load_persisted_strict(
            &updates_dir,
            allow_state_quarantine,
            allow_anchor_quarantine,
            vault_key.as_ref(),
            &vault_floor,
            auth_required,
        );
        let mut state_corrupted = load_corrupted
            || persisted.state_corrupted
            || vault_corrupted
            || vault_key_missing
            || vault_pending
            || startup_sync_err.is_some();
        let mut recovery_required = load_corrupted
            || persisted.recovery_required
            || vault_corrupted
            || vault_key_missing
            || vault_pending
            || startup_sync_err.is_some();
        let mut initial_err = if let Some(ref se) = startup_sync_err {
            Some(se.clone())
        } else if vault_corrupted || vault_key_missing || vault_policy_blocked || vault_pending {
            trust_store_error.clone().or(load_err.clone())
        } else {
            load_err
                .clone()
                .or_else(|| persisted.recovery_reason.clone())
        };
        if vault_corrupted || vault_key_missing || vault_pending {
            persisted.state_corrupted = true;
            persisted.recovery_required = true;
            if initial_err.is_some() {
                persisted.recovery_reason = initial_err.clone();
            }
            state_corrupted = true;
            recovery_required = true;
        }

        let (mut initial_phase, mut initial_msg) = if let Some(ref p_err) = persistence_error {
            (
                "error".to_string(),
                format!("OTA persistence unavailable; updates disabled until resolved: {p_err}"),
            )
        } else if vault_pending {
            (
                "error".to_string(),
                format!(
                    "An OTA recovery transaction is pending ({}). Explicit fresh recovery authorization is required to finalize it.",
                    pending_recovery_state.as_deref().unwrap_or("pending")
                ),
            )
        } else if vault_key_missing {
            (
                "error".to_string(),
                format!(
                    "OS credential vault OTA anchor key is missing and locked fail-closed: {}",
                    trust_store_error.as_deref().unwrap_or("missing vault key")
                ),
            )
        } else if vault_corrupted {
            (
                "error".to_string(),
                format!(
                    "OS credential vault OTA entry is corrupted and locked fail-closed: {}",
                    trust_store_error.as_deref().unwrap_or("unknown error")
                ),
            )
        } else if vault_policy_blocked {
            (
                "error".to_string(),
                format!(
                    "Authenticated OS trust store is required but unavailable (fail-closed): {}",
                    trust_store_error.as_deref().unwrap_or("vault unavailable")
                ),
            )
        } else if state_corrupted || recovery_required {
            (
                "error".to_string(),
                "Update state is untrusted (corrupted, tampered, or missing after initialization) and locked. Explicit recovery authorization is required."
                    .to_string(),
            )
        } else {
            (
                "idle".to_string(),
                "Ready to check for updates.".to_string(),
            )
        };

        let mut pending_clear_install_status = false;
        let mut pending_remove_staged: Option<PathBuf> = None;
        let mut did_mutate_state = false;
        if load_corrupted
            && persistence_error.is_none()
            && !vault_corrupted
            && !vault_key_missing
            && !vault_policy_blocked
        {
            persisted.state_corrupted = true;
            persisted.recovery_required = true;
            if persisted.recovery_reason.is_none() {
                persisted.recovery_reason = load_err.clone();
            }
            did_mutate_state = true;
        }

        if persistence_error.is_none()
            && !state_corrupted
            && !recovery_required
            && !vault_policy_blocked
        {
            if let Some(pending_ver) = persisted.pending_install_version.clone() {
                let pending_build = persisted.pending_install_build.unwrap_or(0);
                let status_rec = read_install_status(&updates_dir);
                let installed_ok = match (
                    parse_semver_strict(&config.installed_version),
                    parse_semver_strict(&pending_ver),
                ) {
                    (Ok(inst), Ok(pend)) => {
                        cmp_version_with_build(&inst, config.installed_build, &pend, pending_build)
                            != Ordering::Less
                    }
                    _ => false,
                };

                if installed_ok {
                    persisted.install_outcome = Some("confirmed_installed".to_string());
                    persisted.pending_install_version = None;
                    persisted.pending_install_build = None;
                    persisted.pending_install_previous_version = None;
                    persisted.pending_install_started_at_ms = 0;
                    if let Some(ref old_staged) = persisted.staged_path {
                        let p = PathBuf::from(old_staged);
                        if Self::is_contained_in_dir(&p, &updates_dir.join("staged")) {
                            pending_remove_staged = Some(p);
                        }
                    }
                    persisted.staged_path = None;
                    persisted.staged_version = None;
                    persisted.staged_build = None;
                    persisted.staged_sequence = None;
                    persisted.staged_sha256 = None;
                    persisted.staged_package_kind = None;
                    persisted.staged_signature_hex = None;
                    persisted.staged_key_id = None;
                    pending_clear_install_status = true;
                    initial_phase = "installed".to_string();
                    initial_msg = format!(
                        "Update to CELESTIAL Mail {} confirmed after restart.",
                        config.installed_version
                    );
                    initial_err = None;
                    did_mutate_state = true;
                } else if let Some(rec) = status_rec {
                    if rec.state == "installer_failed" || rec.state == "helper_error" {
                        let detail = rec.error.unwrap_or_else(|| {
                            format!("Installer exited with {:?}", rec.exit_code)
                        });
                        persisted.install_outcome = Some("failed".to_string());
                        persisted.pending_install_version = None;
                        persisted.pending_install_build = None;
                        persisted.pending_install_started_at_ms = 0;
                        pending_clear_install_status = true;
                        initial_phase = "install_failed".to_string();
                        initial_msg = format!("Update to {pending_ver} failed: {detail}");
                        initial_err = Some(detail);
                        did_mutate_state = true;
                    } else {
                        initial_phase = "scheduled".to_string();
                        initial_msg = format!(
                            "Update to {pending_ver} was scheduled but is not yet confirmed on this version ({}).",
                            config.installed_version
                        );
                    }
                } else {
                    initial_phase = "install_failed".to_string();
                    initial_msg = format!(
                        "Previous update to {pending_ver} did not complete (running {}). Verified package remains staged if intact.",
                        config.installed_version
                    );
                    initial_err = Some(initial_msg.clone());
                    persisted.install_outcome = Some("failed".to_string());
                    persisted.pending_install_version = None;
                    persisted.pending_install_build = None;
                    did_mutate_state = true;
                }
            } else if let Some(rec) = read_install_status(&updates_dir) {
                // Reconcile orphaned install_status.json even if a crash prevented persisting
                // pending_install_version into state.json.
                let installed_ok = match (
                    parse_semver_strict(&config.installed_version),
                    parse_semver_strict(&rec.target_version),
                ) {
                    (Ok(inst), Ok(pend)) => {
                        cmp_version_with_build(
                            &inst,
                            config.installed_build,
                            &pend,
                            rec.target_build,
                        ) != Ordering::Less
                    }
                    _ => false,
                };
                if installed_ok {
                    persisted.install_outcome = Some("confirmed_installed".to_string());
                    if let Some(ref old_staged) = persisted.staged_path {
                        let p = PathBuf::from(old_staged);
                        if Self::is_contained_in_dir(&p, &updates_dir.join("staged")) {
                            pending_remove_staged = Some(p);
                        }
                    }
                    persisted.staged_path = None;
                    persisted.staged_version = None;
                    persisted.staged_build = None;
                    persisted.staged_sequence = None;
                    persisted.staged_sha256 = None;
                    persisted.staged_package_kind = None;
                    persisted.staged_signature_hex = None;
                    persisted.staged_key_id = None;
                    pending_clear_install_status = true;
                    initial_phase = "installed".to_string();
                    initial_msg = format!(
                        "Update to CELESTIAL Mail {} confirmed after restart.",
                        config.installed_version
                    );
                    initial_err = None;
                    did_mutate_state = true;
                } else if rec.state == "installer_failed" || rec.state == "helper_error" {
                    let detail = rec
                        .error
                        .unwrap_or_else(|| format!("Installer exited with {:?}", rec.exit_code));
                    persisted.install_outcome = Some("failed".to_string());
                    pending_clear_install_status = true;
                    initial_phase = "install_failed".to_string();
                    initial_msg = format!("Update to {} failed: {detail}", rec.target_version);
                    initial_err = Some(detail);
                    did_mutate_state = true;
                } else if rec.state == "scheduled" {
                    initial_phase = "scheduled".to_string();
                    initial_msg = format!(
                        "Update to {} was scheduled but is not yet confirmed on this version ({}).",
                        rec.target_version, config.installed_version
                    );
                }
            }
        } else if let Some(ref p_err) = persistence_error {
            initial_err = Some(p_err.clone());
        }

        let mut initial_downloaded: u64 = 0;
        let mut initial_total: u64 = 0;
        if persistence_error.is_none()
            && !state_corrupted
            && !recovery_required
            && (initial_phase == "idle" || initial_phase == "install_failed")
        {
            if let (Some(sv), Some(sp), Some(ss)) = (
                persisted.staged_version.clone(),
                persisted.staged_path.clone(),
                persisted.staged_sha256.clone(),
            ) {
                let staged_p = PathBuf::from(&sp);
                let contained = Self::is_contained_in_dir(&staged_p, &updates_dir.join("staged"));
                if contained && parse_semver_strict(&sv).is_ok() {
                    if let Ok(sz) = verify_staged_package(&staged_p, &ss) {
                        initial_downloaded = sz;
                        initial_total = sz;
                        if initial_phase == "idle" {
                            initial_phase = "ready_to_install".to_string();
                            initial_msg = format!("Update {sv} verified and ready to install.");
                        }
                    } else {
                        persisted.staged_path = None;
                        persisted.staged_version = None;
                        persisted.staged_build = None;
                        persisted.staged_sequence = None;
                        persisted.staged_sha256 = None;
                        persisted.staged_package_kind = None;
                        persisted.staged_signature_hex = None;
                        persisted.staged_key_id = None;
                        did_mutate_state = true;
                    }
                } else {
                    persisted.staged_path = None;
                    persisted.staged_version = None;
                    persisted.staged_build = None;
                    persisted.staged_sequence = None;
                    persisted.staged_sha256 = None;
                    persisted.staged_package_kind = None;
                    persisted.staged_signature_hex = None;
                    persisted.staged_key_id = None;
                    did_mutate_state = true;
                }
            } else if let Some(ref part_name) = persisted.partial_file_name {
                if let Ok(safe) = validate_safe_filename(part_name) {
                    let p = updates_dir.join("downloads").join(format!("{safe}.part"));
                    if let Ok(meta) = std::fs::metadata(p) {
                        initial_downloaded = meta.len();
                    }
                }
            }
        }

        let manager = Self {
            updates_dir: updates_dir.clone(),
            vault_namespace,
            trust_store,
            config: Arc::new(config),
            key_config_error: None,
            runtime: Arc::new(Mutex::new(RuntimeState {
                phase: initial_phase,
                persisted,
                latest_manifest: None,
                latest_manifest_key_id: None,
                latest_asset: None,
                downloaded_bytes: initial_downloaded,
                total_bytes: initial_total,
                last_error: initial_err,
                message: initial_msg,
                state_corrupted,
                recovery_required,
                vault_auth_unavailable: vault_policy_blocked,
                persistence_error: persistence_error.clone(),
                anchor_protection_mode: anchor_mode,
                trust_store_backend,
                trust_store_error,
                pending_recovery_state,
                pending_recovery_target_generation,
            })),
            active_op: Arc::new(Mutex::new(None)),
            cancel_flag: Arc::new(AtomicBool::new(false)),
            lock_timeout: bounded_timeout,
        };

        if did_mutate_state && persistence_error.is_none() {
            let snapshot_to_save = manager.runtime.lock().unwrap().persisted.clone();
            match manager.save_persisted_tx(&tx_ctx, &snapshot_to_save) {
                Ok(used_vault_auth) => {
                    if used_vault_auth {
                        let mut g = manager.runtime.lock().unwrap();
                        g.persisted.anchor_authenticated = true;
                        g.persisted.vault_key_id = vault_key.as_ref().map(compute_vault_key_id_hex);
                    }
                    if pending_clear_install_status {
                        clear_install_status(&updates_dir);
                        cleanup_pending_install_artifacts(&updates_dir);
                    }
                    if let Some(old_staged) = pending_remove_staged {
                        let _ = std::fs::remove_file(old_staged);
                    }
                }
                Err(err) => {
                    let msg = format!(
                        "Failed persisting startup OTA reconciliation state (reconciliation NOT confirmed; pending install preserved for next restart): {err}"
                    );
                    tracing::error!(target: "celestial_ota", "{msg}");
                    if fail_on_persistence_error {
                        return Err(msg);
                    }
                    let (orig_persisted, orig_corrupted, _) = Self::load_persisted_strict(
                        &updates_dir,
                        false,
                        false,
                        vault_key.as_ref(),
                        &vault_floor,
                        auth_required,
                    );
                    let mut g = manager.runtime.lock().unwrap();
                    g.persisted = orig_persisted;
                    g.state_corrupted = state_corrupted || orig_corrupted;
                    g.recovery_required = recovery_required || orig_corrupted;
                    g.persistence_error = Some(msg.clone());
                    g.phase = "error".to_string();
                    g.last_error = Some(msg.clone());
                    g.message = msg;
                }
            }
        } else if !state_corrupted
            && !recovery_required
            && !vault_policy_blocked
            && !vault_pending
            && persistence_error.is_none()
            && vault_key.is_some()
        {
            let live_key = vault_key.as_ref().unwrap();
            let live_kid = compute_vault_key_id(live_key);
            // 1. Healthy legacy v1 installation -> explicit, crash-safe v1-to-v2 migration!
            if let ParsedVaultFloor::LegacyV1(ref v1_floor) = vault_floor {
                let mig_res = manager.migrate_healthy_v1_to_v2(&tx_ctx, v1_floor, live_key);
                if let Err(err) = mig_res {
                    let msg = format!("Failed migrating healthy v1 OTA trust state to v2: {err}");
                    tracing::error!(target: "celestial_ota", "{msg}");
                    if fail_on_persistence_error {
                        return Err(msg);
                    }
                    let mut g = manager.runtime.lock().unwrap();
                    manager.record_persistence_failure(&mut g, &msg);
                } else {
                    let re_floor = Self::probe_trust_store(
                        manager.trust_store.as_ref(),
                        &manager.vault_namespace,
                    )
                    .floor;
                    let mut g = manager.runtime.lock().unwrap();
                    g.persisted.anchor_authenticated = true;
                    g.persisted.vault_key_id = Some(hex::encode(live_kid));
                    if let ParsedVaultFloor::V2(vf2) = re_floor {
                        g.persisted.consumed_recovery_ledger_sha256 =
                            vf2.committed_ledger_env_sha256.map(hex::encode);
                        g.persisted.consumed_recovery_ledger_payload_sha256 =
                            vf2.committed_ledger_payload_sha256.map(hex::encode);
                    }
                }
            } else {
                // 2. Crash-consistency reconciliation for normal updates: if a prior normal update
                //    crashed after writing the HMAC-authenticated `.replay_anchor.json` but before
                //    updating the OS-vault floor, monotonically advance the vault floor ONLY when
                //    `pending_tx == None` and all recovery metadata + key_id match.
                let (loaded_anchor, anchor_corrupt, _) = Self::load_replay_anchor_typed(
                    &updates_dir,
                    false,
                    Some(live_key),
                    match vault_floor {
                        ParsedVaultFloor::V2(ref vf) => vf.committed_key_id.as_ref(),
                        _ => Some(&live_kid),
                    },
                    None,
                    true,
                    matches!(vault_floor, ParsedVaultFloor::V2(_)),
                );
                if let Some(loaded) = loaded_anchor.filter(|_| !anchor_corrupt) {
                    let anchor = loaded.as_replay_anchor();
                    let anchor_env_sha = match loaded {
                        LoadedAnchorKind::V2(_, _, sha) => Some(sha),
                        LoadedAnchorKind::LegacyV1(_) => None,
                    };
                    let can_sync_floor = match vault_floor {
                        ParsedVaultFloor::None => {
                            anchor.consumed_recovery_count == 0
                                && !Self::ledger_is_unauth_v2(&updates_dir)
                                && !Self::ledger_is_unauth_v1(&updates_dir)
                        }
                        ParsedVaultFloor::V2(ref vf) => {
                            vf.pending_tx.is_none()
                                && vf.key_state == VaultKeyState::Bound
                                && vf.committed_key_id == Some(live_kid)
                                && anchor.recovery_generation == vf.committed_recovery_generation
                                && anchor.consumed_recovery_count
                                    == vf.committed_consumed_recovery_count
                                && anchor.consumed_recovery_ledger_sha256
                                    == vf.committed_ledger_env_sha256.map(hex::encode)
                                && {
                                    let vf_a = vault_floor.as_replay_anchor().unwrap();
                                    Self::anchor_strictly_ahead_of_floor(&anchor, &vf_a)
                                        || (anchor.updated_at_ms > vf.committed_updated_at_ms
                                            && Self::anchor_not_behind_floor(&anchor, &vf_a))
                                }
                        }
                        ParsedVaultFloor::LegacyV1(_) => false,
                    };
                    if can_sync_floor {
                        if let Ok(floors) = channel_floors_from_maps(
                            &anchor.last_sequence_by_channel,
                            &anchor.last_version_by_channel,
                            &anchor.last_build_by_channel,
                        ) {
                            let (env_sha, payload_sha) = match vault_floor {
                                ParsedVaultFloor::V2(ref vf) => (
                                    vf.committed_ledger_env_sha256,
                                    vf.committed_ledger_payload_sha256,
                                ),
                                _ => (None, None),
                            };
                            let vf_next = VaultFloorV2 {
                                schema_version: 2,
                                key_state: VaultKeyState::Bound,
                                committed_recovery_generation: anchor.recovery_generation,
                                committed_consumed_recovery_count: anchor.consumed_recovery_count,
                                committed_updated_at_ms: anchor.updated_at_ms,
                                committed_channels: floors,
                                committed_ledger_env_sha256: env_sha,
                                committed_ledger_payload_sha256: payload_sha,
                                committed_key_id: Some(live_kid),
                                committed_anchor_env_sha256: anchor_env_sha,
                                pending_tx: None,
                            };
                            match vf_next.encode_compact().and_then(|encoded| {
                                manager
                                    .trust_store
                                    .store_floor(&manager.vault_namespace, &encoded)
                            }) {
                                Ok(()) => {}
                                Err(err) => {
                                    let msg = format!(
                                        "Failed reconciling OS vault floor upward from authenticated replay anchor: {err}"
                                    );
                                    tracing::error!(target: "celestial_ota", "{msg}");
                                    if fail_on_persistence_error {
                                        return Err(msg);
                                    }
                                    let mut g = manager.runtime.lock().unwrap();
                                    manager.record_persistence_failure(&mut g, &msg);
                                }
                            }
                        }
                    }
                }
            }
        }

        Ok(manager)
    }

    fn probe_trust_store(store: &dyn AnchorTrustStore, namespace: &str) -> VaultProbeResult {
        let backend = store.backend_label().to_string();
        let key = match store.load_key(namespace) {
            Ok(Some(k)) => Some(k),
            Ok(None) => None,
            Err(e) if e.starts_with(VAULT_CORRUPTED_PREFIX) => {
                return VaultProbeResult {
                    key: None,
                    floor: ParsedVaultFloor::None,
                    mode: "vault_corrupted".to_string(),
                    backend,
                    error: Some(e.clone()),
                    state: VaultProbeState::Corrupted(e),
                };
            }
            Err(e) => {
                return VaultProbeResult {
                    key: None,
                    floor: ParsedVaultFloor::None,
                    mode: "unauthenticated_local".to_string(),
                    backend,
                    error: Some(e.clone()),
                    state: VaultProbeState::Unavailable(e),
                };
            }
        };
        let floor = match store.load_floor(namespace) {
            Ok(Some(raw)) => {
                let utf16_bytes = raw.encode_utf16().count() * 2;
                if raw.is_empty() || utf16_bytes > MAX_VAULT_FLOOR_UTF16_BYTES {
                    let msg = format!(
                        "{VAULT_CORRUPTED_PREFIX} Stored OS vault replay floor size invalid ({utf16_bytes} UTF-16 bytes)."
                    );
                    return VaultProbeResult {
                        key,
                        floor: ParsedVaultFloor::None,
                        mode: "vault_corrupted".to_string(),
                        backend,
                        error: Some(msg.clone()),
                        state: VaultProbeState::Corrupted(msg),
                    };
                }
                if VaultFloorV2::is_v2_encoded(&raw) {
                    match VaultFloorV2::decode_compact(&raw) {
                        Ok(vf2) => ParsedVaultFloor::V2(Box::new(vf2)),
                        Err(de) => {
                            let msg = format!(
                                "{VAULT_CORRUPTED_PREFIX} Stored OS vault VaultFloorV2 is corrupted: {de}"
                            );
                            return VaultProbeResult {
                                key,
                                floor: ParsedVaultFloor::None,
                                mode: "vault_corrupted".to_string(),
                                backend,
                                error: Some(msg.clone()),
                                state: VaultProbeState::Corrupted(msg),
                            };
                        }
                    }
                } else {
                    match serde_json::from_str::<VaultFloorSnapshot>(&raw) {
                        Ok(parsed) => {
                            let anchor = parsed.into_replay_anchor();
                            if let Err(ve) = validate_replay_anchor_fields(&anchor) {
                                let msg = format!(
                                    "{VAULT_CORRUPTED_PREFIX} Stored OS vault replay floor metadata is invalid: {ve}"
                                );
                                return VaultProbeResult {
                                    key,
                                    floor: ParsedVaultFloor::None,
                                    mode: "vault_corrupted".to_string(),
                                    backend,
                                    error: Some(msg.clone()),
                                    state: VaultProbeState::Corrupted(msg),
                                };
                            }
                            ParsedVaultFloor::LegacyV1(Box::new(anchor))
                        }
                        Err(pe) => {
                            let msg = format!(
                                "{VAULT_CORRUPTED_PREFIX} Stored OS vault replay floor JSON is corrupted: {pe}"
                            );
                            return VaultProbeResult {
                                key,
                                floor: ParsedVaultFloor::None,
                                mode: "vault_corrupted".to_string(),
                                backend,
                                error: Some(msg.clone()),
                                state: VaultProbeState::Corrupted(msg),
                            };
                        }
                    }
                }
            }
            Ok(None) => ParsedVaultFloor::None,
            Err(e) if e.starts_with(VAULT_CORRUPTED_PREFIX) => {
                return VaultProbeResult {
                    key,
                    floor: ParsedVaultFloor::None,
                    mode: "vault_corrupted".to_string(),
                    backend,
                    error: Some(e.clone()),
                    state: VaultProbeState::Corrupted(e),
                };
            }
            Err(e) => {
                return VaultProbeResult {
                    key,
                    floor: ParsedVaultFloor::None,
                    mode: "unauthenticated_local".to_string(),
                    backend,
                    error: Some(e.clone()),
                    state: VaultProbeState::Unavailable(e),
                };
            }
        };

        // Strict key identity + key state + pending transaction validation.
        match floor {
            ParsedVaultFloor::V2(ref vf) => {
                if let Some(ref tx) = vf.pending_tx {
                    let key_check_err = Self::validate_key_against_pending_tx(key.as_ref(), vf, tx);
                    if let Some(msg) = key_check_err {
                        return VaultProbeResult {
                            key,
                            floor,
                            mode: "vault_corrupted".to_string(),
                            backend,
                            error: Some(msg.clone()),
                            state: VaultProbeState::Corrupted(msg),
                        };
                    }
                    let msg = format!(
                        "Pending OTA recovery transaction ({}, target_gen={}) requires completion.",
                        tx.state.as_str(),
                        tx.target_gen
                    );
                    return VaultProbeResult {
                        key,
                        floor,
                        mode: if key.is_some() {
                            store.mode_label().to_string()
                        } else {
                            "vault_corrupted".to_string()
                        },
                        backend,
                        error: Some(msg.clone()),
                        state: VaultProbeState::PendingRecovery(msg),
                    };
                }
                match vf.key_state {
                    VaultKeyState::Bound => {
                        let expected_kid = vf.committed_key_id.as_ref().unwrap();
                        match key {
                            None => {
                                let msg = "OS credential vault OTA anchor key is missing while a trusted vault replay floor exists (fail-closed). Explicit recovery authorization is required."
                                    .to_string();
                                return VaultProbeResult {
                                    key: None,
                                    floor,
                                    mode: "vault_corrupted".to_string(),
                                    backend,
                                    error: Some(msg.clone()),
                                    state: VaultProbeState::MissingKey(msg),
                                };
                            }
                            Some(ref k) if !verify_key_id_matches(k, expected_kid) => {
                                let msg = format!(
                                    "{VAULT_CORRUPTED_PREFIX} OS credential vault key identity does not match committed vault key_id (key substitution rejected)."
                                );
                                return VaultProbeResult {
                                    key,
                                    floor,
                                    mode: "vault_corrupted".to_string(),
                                    backend,
                                    error: Some(msg.clone()),
                                    state: VaultProbeState::Corrupted(msg),
                                };
                            }
                            Some(_) => {}
                        }
                    }
                    VaultKeyState::MissingConfirmed => match key {
                        None => {
                            let msg = "OS credential vault OTA anchor key is confirmed missing (fail-closed). Explicit recovery authorization is required."
                                .to_string();
                            return VaultProbeResult {
                                key: None,
                                floor,
                                mode: "vault_corrupted".to_string(),
                                backend,
                                error: Some(msg.clone()),
                                state: VaultProbeState::MissingKey(msg),
                            };
                        }
                        Some(ref k)
                            if vf
                                .committed_key_id
                                .as_ref()
                                .is_some_and(|cid| verify_key_id_matches(k, cid)) =>
                        {
                            let msg = format!(
                                "{VAULT_CORRUPTED_PREFIX} Original OS vault key reappeared while vault key_state is missing_confirmed."
                            );
                            return VaultProbeResult {
                                key,
                                floor,
                                mode: "vault_corrupted".to_string(),
                                backend,
                                error: Some(msg.clone()),
                                state: VaultProbeState::Corrupted(msg),
                            };
                        }
                        Some(_) => {
                            let msg = format!(
                                "{VAULT_CORRUPTED_PREFIX} Unexpected OS vault key present while vault key_state is missing_confirmed."
                            );
                            return VaultProbeResult {
                                key,
                                floor,
                                mode: "vault_corrupted".to_string(),
                                backend,
                                error: Some(msg.clone()),
                                state: VaultProbeState::Corrupted(msg),
                            };
                        }
                    },
                    VaultKeyState::KeylessVaultPinned => {
                        if key.is_some() {
                            let msg = format!(
                                "{VAULT_CORRUPTED_PREFIX} Unexpected OS vault key present while vault is in keyless_vault_pinned state."
                            );
                            return VaultProbeResult {
                                key,
                                floor,
                                mode: "vault_corrupted".to_string(),
                                backend,
                                error: Some(msg.clone()),
                                state: VaultProbeState::Corrupted(msg),
                            };
                        }
                        let msg = "OS credential vault OTA anchor key is missing (keyless vault-pinned state; explicit recovery authorization is required to establish a new key)."
                            .to_string();
                        return VaultProbeResult {
                            key: None,
                            floor,
                            mode: "vault_corrupted".to_string(),
                            backend,
                            error: Some(msg.clone()),
                            state: VaultProbeState::MissingKey(msg),
                        };
                    }
                    VaultKeyState::None => {
                        if key.is_some() {
                            let msg = format!(
                                "{VAULT_CORRUPTED_PREFIX} Unexpected OS vault key present while vault key_state is none."
                            );
                            return VaultProbeResult {
                                key,
                                floor,
                                mode: "vault_corrupted".to_string(),
                                backend,
                                error: Some(msg.clone()),
                                state: VaultProbeState::Corrupted(msg),
                            };
                        }
                    }
                }
            }
            ParsedVaultFloor::LegacyV1(_) => {
                if key.is_none() {
                    let msg = "OS credential vault OTA anchor key is missing while a trusted vault replay floor exists (fail-closed). Explicit recovery authorization is required."
                        .to_string();
                    return VaultProbeResult {
                        key: None,
                        floor,
                        mode: "vault_corrupted".to_string(),
                        backend,
                        error: Some(msg.clone()),
                        state: VaultProbeState::MissingKey(msg),
                    };
                }
            }
            ParsedVaultFloor::None => {}
        }

        VaultProbeResult {
            key,
            floor,
            mode: store.mode_label().to_string(),
            backend,
            error: None,
            state: VaultProbeState::Ready,
        }
    }

    fn validate_key_against_pending_tx(
        key: Option<&[u8; 32]>,
        vf: &VaultFloorV2,
        tx: &PendingRecoveryTx,
    ) -> Option<String> {
        match tx.tx_kind {
            PendingTxKind::NormalRecovery => {
                let expected = tx.prev_key_id.as_ref()?;
                match key {
                    None => None, // Handled as missing-key pending recovery (fail closed, finalizable).
                    Some(k) if verify_key_id_matches(k, expected) => None,
                    Some(_) => Some(format!(
                        "{VAULT_CORRUPTED_PREFIX} OS vault key does not match pending normal recovery key_id (key substitution rejected)."
                    )),
                }
            }
            PendingTxKind::RekeyRecovery => {
                if tx.state == PendingTxState::FinalizingPinPromoted
                    || tx.target_auth_state == AuthState::KeylessVaultPinned
                {
                    if key.is_some() {
                        return Some(format!(
                            "{VAULT_CORRUPTED_PREFIX} Unexpected OS vault key present during keyless pending recovery ({}).",
                            tx.state.as_str()
                        ));
                    }
                    return None;
                }
                let Some(k) = key else {
                    return None; // Replacement key absent (never stored or vanished); handled deterministically.
                };
                if let Some(ref target_kid) = tx.target_key_id {
                    if verify_key_id_matches(k, target_kid) {
                        return None;
                    }
                }
                if let Some(ref prev_kid) = tx.prev_key_id {
                    if verify_key_id_matches(k, prev_kid) {
                        return Some(format!(
                            "{VAULT_CORRUPTED_PREFIX} Old OS vault key reappeared during incompatible pending re-key ({}).",
                            tx.state.as_str()
                        ));
                    }
                }
                Some(format!(
                    "{VAULT_CORRUPTED_PREFIX} Unexpected or substituted OS vault key present during pending re-key ({}).",
                    tx.state.as_str()
                ))
            }
            PendingTxKind::V1ToV2Migration => {
                if tx.state == PendingTxState::VaultCommitted {
                    return match (vf.key_state, key) {
                        (VaultKeyState::Bound, Some(k))
                            if vf
                                .committed_key_id
                                .as_ref()
                                .is_some_and(|cid| verify_key_id_matches(k, cid)) =>
                        {
                            None
                        }
                        // Allow missing-key recovery so Step E can latch MissingConfirmed and clear pending_tx.
                        (VaultKeyState::Bound, None) => None,
                        (VaultKeyState::KeylessVaultPinned, None) => None,
                        _ => Some(format!(
                            "{VAULT_CORRUPTED_PREFIX} OS vault key contradicts VaultCommitted migration key_state."
                        )),
                    };
                }
                match tx.target_auth_state {
                    AuthState::KeylessVaultPinned => {
                        if key.is_some() {
                            return Some(format!(
                                "{VAULT_CORRUPTED_PREFIX} Unexpected OS vault key present during keyless v1-to-v2 migration."
                            ));
                        }
                        None
                    }
                    AuthState::HmacBound => match key {
                        None => None,
                        Some(k)
                            if tx
                                .target_key_id
                                .as_ref()
                                .is_some_and(|tid| verify_key_id_matches(k, tid)) =>
                        {
                            None
                        }
                        Some(_) => Some(format!(
                            "{VAULT_CORRUPTED_PREFIX} Unexpected OS vault key present during v1-to-v2 migration."
                        )),
                    },
                    _ => Some(format!(
                        "{VAULT_CORRUPTED_PREFIX} Invalid target_auth_state during v1-to-v2 migration."
                    )),
                }
            }
        }
    }

    fn ensure_or_create_vault_key_checked(
        &self,
        prior_auth_evidence: bool,
    ) -> Result<Option<[u8; 32]>, String> {
        let probe = Self::probe_trust_store(self.trust_store.as_ref(), &self.vault_namespace);
        match probe.state {
            VaultProbeState::Corrupted(e) => Err(e),
            VaultProbeState::MissingKey(e) => Err(e),
            VaultProbeState::PendingRecovery(e) => Err(e),
            VaultProbeState::Unavailable(e) => {
                if prior_auth_evidence || self.config.require_authenticated_trust_store {
                    Err(e)
                } else {
                    Ok(None)
                }
            }
            VaultProbeState::Ready => {
                if let Some(k) = probe.key {
                    return Ok(Some(k));
                }
                if prior_auth_evidence || probe.floor.is_some() {
                    return Err(
                        "OS credential vault OTA anchor key is missing on a previously authenticated installation. Refusing to auto-replace the key or downgrade authentication; explicit recovery authorization is required."
                            .to_string(),
                    );
                }
                let new_key = random_bytes_32()?;
                match self.trust_store.store_key(&self.vault_namespace, &new_key) {
                    Ok(()) => Ok(Some(new_key)),
                    Err(e) => {
                        if self.config.require_authenticated_trust_store
                            || e.starts_with(VAULT_CORRUPTED_PREFIX)
                        {
                            Err(e)
                        } else {
                            Ok(None)
                        }
                    }
                }
            }
        }
    }

    fn anchor_has_mac(updates_dir: &Path) -> bool {
        let anchor_path = Self::replay_anchor_path(updates_dir);
        let Ok(raw) = read_bounded_string(&anchor_path, MAX_ANCHOR_FILE_BYTES) else {
            return false;
        };
        if let Ok(env2) = serde_json::from_str::<
            crate::updates::recovery_protocol::AuthenticatedReplayAnchorV2,
        >(&raw)
        {
            if env2.format == ANCHOR_ENVELOPE_FORMAT_V2 {
                return env2.auth_state == AuthState::HmacBound || env2.mac_hex.is_some();
            }
        }
        let Ok(env) = serde_json::from_str::<AuthenticatedReplayAnchor>(&raw) else {
            return false;
        };
        env.format == ANCHOR_ENVELOPE_FORMAT_V1 && env.mac_hex.is_some()
    }

    fn ledger_has_mac(updates_dir: &Path) -> bool {
        let path = Self::recovery_ledger_path(updates_dir);
        let Ok(raw) = read_bounded_string(&path, MAX_RECOVERY_LEDGER_BYTES) else {
            return false;
        };
        if let Ok(env2) = serde_json::from_str::<
            crate::updates::recovery_protocol::AuthenticatedRecoveryLedgerV2,
        >(&raw)
        {
            if env2.format == RECOVERY_LEDGER_FORMAT_V2 {
                return env2.auth_state == AuthState::HmacBound || env2.mac_hex.is_some();
            }
        }
        let Ok(env) = serde_json::from_str::<AuthenticatedRecoveryLedger>(&raw) else {
            return false;
        };
        env.format == RECOVERY_LEDGER_FORMAT_V1 && env.mac_hex.is_some()
    }

    fn ledger_is_unauth_v1(updates_dir: &Path) -> bool {
        let path = Self::recovery_ledger_path(updates_dir);
        let Ok(raw) = read_bounded_string(&path, MAX_RECOVERY_LEDGER_BYTES) else {
            return false;
        };
        serde_json::from_str::<AuthenticatedRecoveryLedger>(&raw)
            .map(|e| e.format == RECOVERY_LEDGER_FORMAT_V1 && e.mac_hex.is_none())
            .unwrap_or(false)
    }

    fn ledger_is_unauth_v2(updates_dir: &Path) -> bool {
        let path = Self::recovery_ledger_path(updates_dir);
        let Ok(raw) = read_bounded_string(&path, MAX_RECOVERY_LEDGER_BYTES) else {
            return false;
        };
        serde_json::from_str::<crate::updates::recovery_protocol::AuthenticatedRecoveryLedgerV2>(
            &raw,
        )
        .map(|e| {
            e.format == RECOVERY_LEDGER_FORMAT_V2
                && e.auth_state == AuthState::LegacyUnauthenticated
                && e.key_id.is_none()
                && e.mac_hex.is_none()
        })
        .unwrap_or(false)
    }

    fn ledger_is_v1(updates_dir: &Path) -> bool {
        let path = Self::recovery_ledger_path(updates_dir);
        let Ok(raw) = read_bounded_string(&path, MAX_RECOVERY_LEDGER_BYTES) else {
            return false;
        };
        serde_json::from_str::<AuthenticatedRecoveryLedger>(&raw)
            .map(|e| e.format == RECOVERY_LEDGER_FORMAT_V1)
            .unwrap_or(false)
    }

    fn peek_persisted_anchor_authenticated(updates_dir: &Path) -> bool {
        let Ok(raw) = read_bounded_string(&Self::state_path(updates_dir), MAX_STATE_FILE_BYTES)
        else {
            return false;
        };
        serde_json::from_str::<PersistedUpdateState>(&raw)
            .map(|s| s.anchor_authenticated)
            .unwrap_or(false)
    }

    fn recovery_ledger_path(updates_dir: &Path) -> PathBuf {
        updates_dir.join(RECOVERY_LEDGER_NAME)
    }

    fn staged_ledger_path(updates_dir: &Path) -> PathBuf {
        updates_dir.join(RECOVERY_LEDGER_STAGED_NAME)
    }

    fn load_and_verify_recovery_ledger_v1(
        updates_dir: &Path,
        auth_mode: LedgerAuthMode<'_>,
        pinned_sha256: Option<&str>,
        min_count: u64,
    ) -> Result<Option<(RecoveryLedger, [u8; 32])>, String> {
        let path = Self::recovery_ledger_path(updates_dir);
        if !path.exists() {
            if pinned_sha256.is_some() || min_count > 0 {
                return Err(
                    "Recovery ledger .recovery_ledger.json is missing while prior recoveries are recorded (fail-closed)."
                        .to_string(),
                );
            }
            return Ok(None);
        }
        if matches!(auth_mode, LedgerAuthMode::RequireAuthUnavailable) {
            return Err(
                "Recovery ledger cannot be authenticated because the OS vault key is missing or unavailable (fail-closed)."
                    .to_string(),
            );
        }
        let raw_bytes = read_bounded_bytes(&path, MAX_RECOVERY_LEDGER_BYTES)
            .map_err(|e| format!("Failed reading recovery ledger: {e}"))?;
        let actual_sha = sha256_bytes(&raw_bytes);
        let actual_sha_hex = hex::encode(actual_sha);
        if matches!(auth_mode, LedgerAuthMode::RequireVaultPin) && pinned_sha256.is_none() {
            return Err(
                "Recovery ledger cannot be authenticated without an OS vault key or vault-pinned ledger SHA-256 digest (fail-closed)."
                    .to_string(),
            );
        }
        if let Some(expected_sha) = pinned_sha256 {
            let expected_norm = expected_sha.trim().to_ascii_lowercase();
            if !is_valid_sha256_hex(&expected_norm) {
                return Err(
                    "Pinned recovery ledger SHA-256 digest is malformed (fail-closed).".to_string(),
                );
            }
            if !constant_time_eq(actual_sha_hex.as_bytes(), expected_norm.as_bytes()) {
                return Err(
                    "Recovery ledger SHA-256 does not match OS vault pin (possible tampering or mid-recovery crash)."
                        .to_string(),
                );
            }
        }
        let env: AuthenticatedRecoveryLedger = serde_json::from_slice(&raw_bytes)
            .map_err(|e| format!("Recovery ledger envelope is malformed JSON: {e}"))?;
        if env.format != RECOVERY_LEDGER_FORMAT_V1 {
            return Err(format!(
                "Unexpected recovery ledger format '{}'.",
                env.format
            ));
        }
        let payload_b64 = env.payload_b64.trim();
        match auth_mode {
            LedgerAuthMode::RequireHmac(key) => {
                let Some(ref mac_hex) = env.mac_hex else {
                    return Err(
                        "Recovery ledger is missing required HMAC-SHA256 authentication tag."
                            .to_string(),
                    );
                };
                if !verify_hmac_sha256_hex(key, payload_b64.as_bytes(), mac_hex) {
                    return Err(
                        "Recovery ledger HMAC-SHA256 verification failed (local tampering detected)."
                            .to_string(),
                    );
                }
            }
            LedgerAuthMode::RequireVaultPin => {
                if let Some(ref mac_hex) = env.mac_hex {
                    if !is_valid_sha256_hex(mac_hex) {
                        return Err(
                            "Recovery ledger has malformed HMAC-SHA256 authentication tag."
                                .to_string(),
                        );
                    }
                }
            }
            LedgerAuthMode::UnauthenticatedLocal => {}
            LedgerAuthMode::RequireAuthUnavailable => unreachable!(),
        }
        let decoded = BASE64
            .decode(payload_b64.as_bytes())
            .map_err(|_| "Recovery ledger base64 payload is malformed.".to_string())?;
        let ledger: RecoveryLedger = serde_json::from_slice(&decoded)
            .map_err(|e| format!("Recovery ledger JSON payload is invalid: {e}"))?;
        validate_recovery_ledger_entries(&ledger, min_count)?;
        Ok(Some((ledger, actual_sha)))
    }

    #[allow(clippy::too_many_arguments)]
    fn load_and_verify_recovery_ledger_unified(
        updates_dir: &Path,
        auth_mode: LedgerAuthMode<'_>,
        expected_key_id: Option<&[u8; 32]>,
        pinned_env_sha256: Option<[u8; 32]>,
        pinned_payload_sha256: Option<[u8; 32]>,
        expected_count: Option<u64>,
        min_count: u64,
        expected_exact_gen: Option<u64>,
        reject_v1: bool,
    ) -> Result<Option<LoadedLedgerUnified>, String> {
        let path = Self::recovery_ledger_path(updates_dir);
        if !path.exists() {
            if pinned_env_sha256.is_some() || min_count > 0 {
                return Err(
                    "Recovery ledger .recovery_ledger.json is missing while prior recoveries are recorded (fail-closed)."
                        .to_string(),
                );
            }
            return Ok(None);
        }
        let raw_bytes = read_bounded_bytes(&path, MAX_RECOVERY_LEDGER_BYTES)
            .map_err(|e| format!("Failed reading recovery ledger: {e}"))?;
        let is_v2 = serde_json::from_slice::<EnvelopeFormatPeek>(&raw_bytes)
            .ok()
            .and_then(|v| v.format)
            .is_some_and(|s| s == RECOVERY_LEDGER_FORMAT_V2);
        if is_v2 {
            let (live_key, allow_unauth) = match auth_mode {
                LedgerAuthMode::RequireHmac(k) => (Some(k), false),
                LedgerAuthMode::RequireVaultPin => (None, false),
                LedgerAuthMode::RequireAuthUnavailable => {
                    return Err(
                        "Recovery ledger cannot be authenticated because the OS vault key is missing or unavailable (fail-closed)."
                            .to_string(),
                    );
                }
                LedgerAuthMode::UnauthenticatedLocal => (None, true),
            };
            let verified = verify_recovery_ledger_v2_bytes(
                &raw_bytes,
                live_key,
                expected_key_id,
                pinned_env_sha256.as_ref(),
                pinned_payload_sha256.as_ref(),
                allow_unauth,
                expected_count,
                min_count,
                expected_exact_gen,
            )?;
            return Ok(Some(LoadedLedgerUnified {
                ledger: verified.ledger,
                env_sha256: verified.env_sha256,
                payload_sha256: verified.payload_sha256,
                is_v1: false,
            }));
        }
        if reject_v1 {
            return Err(
                "Legacy v1 recovery ledger rejected after v2 vault format was latched (downgrade rejected)."
                    .to_string(),
            );
        }
        let pinned_hex = pinned_env_sha256.map(hex::encode);
        let Some((v1, v1_sha)) = Self::load_and_verify_recovery_ledger_v1(
            updates_dir,
            auth_mode,
            pinned_hex.as_deref(),
            min_count,
        )?
        else {
            return Ok(None);
        };
        let placeholder_bytes = serde_json::to_vec(&v1).unwrap_or_default();
        let placeholder_payload_sha = sha256_bytes(&placeholder_bytes);
        Ok(Some(LoadedLedgerUnified {
            ledger: RecoveryLedgerV2 {
                schema_version: 2,
                migration: Some(LedgerMigrationMeta {
                    from_format: RECOVERY_LEDGER_FORMAT_V1.to_string(),
                    origin: MigrationOrigin::UnauthenticatedLegacyV1,
                    v1_ledger_sha256: Some(hex::encode(v1_sha)),
                    v1_entry_count: v1.entries.len() as u64,
                    v1_generation: v1.entries.iter().map(|e| e.generation).max().unwrap_or(0),
                }),
                entries: Vec::new(),
            },
            env_sha256: v1_sha,
            payload_sha256: placeholder_payload_sha,
            is_v1: true,
        }))
    }

    fn state_path(updates_dir: &Path) -> PathBuf {
        updates_dir.join(STATE_FILE_NAME)
    }

    fn initialized_sentinel_path(updates_dir: &Path) -> PathBuf {
        updates_dir.join(INITIALIZED_SENTINEL_NAME)
    }

    fn replay_anchor_path(updates_dir: &Path) -> PathBuf {
        updates_dir.join(REPLAY_ANCHOR_NAME)
    }

    fn is_contained_in_dir(candidate: &Path, allowed_dir: &Path) -> bool {
        is_contained_file_no_reparse(candidate, allowed_dir)
    }

    fn atomic_write_file(dir: &Path, target_name: &str, bytes: &[u8]) -> Result<(), String> {
        ensure_dir_no_reparse(dir)
            .map_err(|e| format!("Failed verifying updates directory: {e}"))?;
        let target = dir.join(target_name);
        if target.exists() || std::fs::symlink_metadata(&target).is_ok() {
            verify_file_no_reparse(&target)
                .map_err(|e| format!("Refusing to overwrite unsafe target '{target_name}': {e}"))?;
        }
        let tmp = dir.join(format!(
            ".{target_name}.{}.{}.tmp",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| format!("Failed creating temporary file '{target_name}': {e}"))?;
        let write_res = (|| -> Result<(), String> {
            f.write_all(bytes)
                .map_err(|e| format!("Failed writing temporary file '{target_name}': {e}"))?;
            f.flush()
                .map_err(|e| format!("Failed flushing temporary file '{target_name}': {e}"))?;
            f.sync_all()
                .map_err(|e| format!("Failed syncing temporary file '{target_name}': {e}"))?;
            Ok(())
        })();
        // Drop file handle before cleanup/rename so Windows does not fail with a sharing violation.
        drop(f);
        if let Err(e) = write_res {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        if let Err(e) = std::fs::rename(&tmp, &target) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!(
                "Failed atomically replacing '{target_name}' (previous file preserved): {e}"
            ));
        }
        sync_parent_dir(dir)?;
        Ok(())
    }

    /// Writes bytes to a brand-new unique file (`create_new(true)`) without ever overwriting an
    /// existing file. Propagates all I/O and parent-directory sync errors.
    fn write_new_unique_file(dir: &Path, file_name: &str, bytes: &[u8]) -> Result<(), String> {
        ensure_dir_no_reparse(dir)
            .map_err(|e| format!("Failed verifying updates directory: {e}"))?;
        let target = dir.join(file_name);
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
            .map_err(|e| format!("Failed creating unique file '{file_name}': {e}"))?;
        let write_res = (|| -> Result<(), String> {
            f.write_all(bytes)
                .map_err(|e| format!("Failed writing unique file '{file_name}': {e}"))?;
            f.flush()
                .map_err(|e| format!("Failed flushing unique file '{file_name}': {e}"))?;
            f.sync_all()
                .map_err(|e| format!("Failed syncing unique file '{file_name}': {e}"))?;
            Ok(())
        })();
        drop(f);
        if let Err(e) = write_res {
            let _ = std::fs::remove_file(&target);
            return Err(e);
        }
        sync_parent_dir(dir)?;
        Ok(())
    }

    /// Preserves a copy of `src_name` under a unique name using `create_new(true)`, enforcing a
    /// strict byte cap and rejecting symlinks. Returns `Ok(None)` only when `src_name` does not exist.
    fn quarantine_file_copy(
        updates_dir: &Path,
        src_name: &str,
        backup_name_fn: fn(&str) -> String,
    ) -> Result<Option<String>, String> {
        let src = updates_dir.join(src_name);
        let Some(bytes) = read_bounded_bytes_optional(&src, MAX_RECOVERY_LEDGER_BYTES)? else {
            return Ok(None);
        };
        let qname = backup_name_fn(src_name);
        Self::write_new_unique_file(updates_dir, &qname, &bytes)?;
        Ok(Some(qname))
    }

    /// Moves `src_name` to a unique quarantine name without silently ignoring failures or
    /// overwriting any existing quarantine file.
    fn quarantine_file_move(updates_dir: &Path, src_name: &str) -> Result<Option<String>, String> {
        verify_dir_no_reparse(updates_dir)
            .map_err(|e| format!("Refusing unsafe Updates directory during quarantine: {e}"))?;
        let src = updates_dir.join(src_name);
        if !src.exists() {
            return Ok(None);
        }
        verify_file_no_reparse(&src)
            .map_err(|e| format!("Refusing unsafe file '{src_name}' during quarantine: {e}"))?;
        let qname = unique_quarantine_name(src_name);
        let dst = updates_dir.join(&qname);
        if dst.exists() {
            return Err(format!(
                "Quarantine destination '{qname}' already exists; refusing to overwrite."
            ));
        }
        std::fs::rename(&src, &dst)
            .map_err(|e| format!("Failed moving '{src_name}' to quarantine '{qname}': {e}"))?;
        sync_parent_dir(updates_dir)?;
        Ok(Some(qname))
    }

    fn list_quarantined_state_files(updates_dir: &Path) -> Vec<String> {
        let mut out = Vec::new();
        if let Ok(entries) = std::fs::read_dir(updates_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with("state.json.corrupt-")
                    || name.starts_with(".replay_anchor.json.corrupt-")
                    || name.starts_with(".recovery_ledger.json.corrupt-")
                    || name.starts_with(".recovery_ledger.json.v1-migrated-")
                    || name.starts_with(".replay_anchor.json.v1-migrated-")
                {
                    out.push(name);
                }
            }
        }
        out.sort();
        out
    }

    fn dir_has_entries(dir: &Path) -> bool {
        std::fs::read_dir(dir)
            .ok()
            .and_then(|mut it| it.next())
            .is_some()
    }

    fn has_prior_initialization_evidence(updates_dir: &Path) -> bool {
        Self::initialized_sentinel_path(updates_dir).exists()
            || Self::replay_anchor_path(updates_dir).exists()
            || Self::recovery_ledger_path(updates_dir).exists()
            || Self::staged_ledger_path(updates_dir).exists()
            || updates_dir.join("install_status.json").exists()
            || !Self::list_quarantined_state_files(updates_dir).is_empty()
            || Self::dir_has_entries(&updates_dir.join("staged"))
            || Self::dir_has_entries(&updates_dir.join("downloads"))
            || Self::dir_has_entries(&updates_dir.join("backups"))
    }

    fn parse_replay_anchor_typed(
        raw_bytes: &[u8],
        vault_key: Option<&[u8; 32]>,
        expected_key_id: Option<&[u8; 32]>,
        expected_env_sha256: Option<&[u8; 32]>,
        auth_required: bool,
        reject_v1: bool,
    ) -> Result<LoadedAnchorKind, String> {
        if raw_bytes.len() as u64 > MAX_ANCHOR_FILE_BYTES {
            return Err("Replay anchor exceeds maximum allowed file size.".to_string());
        }
        let is_v2 = serde_json::from_slice::<EnvelopeFormatPeek>(raw_bytes)
            .ok()
            .and_then(|v| v.format)
            .is_some_and(|s| s == ANCHOR_ENVELOPE_FORMAT_V2);
        if is_v2 {
            let allow_unauth = !auth_required && vault_key.is_none();
            let verified = verify_replay_anchor_v2_bytes(
                raw_bytes,
                vault_key,
                expected_key_id,
                expected_env_sha256,
                allow_unauth,
            )?;
            return Ok(LoadedAnchorKind::V2(
                verified.anchor,
                verified.auth_state,
                verified.env_sha256,
            ));
        }

        if reject_v1 {
            return Err(
                "Legacy v1 replay anchor rejected after v2 vault format was latched (downgrade rejected)."
                    .to_string(),
            );
        }

        let raw = std::str::from_utf8(raw_bytes)
            .map_err(|_| "Legacy replay anchor is not valid UTF-8.".to_string())?;
        if let Ok(env) = serde_json::from_str::<AuthenticatedReplayAnchor>(raw) {
            if env.format == ANCHOR_ENVELOPE_FORMAT_V1 {
                let payload_b64 = env.payload_b64.trim();
                if let Some(key) = vault_key {
                    let Some(ref mac_hex) = env.mac_hex else {
                        return Err(
                            "Replay anchor is missing required HMAC-SHA256 authentication tag."
                                .to_string(),
                        );
                    };
                    if !verify_hmac_sha256_hex(key, payload_b64.as_bytes(), mac_hex) {
                        return Err(
                            "Replay anchor HMAC-SHA256 verification failed (local tampering detected)."
                                .to_string(),
                        );
                    }
                } else if auth_required {
                    return Err(
                        "Replay anchor cannot be authenticated because the OS vault key is missing or unavailable (fail-closed)."
                            .to_string(),
                    );
                }
                let decoded = BASE64
                    .decode(payload_b64.as_bytes())
                    .map_err(|_| "Replay anchor base64 payload is malformed.".to_string())?;
                let anchor = serde_json::from_slice::<ReplayAnchor>(&decoded)
                    .map_err(|e| format!("Replay anchor JSON payload invalid: {e}"))?;
                validate_replay_anchor_fields(&anchor)?;
                return Ok(LoadedAnchorKind::LegacyV1(anchor));
            }
        }
        // Reject downgrade from vault-authenticated anchor format to legacy unauthenticated JSON!
        if vault_key.is_some() || auth_required {
            return Err(
                "Unauthenticated legacy replay anchor rejected while OS vault authentication is required (possible tampering/downgrade)."
                    .to_string(),
            );
        }
        let anchor = serde_json::from_str::<ReplayAnchor>(raw)
            .map_err(|e| format!("Legacy replay anchor invalid: {e}"))?;
        validate_replay_anchor_fields(&anchor)?;
        Ok(LoadedAnchorKind::LegacyV1(anchor))
    }

    #[allow(clippy::too_many_arguments)]
    fn load_replay_anchor_typed(
        updates_dir: &Path,
        allow_quarantine: bool,
        vault_key: Option<&[u8; 32]>,
        expected_key_id: Option<&[u8; 32]>,
        expected_env_sha256: Option<&[u8; 32]>,
        auth_required: bool,
        reject_v1: bool,
    ) -> (Option<LoadedAnchorKind>, bool, Option<String>) {
        let path = Self::replay_anchor_path(updates_dir);
        if !path.exists() {
            return (None, false, None);
        }
        let raw_bytes = match read_bounded_bytes(&path, MAX_ANCHOR_FILE_BYTES) {
            Ok(b) => b,
            Err(e) => {
                return (
                    None,
                    true,
                    Some(format!("Failed reading OTA replay anchor: {e}")),
                );
            }
        };
        match Self::parse_replay_anchor_typed(
            &raw_bytes,
            vault_key,
            expected_key_id,
            expected_env_sha256,
            auth_required,
            reject_v1,
        ) {
            Ok(kind) => (Some(kind), false, None),
            Err(e) => {
                let detail = if allow_quarantine {
                    match Self::quarantine_file_move(updates_dir, REPLAY_ANCHOR_NAME) {
                        Ok(Some(qname)) => {
                            format!("Corrupt/tampered OTA replay anchor quarantined to {qname}: {e}")
                        }
                        Ok(None) => format!("Corrupt/tampered OTA replay anchor detected: {e}"),
                        Err(qe) => format!(
                            "Corrupt/tampered OTA replay anchor detected (quarantine failed: {qe}): {e}"
                        ),
                    }
                } else {
                    format!("Corrupt/tampered OTA replay anchor detected: {e}")
                };
                (None, true, Some(detail))
            }
        }
    }

    fn anchor_not_behind_floor(anchor: &ReplayAnchor, floor: &ReplayAnchor) -> bool {
        for (ch, f_seq) in &floor.last_sequence_by_channel {
            let a_seq = anchor
                .last_sequence_by_channel
                .get(ch)
                .copied()
                .unwrap_or(0);
            if a_seq < *f_seq {
                return false;
            }
            if a_seq == *f_seq {
                let a_build = anchor.last_build_by_channel.get(ch).copied().unwrap_or(0);
                let f_build = floor.last_build_by_channel.get(ch).copied().unwrap_or(0);
                match (
                    anchor.last_version_by_channel.get(ch),
                    floor.last_version_by_channel.get(ch),
                ) {
                    (Some(av_s), Some(fv_s)) => {
                        let (Ok(av), Ok(fv)) =
                            (parse_semver_strict(av_s), parse_semver_strict(fv_s))
                        else {
                            return false;
                        };
                        if cmp_version_with_build(&av, a_build, &fv, f_build) == Ordering::Less {
                            return false;
                        }
                    }
                    (None, Some(_)) => return false,
                    (Some(_), None) => {}
                    (None, None) => {
                        if a_build < f_build {
                            return false;
                        }
                    }
                }
            }
        }
        true
    }

    fn anchor_strictly_ahead_of_floor(anchor: &ReplayAnchor, floor: &ReplayAnchor) -> bool {
        let mut ahead = false;
        for (ch, a_seq) in &anchor.last_sequence_by_channel {
            let f_seq = floor.last_sequence_by_channel.get(ch).copied().unwrap_or(0);
            if *a_seq < f_seq {
                return false;
            }
            if *a_seq > f_seq {
                ahead = true;
                continue;
            }
            let a_build = anchor.last_build_by_channel.get(ch).copied().unwrap_or(0);
            let f_build = floor.last_build_by_channel.get(ch).copied().unwrap_or(0);
            match (
                anchor.last_version_by_channel.get(ch),
                floor.last_version_by_channel.get(ch),
            ) {
                (Some(av_s), Some(fv_s)) => {
                    let (Ok(av), Ok(fv)) = (parse_semver_strict(av_s), parse_semver_strict(fv_s))
                    else {
                        return false;
                    };
                    match cmp_version_with_build(&av, a_build, &fv, f_build) {
                        Ordering::Less => return false,
                        Ordering::Greater => ahead = true,
                        Ordering::Equal => {}
                    }
                }
                (Some(_), None) => ahead = true,
                (None, Some(_)) => return false,
                (None, None) => {
                    if a_build < f_build {
                        return false;
                    }
                    if a_build > f_build {
                        ahead = true;
                    }
                }
            }
        }
        for (ch, f_seq) in &floor.last_sequence_by_channel {
            if anchor
                .last_sequence_by_channel
                .get(ch)
                .copied()
                .unwrap_or(0)
                < *f_seq
            {
                return false;
            }
        }
        ahead
    }

    /// Detects whether `candidate` regressed below `reference` in ANY channel's `(sequence, version, build)`,
    /// recovery generation/count, or ledger digest, and fails closed on malformed version or digest metadata.
    fn has_floor_regression(
        candidate: &PersistedUpdateState,
        reference: &ReplayAnchor,
    ) -> Option<String> {
        for (ch, ref_ver_s) in &reference.last_version_by_channel {
            if let Err(e) = parse_semver_strict(ref_ver_s) {
                return Some(format!(
                    "Malformed trusted version metadata for channel '{ch}': {e}"
                ));
            }
        }
        for (ch, cand_ver_s) in &candidate.last_version_by_channel {
            if let Err(e) = parse_semver_strict(cand_ver_s) {
                return Some(format!(
                    "Malformed local version metadata for channel '{ch}': {e}"
                ));
            }
        }
        for (ch, ref_seq) in &reference.last_sequence_by_channel {
            let cand_seq = candidate
                .last_sequence_by_channel
                .get(ch)
                .copied()
                .unwrap_or(0);
            if cand_seq < *ref_seq {
                return Some(format!(
                    "Anti-replay regression detected for channel '{ch}': local sequence {cand_seq} < trusted floor {ref_seq}."
                ));
            }
            if cand_seq == *ref_seq {
                let ref_build = reference
                    .last_build_by_channel
                    .get(ch)
                    .copied()
                    .unwrap_or(0);
                let cand_build = candidate
                    .last_build_by_channel
                    .get(ch)
                    .copied()
                    .unwrap_or(0);
                if let Some(ref_ver_s) = reference.last_version_by_channel.get(ch) {
                    let Some(cand_ver_s) = candidate.last_version_by_channel.get(ch) else {
                        return Some(format!(
                            "Anti-replay version metadata missing for channel '{ch}' at sequence {cand_seq}."
                        ));
                    };
                    let rv = match parse_semver_strict(ref_ver_s) {
                        Ok(v) => v,
                        Err(e) => {
                            return Some(format!(
                                "Malformed trusted version metadata for channel '{ch}' at sequence {ref_seq}: {e}"
                            ));
                        }
                    };
                    let cv = match parse_semver_strict(cand_ver_s) {
                        Ok(v) => v,
                        Err(e) => {
                            return Some(format!(
                                "Malformed local version metadata for channel '{ch}' at sequence {cand_seq}: {e}"
                            ));
                        }
                    };
                    if cmp_version_with_build(&cv, cand_build, &rv, ref_build) == Ordering::Less {
                        return Some(format!(
                            "Anti-replay version/build regression detected for channel '{ch}' at sequence {cand_seq}: ({cv} build {cand_build}) < trusted ({rv} build {ref_build})."
                        ));
                    }
                } else if cand_build < ref_build {
                    return Some(format!(
                        "Anti-replay build regression detected for channel '{ch}' at sequence {cand_seq}: build {cand_build} < trusted build {ref_build}."
                    ));
                }
            }
        }
        if candidate.recovery_generation < reference.recovery_generation {
            return Some(format!(
                "Recovery generation regression detected: local {} < trusted {}.",
                candidate.recovery_generation, reference.recovery_generation
            ));
        }
        if candidate.consumed_recovery_count < reference.consumed_recovery_count {
            return Some(format!(
                "Recovery ledger count regression detected: local {} < trusted {}.",
                candidate.consumed_recovery_count, reference.consumed_recovery_count
            ));
        }
        if let Some(ref ref_digest) = reference.consumed_recovery_ledger_sha256 {
            let ref_norm = ref_digest.trim().to_ascii_lowercase();
            if !is_valid_sha256_hex(&ref_norm) {
                return Some("Trusted recovery ledger SHA-256 digest is malformed.".to_string());
            }
            if candidate.consumed_recovery_count == reference.consumed_recovery_count {
                let Some(ref cand_digest) = candidate.consumed_recovery_ledger_sha256 else {
                    return Some(format!(
                        "Recovery ledger SHA-256 digest missing at recovery count {}.",
                        reference.consumed_recovery_count
                    ));
                };
                let cand_norm = cand_digest.trim().to_ascii_lowercase();
                if !is_valid_sha256_hex(&cand_norm)
                    || !constant_time_eq(cand_norm.as_bytes(), ref_norm.as_bytes())
                {
                    return Some(format!(
                        "Recovery ledger SHA-256 digest mismatch at recovery count {}.",
                        reference.consumed_recovery_count
                    ));
                }
            }
        }
        if candidate.consumed_recovery_count > 0
            && candidate.consumed_recovery_ledger_sha256.is_none()
        {
            return Some(format!(
                "Recovery ledger SHA-256 digest missing while consumed_recovery_count is {}.",
                candidate.consumed_recovery_count
            ));
        }
        if let Some(ref cand_digest) = candidate.consumed_recovery_ledger_sha256 {
            if !is_valid_sha256_hex(cand_digest) {
                return Some("Local recovery ledger SHA-256 digest is malformed.".to_string());
            }
        }
        None
    }

    fn merge_replay_floors(state: &mut PersistedUpdateState, anchor: &ReplayAnchor) {
        for (ch, seq) in &anchor.last_sequence_by_channel {
            let cur = state
                .last_sequence_by_channel
                .entry(ch.clone())
                .or_insert(0);
            if *seq >= *cur {
                let prev_ver = anchor.last_version_by_channel.get(ch);
                let prev_build = anchor.last_build_by_channel.get(ch).copied().unwrap_or(0);
                let is_strictly_higher = *seq > *cur;
                *cur = *seq;
                if is_strictly_higher {
                    if let Some(v) = prev_ver {
                        if parse_semver_strict(v).is_ok() {
                            state.last_version_by_channel.insert(ch.clone(), v.clone());
                            state.last_build_by_channel.insert(ch.clone(), prev_build);
                        }
                    } else if prev_build > 0 {
                        state.last_build_by_channel.insert(ch.clone(), prev_build);
                    }
                } else if let Some(v) = prev_ver {
                    let existing_ver = state.last_version_by_channel.get(ch);
                    let existing_build = state.last_build_by_channel.get(ch).copied().unwrap_or(0);
                    let should_replace = match (
                        existing_ver.and_then(|s| parse_semver_strict(s).ok()),
                        parse_semver_strict(v).ok(),
                    ) {
                        (None, Some(_)) => true,
                        (Some(ev), Some(av)) => {
                            cmp_version_with_build(&av, prev_build, &ev, existing_build)
                                == Ordering::Greater
                        }
                        _ => false,
                    };
                    if should_replace {
                        state.last_version_by_channel.insert(ch.clone(), v.clone());
                        state.last_build_by_channel.insert(ch.clone(), prev_build);
                    }
                } else if prev_build > state.last_build_by_channel.get(ch).copied().unwrap_or(0) {
                    state.last_build_by_channel.insert(ch.clone(), prev_build);
                }
            }
        }
        if anchor.recovery_generation > state.recovery_generation {
            state.recovery_generation = anchor.recovery_generation;
        }
        if anchor.consumed_recovery_count >= state.consumed_recovery_count {
            let strictly_newer = anchor.consumed_recovery_count > state.consumed_recovery_count;
            state.consumed_recovery_count = anchor.consumed_recovery_count;
            if strictly_newer || state.consumed_recovery_ledger_sha256.is_none() {
                if let Some(ref digest) = anchor.consumed_recovery_ledger_sha256 {
                    if is_valid_sha256_hex(digest) {
                        state.consumed_recovery_ledger_sha256 = Some(digest.clone());
                    }
                }
            }
        }
        for id in &anchor.consumed_recovery_ids {
            if !state.consumed_recovery_ids.contains(id) {
                state.consumed_recovery_ids.push(id.clone());
            }
        }
        while state.consumed_recovery_ids.len() > MAX_CONSUMED_RECOVERY_IDS {
            state.consumed_recovery_ids.remove(0);
        }
    }

    fn load_persisted_strict(
        updates_dir: &Path,
        allow_state_quarantine: bool,
        allow_anchor_quarantine: bool,
        vault_key: Option<&[u8; 32]>,
        vault_floor: &ParsedVaultFloor,
        auth_required: bool,
    ) -> (PersistedUpdateState, bool, Option<String>) {
        let vf_v2 = vault_floor.as_v2();
        let vf_anchor = vault_floor.as_replay_anchor();
        let reject_v1 = vf_v2.is_some();
        let expected_key_id = vf_v2.and_then(|vf| vf.committed_key_id);
        let pinned_anchor_env = vf_v2
            .filter(|vf| vf.key_state == VaultKeyState::KeylessVaultPinned)
            .and_then(|vf| vf.committed_anchor_env_sha256);
        let (loaded_anchor_opt, anchor_corrupt, anchor_err) = Self::load_replay_anchor_typed(
            updates_dir,
            allow_anchor_quarantine && vf_v2.and_then(|vf| vf.pending_tx.as_ref()).is_none(),
            vault_key,
            expected_key_id.as_ref(),
            pinned_anchor_env.as_ref(),
            auth_required,
            reject_v1,
        );
        let anchor_opt = loaded_anchor_opt
            .as_ref()
            .map(LoadedAnchorKind::as_replay_anchor);
        let path = Self::state_path(updates_dir);
        let sentinel_exists = Self::initialized_sentinel_path(updates_dir).exists();
        let existing_quarantined = Self::list_quarantined_state_files(updates_dir);

        let apply_trusted_floors = |state: &mut PersistedUpdateState| {
            if let Some(ref anchor) = anchor_opt {
                Self::merge_replay_floors(state, anchor);
            }
            if let Some(ref vf) = vf_anchor {
                Self::merge_replay_floors(state, vf);
            }
            if let Some(vf2) = vf_v2 {
                if let Some(ref ps) = vf2.committed_ledger_payload_sha256 {
                    state.consumed_recovery_ledger_payload_sha256 = Some(hex::encode(ps));
                }
                if let Some(ref kid) = vf2.committed_key_id {
                    state.vault_key_id = Some(hex::encode(kid));
                }
            }
        };

        let verify_ledger_for_load =
            |state: &PersistedUpdateState, tamper_reasons: &mut Vec<String>| {
                let pinned_env_sha = vf_v2
                    .and_then(|vf| vf.committed_ledger_env_sha256)
                    .or_else(|| {
                        vf_anchor
                            .as_ref()
                            .and_then(|vf| vf.consumed_recovery_ledger_sha256.as_deref())
                            .and_then(|s| parse_sha256_hex_anycase(s).ok())
                    })
                    .or_else(|| {
                        anchor_opt
                            .as_ref()
                            .and_then(|a| a.consumed_recovery_ledger_sha256.as_deref())
                            .and_then(|s| parse_sha256_hex_anycase(s).ok())
                    })
                    .or_else(|| {
                        state
                            .consumed_recovery_ledger_sha256
                            .as_deref()
                            .and_then(|s| parse_sha256_hex_anycase(s).ok())
                    });
                let pinned_payload_sha = vf_v2.and_then(|vf| vf.committed_ledger_payload_sha256);
                let min_ledger_count = vf_anchor
                    .as_ref()
                    .map(|vf| vf.consumed_recovery_count)
                    .unwrap_or(0)
                    .max(
                        anchor_opt
                            .as_ref()
                            .map(|a| a.consumed_recovery_count)
                            .unwrap_or(0),
                    )
                    .max(state.consumed_recovery_count);
                let expected_count = vf_v2
                    .filter(|vf| vf.pending_tx.is_none())
                    .map(|vf| vf.committed_consumed_recovery_count);
                let expected_gen = vf_v2
                    .filter(|vf| {
                        vf.pending_tx.is_none() && vf.committed_consumed_recovery_count > 0
                    })
                    .map(|vf| vf.committed_recovery_generation);
                // When K0 exists alongside a vault-pinned `mac_hex: None` v1 ledger, keep the
                // exact VaultPinnedV1 provenance during load_persisted_strict too!
                let v1_unauth_but_vault_pinned = !reject_v1
                    && Self::ledger_is_unauth_v1(updates_dir)
                    && pinned_env_sha.is_some()
                    && vf_anchor.is_some()
                    && Self::file_sha256_optional(&Self::recovery_ledger_path(updates_dir))
                        .ok()
                        .flatten()
                        == pinned_env_sha;
                let ledger_auth_mode = if v1_unauth_but_vault_pinned {
                    LedgerAuthMode::RequireVaultPin
                } else {
                    match vault_key {
                        Some(k) => LedgerAuthMode::RequireHmac(k),
                        None if pinned_env_sha.is_some() && vf_anchor.is_some() => {
                            LedgerAuthMode::RequireVaultPin
                        }
                        None if auth_required => LedgerAuthMode::RequireAuthUnavailable,
                        None => LedgerAuthMode::UnauthenticatedLocal,
                    }
                };
                match Self::load_and_verify_recovery_ledger_unified(
                    updates_dir,
                    ledger_auth_mode,
                    expected_key_id.as_ref(),
                    pinned_env_sha,
                    pinned_payload_sha,
                    expected_count,
                    min_ledger_count,
                    expected_gen,
                    reject_v1,
                ) {
                    Ok(Some(loaded)) => {
                        let ledger_v2 = loaded.ledger;
                        let actual_env_sha = loaded.env_sha256;
                        let actual_payload_sha = loaded.payload_sha256;
                        let is_v1 = loaded.is_v1;
                        let actual_env_hex = hex::encode(actual_env_sha);
                        let entry_count = if is_v1 {
                            ledger_v2
                                .migration
                                .as_ref()
                                .map(|m| m.v1_entry_count)
                                .unwrap_or(0)
                        } else {
                            ledger_v2.entries.len() as u64
                        };
                        if entry_count > min_ledger_count {
                            tamper_reasons.push(format!(
                            "Recovery ledger has more entries ({entry_count}) than trusted count ({min_ledger_count}) — possible interrupted recovery or count rollback."
                        ));
                        }
                        if let Some(ref anchor) = anchor_opt {
                            if anchor.consumed_recovery_count == entry_count {
                                if let Some(ref a_sha) = anchor.consumed_recovery_ledger_sha256 {
                                    let a_norm = a_sha.trim().to_ascii_lowercase();
                                    if !is_valid_sha256_hex(&a_norm)
                                        || !constant_time_eq(
                                            a_norm.as_bytes(),
                                            actual_env_hex.as_bytes(),
                                        )
                                    {
                                        tamper_reasons.push(
                                        "Replay anchor recovery ledger SHA-256 does not match .recovery_ledger.json."
                                            .to_string(),
                                    );
                                    }
                                }
                            }
                        }
                        if !is_v1 {
                            if let Some(LoadedAnchorKind::V2(ref a2, _, _)) = loaded_anchor_opt {
                                if a2.consumed_recovery_count == entry_count {
                                    if let Some(ref ap) = a2.consumed_recovery_ledger_payload_sha256
                                    {
                                        let actual_pl_hex = hex::encode(actual_payload_sha);
                                        if !constant_time_eq(
                                            ap.as_bytes(),
                                            actual_pl_hex.as_bytes(),
                                        ) {
                                            tamper_reasons.push(
                                            "Replay anchor recovery ledger payload SHA-256 does not match .recovery_ledger.json."
                                                .to_string(),
                                        );
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Ok(None) => {}
                    Err(ledger_err) => {
                        tamper_reasons.push(ledger_err);
                    }
                }
            };

        if !path.exists() {
            if Self::has_prior_initialization_evidence(updates_dir)
                || anchor_corrupt
                || vault_floor.is_some()
            {
                let mut tamper_reasons = Vec::new();
                if let Some(ae) = anchor_err {
                    tamper_reasons.push(ae);
                } else {
                    tamper_reasons.push(
                        "OTA state.json is missing on a previously initialized installation; anti-replay history cannot be trusted until explicitly recovered."
                            .to_string(),
                    );
                }
                let mut state = PersistedUpdateState {
                    state_corrupted: true,
                    recovery_required: true,
                    quarantined_state_files: existing_quarantined,
                    anchor_authenticated: auth_required,
                    ..Default::default()
                };
                apply_trusted_floors(&mut state);
                if vf_v2.and_then(|vf| vf.pending_tx.as_ref()).is_none() {
                    verify_ledger_for_load(&state, &mut tamper_reasons);
                }
                let joined = tamper_reasons.join(" | ");
                state.recovery_reason = Some(joined.clone());
                return (state, true, Some(joined));
            }
            return (PersistedUpdateState::default(), false, None);
        }

        let raw = match read_bounded_string(&path, MAX_STATE_FILE_BYTES) {
            Ok(s) => s,
            Err(e) => {
                let mut state = PersistedUpdateState {
                    state_corrupted: true,
                    recovery_required: true,
                    quarantined_state_files: existing_quarantined,
                    anchor_authenticated: auth_required,
                    recovery_reason: Some(e.clone()),
                    ..Default::default()
                };
                apply_trusted_floors(&mut state);
                return (state, true, Some(e));
            }
        };

        match serde_json::from_str::<PersistedUpdateState>(&raw) {
            Ok(mut s) => {
                for q in existing_quarantined {
                    if !s.quarantined_state_files.contains(&q) {
                        s.quarantined_state_files.push(q);
                    }
                }
                s.quarantined_state_files.sort();

                // Cross-file tampering detection!
                let mut tamper_reasons: Vec<String> = Vec::new();
                if let Some(ref ae) = anchor_err {
                    tamper_reasons.push(ae.clone());
                }
                if let Err(ce) = validate_channel_maps_strict(
                    &s.last_sequence_by_channel,
                    &s.last_version_by_channel,
                    &s.last_build_by_channel,
                    "state.json",
                ) {
                    tamper_reasons.push(ce);
                }
                if let Some(ref d) = s.consumed_recovery_ledger_sha256 {
                    if !is_valid_sha256_hex(d) {
                        tamper_reasons.push(
                            "Malformed recovery ledger SHA-256 digest in state.json.".to_string(),
                        );
                    }
                }
                if let Some(ref d) = s.consumed_recovery_ledger_payload_sha256 {
                    if !is_valid_sha256_hex(d) {
                        tamper_reasons.push(
                            "Malformed recovery ledger payload SHA-256 digest in state.json."
                                .to_string(),
                        );
                    }
                }
                if let Some(ref kid) = s.vault_key_id {
                    if parse_sha256_hex_lower(kid).is_err() {
                        tamper_reasons.push("Malformed vault_key_id in state.json.".to_string());
                    }
                }
                if s.consumed_recovery_ids.len() > MAX_CONSUMED_RECOVERY_IDS {
                    tamper_reasons.push(format!(
                        "state.json consumed_recovery_ids exceeds maximum bound ({} > {MAX_CONSUMED_RECOVERY_IDS}).",
                        s.consumed_recovery_ids.len()
                    ));
                } else {
                    for id in &s.consumed_recovery_ids {
                        if let Err(e) = validate_auth_id(id) {
                            tamper_reasons
                                .push(format!("Malformed consumed_recovery_id in state.json: {e}"));
                            break;
                        }
                    }
                }
                if s.consumed_recovery_count > 0 && s.consumed_recovery_ledger_sha256.is_none() {
                    tamper_reasons.push(format!(
                        "Recovery ledger SHA-256 digest missing in state.json while consumed_recovery_count is {}.",
                        s.consumed_recovery_count
                    ));
                }
                if !sentinel_exists
                    && (anchor_opt.is_some()
                        || !s.last_sequence_by_channel.is_empty()
                        || vault_floor.is_some()
                        || Self::recovery_ledger_path(updates_dir).exists())
                {
                    tamper_reasons.push(
                        "OTA .initialized sentinel is missing while update state or replay anchor exists."
                            .to_string(),
                    );
                }
                if anchor_opt.is_none()
                    && !anchor_corrupt
                    && (!s.last_sequence_by_channel.is_empty()
                        || sentinel_exists
                        || vault_floor.is_some()
                        || Self::recovery_ledger_path(updates_dir).exists())
                {
                    tamper_reasons.push(
                        "OTA .replay_anchor.json is missing on an initialized installation."
                            .to_string(),
                    );
                }
                if let Some(ref anchor) = anchor_opt {
                    if let Some(reg) = Self::has_floor_regression(&s, anchor) {
                        tamper_reasons.push(reg);
                    }
                }
                if let Some(ref vf) = vf_anchor {
                    if let Some(reg) = Self::has_floor_regression(&s, vf) {
                        tamper_reasons.push(format!("Vault check failed: {reg}"));
                    }
                    if let Some(vf2) = vf_v2 {
                        if let (Some(s_pl), Some(v_pl)) = (
                            s.consumed_recovery_ledger_payload_sha256.as_ref(),
                            vf2.committed_ledger_payload_sha256.as_ref(),
                        ) {
                            let v_pl_hex = hex::encode(v_pl);
                            if s.consumed_recovery_count == vf2.committed_consumed_recovery_count
                                && !constant_time_eq(
                                    s_pl.trim().to_ascii_lowercase().as_bytes(),
                                    v_pl_hex.as_bytes(),
                                )
                            {
                                tamper_reasons.push(
                                    "Recovery ledger payload SHA-256 digest mismatch vs OS vault."
                                        .to_string(),
                                );
                            }
                        } else if s.consumed_recovery_ledger_payload_sha256.is_some()
                            && vf2.committed_consumed_recovery_count == 0
                            && s.consumed_recovery_count == 0
                        {
                            tamper_reasons.push(
                                "Unexpected recovery ledger payload SHA-256 digest in state.json while vault count is 0."
                                    .to_string(),
                            );
                        }
                        if let (Some(s_kid), Some(v_kid)) =
                            (s.vault_key_id.as_ref(), vf2.committed_key_id.as_ref())
                        {
                            let v_kid_hex = hex::encode(v_kid);
                            if !constant_time_eq(s_kid.as_bytes(), v_kid_hex.as_bytes()) {
                                tamper_reasons.push(
                                    "state.json vault_key_id does not match OS vault key_id."
                                        .to_string(),
                                );
                            }
                        }
                    }
                    if let Some(ref anchor) = anchor_opt {
                        let anchor_as_state = PersistedUpdateState {
                            last_sequence_by_channel: anchor.last_sequence_by_channel.clone(),
                            last_version_by_channel: anchor.last_version_by_channel.clone(),
                            last_build_by_channel: anchor.last_build_by_channel.clone(),
                            recovery_generation: anchor.recovery_generation,
                            consumed_recovery_count: anchor.consumed_recovery_count,
                            consumed_recovery_ledger_sha256: anchor
                                .consumed_recovery_ledger_sha256
                                .clone(),
                            ..Default::default()
                        };
                        if let Some(reg) = Self::has_floor_regression(&anchor_as_state, vf) {
                            tamper_reasons.push(format!("Anchor rollback vs OS vault: {reg}"));
                        }
                        if anchor.recovery_generation > vf.recovery_generation {
                            tamper_reasons.push(format!(
                                "Anchor recovery generation ({}) exceeds OS vault ({}) — possible interrupted recovery.",
                                anchor.recovery_generation, vf.recovery_generation
                            ));
                        }
                        if anchor.consumed_recovery_count > vf.consumed_recovery_count {
                            tamper_reasons.push(format!(
                                "Anchor recovery count ({}) exceeds OS vault ({}) — possible interrupted recovery.",
                                anchor.consumed_recovery_count, vf.consumed_recovery_count
                            ));
                        }
                        // Reject replay of an older valid-HMAC anchor envelope at equal floor.
                        if let (
                            Some(vf2),
                            Some(LoadedAnchorKind::V2(ref a2, AuthState::HmacBound, a_sha)),
                        ) = (vf_v2, loaded_anchor_opt.as_ref())
                        {
                            if vf2.pending_tx.is_none() {
                                if a2.updated_at_ms < vf2.committed_updated_at_ms {
                                    tamper_reasons.push(
                                        "Anchor rollback vs OS vault: replay anchor timestamp is older than committed vault floor."
                                            .to_string(),
                                    );
                                } else if a2.updated_at_ms == vf2.committed_updated_at_ms {
                                    if let Some(ref exp_a_sha) = vf2.committed_anchor_env_sha256 {
                                        if !constant_time_eq(a_sha, exp_a_sha) {
                                            tamper_reasons.push(
                                                "Anchor rollback vs OS vault: replay anchor envelope digest mismatch."
                                                    .to_string(),
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                // Always merge highest trusted floors (never downgrade floor!).
                apply_trusted_floors(&mut s);

                // Verify durable recovery ledger integrity (skip strict count equality when a
                // pending recovery transaction is explicitly active in VaultFloorV2).
                if vf_v2.and_then(|vf| vf.pending_tx.as_ref()).is_none() {
                    verify_ledger_for_load(&s, &mut tamper_reasons);
                }

                if anchor_corrupt || !tamper_reasons.is_empty() {
                    s.state_corrupted = true;
                    s.recovery_required = true;
                    let joined = tamper_reasons.join(" | ");
                    s.recovery_reason = Some(joined.clone());
                    return (s, true, Some(joined));
                }

                let flagged = s.state_corrupted || s.recovery_required;
                let err = if flagged {
                    s.recovery_reason.clone().or_else(|| {
                        Some(
                            "OTA state was previously flagged as corrupted/untrusted. Explicit recovery authorization is required."
                                .to_string(),
                        )
                    })
                } else {
                    None
                };
                (s, flagged, err)
            }
            Err(e) => {
                let mut quarantined = existing_quarantined;
                let msg = if allow_state_quarantine {
                    match Self::quarantine_file_move(updates_dir, STATE_FILE_NAME) {
                        Ok(Some(qname)) => {
                            quarantined.push(qname.clone());
                            format!("Corrupt update state quarantined to {qname}: {e}")
                        }
                        Ok(None) => format!("Corrupt update state detected: {e}"),
                        Err(qe) => {
                            format!("Corrupt update state detected (quarantine rename failed: {qe}): {e}")
                        }
                    }
                } else {
                    format!("Corrupt update state detected: {e}")
                };
                quarantined.sort();
                quarantined.dedup();
                let mut state = PersistedUpdateState {
                    state_corrupted: true,
                    recovery_required: true,
                    quarantined_state_files: quarantined,
                    anchor_authenticated: auth_required,
                    recovery_reason: Some(msg.clone()),
                    ..Default::default()
                };
                apply_trusted_floors(&mut state);
                (state, true, Some(msg))
            }
        }
    }

    /// Persists `state.json`, `.initialized`, authenticated v2 `.replay_anchor.json`, and the
    /// independent compact `VaultFloorV2` (`cvf2:`) snapshot (when vault backend is available).
    ///
    /// Returns `Ok(true)` when OS-vault HMAC authentication was used to seal the anchor.
    /// Statically requires an active [`OtaTxContext`] proving the cross-process lock is held.
    fn save_persisted_tx(
        &self,
        tx: &OtaTxContext<'_>,
        persisted: &PersistedUpdateState,
    ) -> Result<bool, String> {
        // When state is corrupted/locked, only persist the locked `state.json` flag without
        // modifying `.initialized`, `.replay_anchor.json`, vault keys, or vault floors.
        if persisted.state_corrupted || persisted.recovery_required {
            let json = serde_json::to_string_pretty(persisted)
                .map_err(|e| format!("Failed serializing update state: {e}"))?;
            Self::atomic_write_file(&self.updates_dir, STATE_FILE_NAME, json.as_bytes())?;
            return Ok(false);
        }

        // Strict validation of channel names and SemVer bounds (<= 64 ASCII bytes) before ANY write!
        let committed_channels = channel_floors_from_maps(
            &persisted.last_sequence_by_channel,
            &persisted.last_version_by_channel,
            &persisted.last_build_by_channel,
        )?;
        let (seqs_b, vers_b, builds_b) = channel_maps_from_floors(&committed_channels);

        let prior_auth_evidence = persisted.anchor_authenticated
            || Self::anchor_has_mac(&self.updates_dir)
            || Self::ledger_has_mac(&self.updates_dir)
            || Self::peek_persisted_anchor_authenticated(&self.updates_dir);
        let probe = Self::probe_trust_store(self.trust_store.as_ref(), &self.vault_namespace);
        let require_vault_auth =
            prior_auth_evidence || self.config.require_authenticated_trust_store;

        // H-3 / H-1 guard: if an unauthenticated legacy v1 (`mac_hex: None`) or unauthenticated
        // v2 (`auth_state: LegacyUnauthenticated`) ledger exists with zero prior authentication
        // evidence and the OS vault is NOW available, migrate/re-seal it through an explicit
        // crash-safe transaction BEFORE creating a vault key or marking VaultFloorV2 as Bound.
        if !prior_auth_evidence
            && !probe.floor.is_some()
            && probe.key.is_none()
            && matches!(probe.state, VaultProbeState::Ready)
        {
            if Self::ledger_is_unauth_v1(&self.updates_dir) {
                self.migrate_unauth_legacy_v1_ledger_with_vault(tx, persisted)?;
            } else if Self::ledger_is_unauth_v2(&self.updates_dir) {
                self.migrate_unauth_legacy_v2_ledger_with_vault(tx, persisted)?;
            }
        }

        // If a healthy v1 vault floor is still active (e.g. startup mutated state during upgrade
        // reconciliation before reaching init_internal's migration branch), execute explicit
        // V1ToV2Migration before writing VaultFloorV2 so payload digest pins are preserved cleanly.
        let probe = Self::probe_trust_store(self.trust_store.as_ref(), &self.vault_namespace);
        if let (ParsedVaultFloor::LegacyV1(ref v1_floor), Some(ref live_key)) =
            (&probe.floor, &probe.key)
        {
            if matches!(probe.state, VaultProbeState::Ready) {
                self.migrate_healthy_v1_to_v2(tx, v1_floor, live_key)?;
            }
        }

        let probe = Self::probe_trust_store(self.trust_store.as_ref(), &self.vault_namespace);
        let maybe_key = match probe.state {
            VaultProbeState::Corrupted(e) => return Err(e),
            VaultProbeState::MissingKey(e) => return Err(e),
            VaultProbeState::PendingRecovery(e) => return Err(e),
            VaultProbeState::Unavailable(e) => {
                if require_vault_auth {
                    return Err(format!(
                        "Refusing to downgrade an OS-vault-authenticated replay anchor while the OS vault is unavailable: {e}"
                    ));
                }
                None
            }
            VaultProbeState::Ready => match probe.key {
                Some(k) => Some(k),
                None => self.ensure_or_create_vault_key_checked(prior_auth_evidence)?,
            },
        };
        if maybe_key.is_none() && require_vault_auth {
            return Err(
                "Refusing to downgrade an OS-vault-authenticated replay anchor to unauthenticated format while the OS vault is unavailable or missing its key."
                    .to_string(),
            );
        }
        let used_vault_auth = maybe_key.is_some();
        let key_id_bytes = maybe_key.as_ref().map(compute_vault_key_id);
        let key_id_hex = key_id_bytes.as_ref().map(hex::encode);

        // Preserve ledger payload SHA-256 and env SHA-256 from verified v2 vault floor when present.
        let (env_sha_opt, payload_sha_opt, prev_updated_ms) = match probe.floor {
            ParsedVaultFloor::V2(ref vf) => {
                if vf.pending_tx.is_some() {
                    return Err(
                        "Cannot save normal update state while a recovery transaction is pending."
                            .to_string(),
                    );
                }
                if vf.key_state == VaultKeyState::KeylessVaultPinned {
                    return Err(
                        "Cannot save normal update state while OS vault is in keyless_vault_pinned state."
                            .to_string(),
                    );
                }
                (
                    vf.committed_ledger_env_sha256,
                    vf.committed_ledger_payload_sha256,
                    vf.committed_updated_at_ms,
                )
            }
            _ => (
                persisted
                    .consumed_recovery_ledger_sha256
                    .as_deref()
                    .and_then(|s| parse_sha256_hex_anycase(s).ok()),
                persisted
                    .consumed_recovery_ledger_payload_sha256
                    .as_deref()
                    .and_then(|s| parse_sha256_hex_anycase(s).ok()),
                0,
            ),
        };

        let mut state_to_write = persisted.clone();
        if let ParsedVaultFloor::V2(ref vf) = probe.floor {
            state_to_write.recovery_generation = state_to_write
                .recovery_generation
                .max(vf.committed_recovery_generation);
            state_to_write.consumed_recovery_count = state_to_write
                .consumed_recovery_count
                .max(vf.committed_consumed_recovery_count);
        }
        state_to_write.last_sequence_by_channel =
            seqs_b.iter().map(|(k, v)| (k.clone(), *v)).collect();
        state_to_write.last_version_by_channel =
            vers_b.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        state_to_write.last_build_by_channel =
            builds_b.iter().map(|(k, v)| (k.clone(), *v)).collect();
        state_to_write.consumed_recovery_ledger_sha256 = env_sha_opt.map(hex::encode);
        state_to_write.consumed_recovery_ledger_payload_sha256 = payload_sha_opt.map(hex::encode);
        if used_vault_auth {
            state_to_write.anchor_authenticated = true;
            state_to_write.vault_key_id = key_id_hex.clone();
        }
        // Keep only valid bounded diagnostic IDs.
        let mut clean_ids = Vec::new();
        for id in &state_to_write.consumed_recovery_ids {
            if let Ok(norm) = validate_auth_id(id) {
                if !clean_ids.contains(&norm) {
                    clean_ids.push(norm);
                }
            }
        }
        while clean_ids.len() > MAX_CONSUMED_RECOVERY_IDS {
            clean_ids.remove(0);
        }
        state_to_write.consumed_recovery_ids = clean_ids;

        let now_ms = chrono::Utc::now()
            .timestamp_millis()
            .max(prev_updated_ms.saturating_add(1));

        let anchor_v2 = ReplayAnchorV2 {
            schema_version: 2,
            last_sequence_by_channel: seqs_b,
            last_version_by_channel: vers_b,
            last_build_by_channel: builds_b,
            recovery_generation: state_to_write.recovery_generation,
            consumed_recovery_count: state_to_write.consumed_recovery_count,
            consumed_recovery_ledger_sha256: env_sha_opt.map(hex::encode),
            consumed_recovery_ledger_payload_sha256: payload_sha_opt.map(hex::encode),
            key_id: if used_vault_auth {
                key_id_hex.clone()
            } else {
                None
            },
            consumed_recovery_ids: state_to_write.consumed_recovery_ids.clone(),
            updated_at_ms: now_ms,
        };
        let auth_state = if used_vault_auth {
            AuthState::HmacBound
        } else {
            AuthState::LegacyUnauthenticated
        };
        let sealed_anchor = seal_replay_anchor_v2(&anchor_v2, auth_state, maybe_key.as_ref())?;

        let vault_encoded = if used_vault_auth {
            if Self::ledger_is_unauth_v1(&self.updates_dir)
                || Self::ledger_is_unauth_v2(&self.updates_dir)
            {
                return Err(
                    "Refusing to mark OS vault floor as Bound while an unauthenticated recovery ledger remains on disk."
                        .to_string(),
                );
            }
            let vf = VaultFloorV2 {
                schema_version: 2,
                key_state: VaultKeyState::Bound,
                committed_recovery_generation: state_to_write.recovery_generation,
                committed_consumed_recovery_count: state_to_write.consumed_recovery_count,
                committed_updated_at_ms: now_ms,
                committed_channels,
                committed_ledger_env_sha256: env_sha_opt,
                committed_ledger_payload_sha256: payload_sha_opt,
                committed_key_id: key_id_bytes,
                committed_anchor_env_sha256: Some(sealed_anchor.env_sha256),
                pending_tx: None,
            };
            Some(vf.encode_compact()?)
        } else {
            None
        };

        let state_json = serde_json::to_string_pretty(&state_to_write)
            .map_err(|e| format!("Failed serializing update state: {e}"))?;
        let sentinel_bytes = if !Self::initialized_sentinel_path(&self.updates_dir).exists() {
            Some(
                serde_json::json!({
                    "initialized": true,
                    "timestamp_ms": now_ms,
                })
                .to_string(),
            )
        } else {
            None
        };

        // Commit order: state.json -> .initialized -> .replay_anchor.json -> VaultFloorV2.
        Self::atomic_write_file(&self.updates_dir, STATE_FILE_NAME, state_json.as_bytes())?;
        if let Some(sentinel) = sentinel_bytes {
            Self::atomic_write_file(
                &self.updates_dir,
                INITIALIZED_SENTINEL_NAME,
                sentinel.as_bytes(),
            )?;
        }
        Self::atomic_write_file(
            &self.updates_dir,
            REPLAY_ANCHOR_NAME,
            &sealed_anchor.env_bytes,
        )?;
        if let Some(ref encoded) = vault_encoded {
            self.trust_store
                .store_floor(&self.vault_namespace, encoded)?;
        }
        Ok(used_vault_auth)
    }

    pub fn check_operation_allowed(&self, action: &str) -> Result<(), String> {
        let tx_guard = acquire_tx_lock(&self.updates_dir, self.lock_timeout)?;
        let tx = OtaTxContext::from_guard(&tx_guard);
        let _ = self.revalidate_and_reload_tx(&tx, action)?;
        Ok(())
    }

    fn sync_runtime_from_valid_reload(
        &self,
        loaded: &PersistedUpdateState,
        probe: &VaultProbeResult,
        auth_required: bool,
    ) {
        let mut g = self.runtime.lock().unwrap();
        g.persisted = loaded.clone();
        if auth_required && probe.key.is_some() {
            g.persisted.anchor_authenticated = true;
            g.persisted.vault_key_id = probe.key.as_ref().map(compute_vault_key_id_hex);
        }
        g.anchor_protection_mode = probe.mode.clone();
        g.trust_store_backend = probe.backend.clone();
        g.trust_store_error = None;
        g.vault_auth_unavailable = false;
        g.pending_recovery_state = None;
        g.pending_recovery_target_generation = None;
        g.state_corrupted = false;
        g.recovery_required = false;
    }

    /// Completes ONLY already-`VaultCommitted` transactions (matching key state) or healthy
    /// `HmacV1` migrations (with live key) under the active cross-process transaction lock.
    /// Never auto-completes `Prepared`, `KeyStored`, `LedgerStaged`, `LedgerPromoted`, or
    /// `FinalizingPinPromoted` normal/re-key recovery transactions (those stay fail-closed until
    /// explicit `authorize_state_recovery`).
    fn reconcile_auto_finalizable_tx(
        &self,
        tx: &OtaTxContext<'_>,
        mut probe: VaultProbeResult,
    ) -> Result<VaultProbeResult, String> {
        if matches!(
            probe.state,
            VaultProbeState::Unavailable(_) | VaultProbeState::Corrupted(_)
        ) {
            return Ok(probe);
        }
        let auto_action = match probe.floor {
            ParsedVaultFloor::V2(ref vf) => vf.pending_tx.as_ref().and_then(|ptx| {
                let can_finish = match ptx.state {
                    PendingTxState::VaultCommitted => {
                        (vf.key_state == VaultKeyState::Bound && probe.key.is_some())
                            || (vf.key_state == VaultKeyState::KeylessVaultPinned
                                && probe.key.is_none())
                    }
                    _ => {
                        ptx.tx_kind == PendingTxKind::V1ToV2Migration
                            && ptx.migration_origin == Some(MigrationOrigin::HmacV1)
                            && probe.key.is_some()
                    }
                };
                if can_finish {
                    let keep_locked = vf.key_state == VaultKeyState::KeylessVaultPinned;
                    let clear_reason = if ptx.tx_kind == PendingTxKind::V1ToV2Migration {
                        None
                    } else {
                        Some(format!(
                            "Completed committed recovery transaction (gen={}).",
                            vf.committed_recovery_generation
                        ))
                    };
                    Some((vf.clone(), ptx.clone(), keep_locked, clear_reason))
                } else {
                    None
                }
            }),
            _ => None,
        };
        if let Some((vf, ptx, keep_locked, clear_reason)) = auto_action {
            self.finalize_pending_tx_inner(
                tx,
                &vf,
                probe.key.as_ref(),
                &ptx,
                keep_locked,
                clear_reason,
                None,
                Vec::new(),
            )?;
            probe = Self::probe_trust_store(self.trust_store.as_ref(), &self.vault_namespace);
        }
        Ok(probe)
    }

    fn ensure_state_trusted(&self, g: &RuntimeState, action: &str) -> Result<(), String> {
        if let Some(ref key_err) = self.key_config_error {
            return Err(format!(
                "Cannot {action}: OTA trusted public key configuration is invalid ({key_err})."
            ));
        }
        if let Some(ref p_err) = g.persistence_error {
            return Err(format!(
                "Cannot {action}: OTA persistence is unavailable ({p_err})."
            ));
        }
        if g.pending_recovery_state.is_some() {
            return Err(format!(
                "Cannot {action}: an OTA recovery transaction is pending ({}) and locked fail-closed. Explicit fresh recovery authorization is required.",
                g.pending_recovery_state.as_deref().unwrap_or("pending")
            ));
        }
        if g.anchor_protection_mode == "vault_corrupted" {
            return Err(format!(
                "Cannot {action}: OS credential vault OTA entry is corrupted or missing its key and locked fail-closed ({}).",
                g.trust_store_error
                    .as_deref()
                    .unwrap_or("corrupted or missing vault secret")
            ));
        }
        if g.vault_auth_unavailable {
            return Err(format!(
                "Cannot {action}: Refusing to downgrade an OS-vault-authenticated installation while the OS vault is unavailable ({}).",
                g.trust_store_error
                    .as_deref()
                    .unwrap_or("vault unavailable")
            ));
        }
        if self.config.require_authenticated_trust_store
            && g.anchor_protection_mode != "os_vault_hmac"
        {
            return Err(format!(
                "Cannot {action}: authenticated OS trust store is required on this platform but unavailable ({}).",
                g.trust_store_error
                    .as_deref()
                    .unwrap_or(&g.anchor_protection_mode)
            ));
        }
        if g.state_corrupted || g.recovery_required {
            return Err(format!(
                "Cannot {action}: OTA anti-replay state is corrupted, tampered, or missing after initialization and locked fail-closed. Explicit recovery authorization is required."
            ));
        }
        Ok(())
    }

    /// Re-probes the OS trust store and reloads + re-authenticates authoritative on-disk
    /// state/anchor/ledger under the active cross-process `OtaTxLock` (never holding
    /// `runtime.lock()` during disk/vault I/O). Never deletes valid staged packages or quarantines
    /// files during a live check.
    fn revalidate_and_reload_tx(
        &self,
        tx: &OtaTxContext<'_>,
        action: &str,
    ) -> Result<(PersistedUpdateState, VaultProbeResult), String> {
        let local_persistence_err = {
            let g = self.runtime.lock().unwrap();
            g.persistence_error.clone()
        };
        if let Some(p_err) = local_persistence_err {
            return Err(format!(
                "Cannot {action}: OTA persistence is unavailable ({p_err})."
            ));
        }

        let probe_initial =
            Self::probe_trust_store(self.trust_store.as_ref(), &self.vault_namespace);
        let probe = self.reconcile_auto_finalizable_tx(tx, probe_initial)?;

        let cached_anchor_auth = {
            let g = self.runtime.lock().unwrap();
            g.persisted.anchor_authenticated
        };
        let existing_auth_evidence = Self::anchor_has_mac(&self.updates_dir)
            || Self::ledger_has_mac(&self.updates_dir)
            || probe.floor.is_some()
            || Self::peek_persisted_anchor_authenticated(&self.updates_dir)
            || cached_anchor_auth;
        let vault_corrupted = matches!(probe.state, VaultProbeState::Corrupted(_));
        let vault_unavailable = matches!(probe.state, VaultProbeState::Unavailable(_));
        let vault_pending = matches!(probe.state, VaultProbeState::PendingRecovery(_));
        let vault_key_missing = matches!(probe.state, VaultProbeState::MissingKey(_))
            || (matches!(probe.state, VaultProbeState::Ready)
                && probe.key.is_none()
                && existing_auth_evidence);
        let vault_policy_blocked = vault_unavailable
            && (self.config.require_authenticated_trust_store || existing_auth_evidence);
        let auth_required = probe.key.is_some()
            || existing_auth_evidence
            || self.config.require_authenticated_trust_store
            || vault_corrupted
            || vault_key_missing
            || vault_pending;

        if vault_corrupted || vault_key_missing || vault_pending || vault_policy_blocked {
            let reason = probe
                .error
                .clone()
                .unwrap_or_else(|| "OS credential vault failed live verification.".to_string());
            let mut g = self.runtime.lock().unwrap();
            g.anchor_protection_mode = if vault_unavailable {
                "unauthenticated_local".to_string()
            } else {
                "vault_corrupted".to_string()
            };
            g.trust_store_backend = probe.backend.clone();
            g.trust_store_error = Some(reason.clone());
            g.vault_auth_unavailable = vault_policy_blocked;
            g.pending_recovery_state = probe
                .floor
                .pending_tx()
                .map(|ptx| ptx.state.as_str().to_string());
            g.pending_recovery_target_generation =
                probe.floor.pending_tx().map(|ptx| ptx.target_gen);
            if vault_corrupted || vault_key_missing || vault_pending {
                g.state_corrupted = true;
                g.recovery_required = true;
            }
            g.phase = "error".to_string();
            g.last_error = Some(reason.clone());
            g.message = if vault_policy_blocked {
                format!(
                    "Cannot {action}: Refusing to downgrade an OS-vault-authenticated installation while the OS vault is unavailable (live OS trust-store check failed; staged packages preserved): {reason}"
                )
            } else {
                format!(
                    "Cannot {action}: live OS trust-store verification failed (staged packages preserved): {reason}"
                )
            };
            return Err(g.message.clone());
        }

        if self.config.require_authenticated_trust_store && probe.mode != "os_vault_hmac" {
            let mut g = self.runtime.lock().unwrap();
            let detail = probe.error.as_deref().unwrap_or(&probe.mode);
            let msg = format!(
                "Cannot {action}: authenticated OS trust store is required on this platform but unavailable ({detail})."
            );
            g.phase = "error".to_string();
            g.last_error = Some(msg.clone());
            g.message = msg.clone();
            return Err(msg);
        }

        let (loaded, load_corrupted, load_err) = Self::load_persisted_strict(
            &self.updates_dir,
            false,
            false,
            probe.key.as_ref(),
            &probe.floor,
            auth_required,
        );
        if load_corrupted {
            let reason = load_err
                .unwrap_or_else(|| "Live OTA state/anchor/ledger verification failed.".to_string());
            let mut g = self.runtime.lock().unwrap();
            g.persisted = loaded;
            g.state_corrupted = true;
            g.recovery_required = true;
            g.phase = "error".to_string();
            g.last_error = Some(reason.clone());
            g.message = format!(
                "Cannot {action}: live OTA anti-replay verification failed (staged packages preserved): {reason}"
            );
            return Err(g.message.clone());
        }

        self.sync_runtime_from_valid_reload(&loaded, &probe, auth_required);
        let g = self.runtime.lock().unwrap();
        self.ensure_state_trusted(&g, action)?;
        drop(g);
        Ok((loaded, probe))
    }

    /// Reads authoritative `state.json` under `OtaTxLock` for recovery without quarantining or
    /// modifying disk files. Preserves higher known floors and unions quarantined filenames.
    fn read_authoritative_state_for_recovery(
        &self,
        _tx: &OtaTxContext<'_>,
    ) -> PersistedUpdateState {
        let cached = self.runtime.lock().unwrap().persisted.clone();
        let path = Self::state_path(&self.updates_dir);
        let mut base = match read_bounded_string(&path, MAX_STATE_FILE_BYTES)
            .ok()
            .and_then(|raw| serde_json::from_str::<PersistedUpdateState>(&raw).ok())
        {
            Some(mut disk) => {
                // Preserve exact on-disk consumed_recovery_ids so oversized (> 64) unauthenticated
                // lists are rejected fail-closed instead of silently truncated by merge_replay_floors.
                let raw_disk_ids = disk.consumed_recovery_ids.clone();
                // Keep any higher floors already observed in memory (never regress a floor).
                let mem_anchor = ReplayAnchor {
                    last_sequence_by_channel: cached.last_sequence_by_channel.clone(),
                    last_version_by_channel: cached.last_version_by_channel.clone(),
                    last_build_by_channel: cached.last_build_by_channel.clone(),
                    recovery_generation: cached.recovery_generation,
                    consumed_recovery_count: cached.consumed_recovery_count,
                    consumed_recovery_ledger_sha256: cached.consumed_recovery_ledger_sha256.clone(),
                    consumed_recovery_ids: Vec::new(),
                    updated_at_ms: 0,
                };
                Self::merge_replay_floors(&mut disk, &mem_anchor);
                disk.consumed_recovery_ids = raw_disk_ids;
                if cached.anchor_authenticated {
                    disk.anchor_authenticated = true;
                }
                for q in &cached.quarantined_state_files {
                    if !disk.quarantined_state_files.contains(q) {
                        disk.quarantined_state_files.push(q.clone());
                    }
                }
                disk
            }
            None => cached,
        };
        for q in Self::list_quarantined_state_files(&self.updates_dir) {
            if !base.quarantined_state_files.contains(&q) {
                base.quarantined_state_files.push(q);
            }
        }
        base.quarantined_state_files.sort();
        base
    }

    fn record_persistence_failure(&self, g: &mut RuntimeState, err: &str) {
        let msg = format!("OTA persistence error: {err}");
        tracing::error!(target: "celestial_ota", "{msg}");
        g.persistence_error = Some(msg.clone());
        g.phase = "error".to_string();
        g.last_error = Some(msg.clone());
        g.message = msg;
    }

    fn write_vault_floor_tx(
        &self,
        _tx: &OtaTxContext<'_>,
        vf: &VaultFloorV2,
    ) -> Result<(), String> {
        let encoded = vf.encode_compact()?;
        self.trust_store
            .store_floor(&self.vault_namespace, &encoded)
    }

    fn stage_ledger_file_tx(&self, _tx: &OtaTxContext<'_>, bytes: &[u8]) -> Result<(), String> {
        Self::atomic_write_file(&self.updates_dir, RECOVERY_LEDGER_STAGED_NAME, bytes)
    }

    fn promote_staged_ledger_file_tx(&self, _tx: &OtaTxContext<'_>) -> Result<(), String> {
        let src = Self::staged_ledger_path(&self.updates_dir);
        let dst = Self::recovery_ledger_path(&self.updates_dir);
        std::fs::rename(&src, &dst).map_err(|e| {
            format!(
                "Failed atomically promoting staged recovery ledger (active ledger preserved): {e}"
            )
        })?;
        sync_parent_dir(&self.updates_dir)?;
        Ok(())
    }

    fn file_sha256_optional(path: &Path) -> Result<Option<[u8; 32]>, String> {
        Ok(
            read_bounded_bytes_optional(path, MAX_RECOVERY_LEDGER_BYTES)?
                .map(|bytes| sha256_bytes(&bytes)),
        )
    }

    fn read_state_for_sync(&self, vf: &VaultFloorV2) -> PersistedUpdateState {
        let mut s = read_bounded_string(&Self::state_path(&self.updates_dir), MAX_STATE_FILE_BYTES)
            .ok()
            .and_then(|raw| serde_json::from_str::<PersistedUpdateState>(&raw).ok())
            .unwrap_or_default();
        let (seqs, vers, builds) = channel_maps_from_floors(&vf.committed_channels);
        s.last_sequence_by_channel = seqs.into_iter().collect();
        s.last_version_by_channel = vers.into_iter().collect();
        s.last_build_by_channel = builds.into_iter().collect();
        s.recovery_generation = vf.committed_recovery_generation;
        s.consumed_recovery_count = vf.committed_consumed_recovery_count;
        s.consumed_recovery_ledger_sha256 = vf.committed_ledger_env_sha256.map(hex::encode);
        s.consumed_recovery_ledger_payload_sha256 =
            vf.committed_ledger_payload_sha256.map(hex::encode);
        s.vault_key_id = vf.committed_key_id.map(hex::encode);
        let q = Self::list_quarantined_state_files(&self.updates_dir);
        for name in q {
            if !s.quarantined_state_files.contains(&name) {
                s.quarantined_state_files.push(name);
            }
        }
        s.quarantined_state_files.sort();
        s
    }

    /// Migrates a healthy, HMAC-verified v1 installation (`LegacyV1` vault floor + live key) to
    /// `VaultFloorV2` + v2 envelopes through the crash-safe `V1ToV2Migration` transaction.
    fn migrate_healthy_v1_to_v2(
        &self,
        tx_ctx: &OtaTxContext<'_>,
        v1_floor: &ReplayAnchor,
        live_key: &[u8; 32],
    ) -> Result<(), String> {
        let live_kid = compute_vault_key_id(live_key);
        let committed_channels = channel_floors_from_maps(
            &v1_floor.last_sequence_by_channel,
            &v1_floor.last_version_by_channel,
            &v1_floor.last_build_by_channel,
        )?;
        let ledger_path = Self::recovery_ledger_path(&self.updates_dir);
        let (
            v1_sha_opt,
            target_env_sha,
            target_payload_sha,
            entry_count,
            prev_entry_hash,
            mig_origin,
            mig_entry_auth,
            mig_entry_kid,
            target_gen,
        ) = if ledger_path.exists() || v1_floor.consumed_recovery_count > 0 {
            let raw_v1_sha = Self::file_sha256_optional(&ledger_path)?;
            let v1_unauth_but_vault_pinned = Self::ledger_is_unauth_v1(&self.updates_dir)
                && raw_v1_sha.is_some()
                && v1_floor
                    .consumed_recovery_ledger_sha256
                    .as_deref()
                    .and_then(|s| parse_sha256_hex_anycase(s).ok())
                    == raw_v1_sha;
            let (v1_auth_mode, origin, entry_auth, entry_kid) = if v1_unauth_but_vault_pinned {
                (
                    LedgerAuthMode::RequireVaultPin,
                    MigrationOrigin::VaultPinnedV1,
                    AuthState::VaultPinned,
                    None,
                )
            } else {
                (
                    LedgerAuthMode::RequireHmac(live_key),
                    MigrationOrigin::HmacV1,
                    AuthState::HmacBound,
                    Some(live_kid),
                )
            };
            let (v1_opt, _) = match Self::load_and_verify_recovery_ledger_v1(
                &self.updates_dir,
                v1_auth_mode,
                v1_floor.consumed_recovery_ledger_sha256.as_deref(),
                v1_floor.consumed_recovery_count,
            )? {
                Some((l, sha)) => (Some(l), sha),
                None => return Err("Missing v1 recovery ledger during migration.".into()),
            };
            let v1 = v1_opt.unwrap();
            let v1_sha = raw_v1_sha
                .ok_or_else(|| "Missing v1 recovery ledger bytes during migration.".to_string())?;
            let max_entry_gen = v1.entries.iter().map(|e| e.generation).max().unwrap_or(0);
            let effective_gen = v1_floor.recovery_generation.max(max_entry_gen);
            let v2 = convert_v1_ledger_to_v2(
                &v1,
                v1_sha,
                effective_gen,
                origin,
                entry_auth,
                entry_kid.as_ref(),
            )?;
            let sealed = seal_recovery_ledger_v2(&v2, AuthState::HmacBound, Some(live_key))?;
            let tip = last_entry_hash_or_zero(&v2)?;
            (
                Some(v1_sha),
                Some(sealed.env_sha256),
                Some(sealed.payload_sha256),
                v2.entries.len() as u64,
                tip,
                origin,
                entry_auth,
                entry_kid,
                effective_gen,
            )
        } else {
            (
                None,
                None,
                None,
                0,
                ZERO_HASH_32,
                MigrationOrigin::HmacV1,
                AuthState::HmacBound,
                Some(live_kid),
                v1_floor.recovery_generation,
            )
        };
        let _ = (mig_entry_auth, mig_entry_kid);

        let now_ms = chrono::Utc::now()
            .timestamp_millis()
            .max(v1_floor.updated_at_ms.saturating_add(1));
        let mig_id_hash = sha256_bytes(
            format!(
                "celestial-v1-to-v2-migration-id-v1\0{}\0{target_gen}\0{entry_count}",
                v1_sha_opt.map(hex::encode).unwrap_or_else(|| "none".into()),
            )
            .as_bytes(),
        );
        let committed_env_pin = if entry_count > 0 { v1_sha_opt } else { None };
        let committed_payload_pin = if entry_count > 0 {
            target_payload_sha
        } else {
            None
        };
        let base_vf = VaultFloorV2 {
            schema_version: 2,
            key_state: VaultKeyState::Bound,
            committed_recovery_generation: target_gen,
            committed_consumed_recovery_count: entry_count,
            committed_updated_at_ms: v1_floor.updated_at_ms,
            committed_channels,
            committed_ledger_env_sha256: committed_env_pin,
            committed_ledger_payload_sha256: committed_payload_pin,
            committed_key_id: Some(live_kid),
            committed_anchor_env_sha256: None,
            pending_tx: Some(PendingRecoveryTx {
                state: PendingTxState::Prepared,
                tx_kind: PendingTxKind::V1ToV2Migration,
                channel: UpdateChannel::Stable,
                mode: PendingMode::V1ToV2Migration,
                target_auth_state: AuthState::HmacBound,
                migration_origin: Some(mig_origin),
                target_gen,
                target_count: entry_count,
                expected_gen: None,
                started_at_ms: now_ms,
                auth_id_hash: mig_id_hash,
                binding_hash: mig_id_hash,
                target_prev_entry_hash: prev_entry_hash,
                prev_key_id: Some(live_kid),
                target_key_id: Some(live_kid),
                target_ledger_env_sha256: None,
                target_ledger_payload_sha256: committed_payload_pin,
                target_manifest_sha256: None,
                v1_ledger_sha256: v1_sha_opt,
                delta: ChannelDelta::default(),
            }),
        };
        let _ = target_env_sha;
        // Permanently latch v2 in the OS vault BEFORE modifying any disk file.
        self.write_vault_floor_tx(tx_ctx, &base_vf)?;
        let tx = base_vf.pending_tx.clone().unwrap();
        self.finalize_pending_tx_inner(
            tx_ctx,
            &base_vf,
            Some(live_key),
            &tx,
            false,
            None,
            None,
            Vec::new(),
        )?;
        Ok(())
    }

    /// H-3 fix: migrates an unauthenticated legacy v1 ledger (`mac_hex: None`, no prior auth
    /// evidence, no vault key/floor) into v2 format BEFORE a vault key is created on disk,
    /// preserving `LegacyUnauthenticated` provenance on every migrated entry (never inventing
    /// authentication for untrusted history) while latching v2 permanently in the OS vault.
    fn migrate_unauth_legacy_v1_ledger_with_vault(
        &self,
        tx_ctx: &OtaTxContext<'_>,
        persisted: &PersistedUpdateState,
    ) -> Result<(), String> {
        let ledger_path = Self::recovery_ledger_path(&self.updates_dir);
        let (v1, v1_sha) = Self::load_and_verify_recovery_ledger_v1(
            &self.updates_dir,
            LedgerAuthMode::UnauthenticatedLocal,
            None,
            persisted.consumed_recovery_count,
        )?
        .ok_or_else(|| {
            "Unauthenticated legacy v1 ledger disappeared before migration.".to_string()
        })?;
        let committed_channels = channel_floors_from_maps(
            &persisted.last_sequence_by_channel,
            &persisted.last_version_by_channel,
            &persisted.last_build_by_channel,
        )?;
        let entry_count = v1.entries.len() as u64;
        let max_gen = v1
            .entries
            .iter()
            .map(|e| e.generation)
            .max()
            .unwrap_or(0)
            .max(persisted.recovery_generation);
        let new_key = random_bytes_32()?;
        let new_kid = compute_vault_key_id(&new_key);
        let v2 = convert_v1_ledger_to_v2(
            &v1,
            v1_sha,
            max_gen,
            MigrationOrigin::UnauthenticatedLegacyV1,
            AuthState::LegacyUnauthenticated,
            None,
        )?;
        let sealed = seal_recovery_ledger_v2(&v2, AuthState::HmacBound, Some(&new_key))?;
        let tip = last_entry_hash_or_zero(&v2)?;
        let now_ms = chrono::Utc::now().timestamp_millis();
        let mig_id_hash = sha256_bytes(
            format!(
                "celestial-v1-to-v2-migration-id-v1\0{}\0{max_gen}\0{entry_count}",
                hex::encode(v1_sha)
            )
            .as_bytes(),
        );
        let mut vf = VaultFloorV2 {
            schema_version: 2,
            key_state: VaultKeyState::None,
            committed_recovery_generation: 0,
            committed_consumed_recovery_count: 0,
            committed_updated_at_ms: 0,
            committed_channels: BTreeMap::new(),
            committed_ledger_env_sha256: None,
            committed_ledger_payload_sha256: None,
            committed_key_id: None,
            committed_anchor_env_sha256: None,
            pending_tx: None,
        };
        // First prepare migration with exact v1 committed snapshot (keeps VaultFloorV2 invariants strict).
        vf.key_state = VaultKeyState::KeylessVaultPinned;
        vf.committed_recovery_generation = max_gen;
        vf.committed_consumed_recovery_count = entry_count;
        vf.committed_channels = committed_channels;
        vf.committed_ledger_env_sha256 = if entry_count > 0 { Some(v1_sha) } else { None };
        vf.committed_ledger_payload_sha256 = if entry_count > 0 {
            Some(sealed.payload_sha256)
        } else {
            None
        };
        vf.pending_tx = Some(PendingRecoveryTx {
            state: PendingTxState::Prepared,
            tx_kind: PendingTxKind::V1ToV2Migration,
            channel: persisted.channel,
            mode: PendingMode::V1ToV2Migration,
            target_auth_state: AuthState::HmacBound,
            migration_origin: Some(MigrationOrigin::UnauthenticatedLegacyV1),
            target_gen: max_gen,
            target_count: entry_count,
            expected_gen: None,
            started_at_ms: now_ms,
            auth_id_hash: mig_id_hash,
            binding_hash: mig_id_hash,
            target_prev_entry_hash: tip,
            prev_key_id: None,
            target_key_id: Some(new_kid),
            target_ledger_env_sha256: None,
            target_ledger_payload_sha256: if entry_count > 0 {
                Some(sealed.payload_sha256)
            } else {
                None
            },
            target_manifest_sha256: None,
            v1_ledger_sha256: Some(v1_sha),
            delta: ChannelDelta::default(),
        });
        let _ = ledger_path;
        // 1. Permanently latch v2 in OS vault BEFORE creating key.
        self.write_vault_floor_tx(tx_ctx, &vf)?;
        // 2. Store new key and record KeyStored.
        self.trust_store
            .store_key(&self.vault_namespace, &new_key)?;
        vf.pending_tx.as_mut().unwrap().state = PendingTxState::KeyStored;
        self.write_vault_floor_tx(tx_ctx, &vf)?;
        // 3. Stage, backup v1, promote, commit, sync anchor/sentinel/state, clear pending_tx!
        let tx = vf.pending_tx.clone().unwrap();
        self.finalize_pending_tx_inner(
            tx_ctx,
            &vf,
            Some(&new_key),
            &tx,
            false,
            None,
            None,
            persisted.consumed_recovery_ids.clone(),
        )?;
        Ok(())
    }

    /// H-1 fix: re-seals an unauthenticated v2 ledger (`auth_state: LegacyUnauthenticated`,
    /// `key_id: None`, `mac_hex: None`, no vault key/floor) under a newly established OS vault key
    /// through the crash-safe `V1ToV2Migration` transaction state machine, preserving every entry
    /// (including `LegacyUnauthenticated` entry provenance, `id_hash`, hash chain, and digests)
    /// and never marking `VaultFloorV2` as `Bound` while the ledger remains unauthenticated.
    fn migrate_unauth_legacy_v2_ledger_with_vault(
        &self,
        tx_ctx: &OtaTxContext<'_>,
        persisted: &PersistedUpdateState,
    ) -> Result<(), String> {
        let path = Self::recovery_ledger_path(&self.updates_dir);
        let raw_bytes = read_bounded_bytes(&path, MAX_RECOVERY_LEDGER_BYTES)
            .map_err(|e| format!("Failed reading unauthenticated v2 recovery ledger: {e}"))?;
        let verified = verify_recovery_ledger_v2_bytes(
            &raw_bytes,
            None,
            None,
            None,
            None,
            true,
            None,
            persisted.consumed_recovery_count,
            None,
        )?;
        if verified.auth_state != AuthState::LegacyUnauthenticated {
            return Err(format!(
                "Expected LegacyUnauthenticated v2 recovery ledger for migration, got '{}'.",
                verified.auth_state.as_str()
            ));
        }
        let v2 = verified.ledger;
        let src_env_sha = verified.env_sha256;
        let src_pl_sha = verified.payload_sha256;
        let entry_count = v2.entries.len() as u64;

        // Fail closed if state.json carries malformed or conflicting ledger digest metadata.
        if let Some(ref s_env) = persisted.consumed_recovery_ledger_sha256 {
            let s_env_bytes = parse_sha256_hex_anycase(s_env).map_err(|_| {
                "Malformed consumed_recovery_ledger_sha256 in state.json during v2 migration."
                    .to_string()
            })?;
            if persisted.consumed_recovery_count == 0 {
                return Err(
                    "Inconsistent state.json: consumed_recovery_ledger_sha256 present with count 0 during v2 migration."
                        .to_string(),
                );
            }
            if persisted.consumed_recovery_count == entry_count
                && !constant_time_eq(&s_env_bytes, &src_env_sha)
            {
                return Err(
                    "Unauthenticated v2 recovery ledger SHA-256 does not match state.json (fail-closed)."
                        .to_string(),
                );
            }
        }
        if let Some(ref s_pl) = persisted.consumed_recovery_ledger_payload_sha256 {
            let s_pl_bytes = parse_sha256_hex_anycase(s_pl).map_err(|_| {
                "Malformed consumed_recovery_ledger_payload_sha256 in state.json during v2 migration."
                    .to_string()
            })?;
            if persisted.consumed_recovery_count == 0 {
                return Err(
                    "Inconsistent state.json: consumed_recovery_ledger_payload_sha256 present with count 0 during v2 migration."
                        .to_string(),
                );
            }
            if persisted.consumed_recovery_count == entry_count
                && !constant_time_eq(&s_pl_bytes, &src_pl_sha)
            {
                return Err(
                    "Unauthenticated v2 recovery ledger payload SHA-256 does not match state.json (fail-closed)."
                        .to_string(),
                );
            }
        }

        let committed_channels = channel_floors_from_maps(
            &persisted.last_sequence_by_channel,
            &persisted.last_version_by_channel,
            &persisted.last_build_by_channel,
        )?;
        let max_gen = v2
            .entries
            .iter()
            .map(|e| e.generation)
            .max()
            .unwrap_or(0)
            .max(persisted.recovery_generation);
        let new_key = random_bytes_32()?;
        let new_kid = compute_vault_key_id(&new_key);
        let sealed = seal_recovery_ledger_v2(&v2, AuthState::HmacBound, Some(&new_key))?;
        if !constant_time_eq(&sealed.payload_sha256, &src_pl_sha) {
            return Err(
                "Re-sealed v2 recovery ledger payload digest unexpectedly changed during migration."
                    .to_string(),
            );
        }
        let tip = last_entry_hash_or_zero(&v2)?;
        let now_ms = chrono::Utc::now().timestamp_millis().max(1);
        let mig_id_hash = sha256_bytes(
            format!(
                "celestial-v2-unauth-to-auth-migration-id-v1\0{}\0{max_gen}\0{entry_count}",
                hex::encode(src_env_sha)
            )
            .as_bytes(),
        );
        // Latch KeylessVaultPinned (never Bound!) while the ledger on disk is still unauthenticated.
        let mut vf = VaultFloorV2 {
            schema_version: 2,
            key_state: VaultKeyState::KeylessVaultPinned,
            committed_recovery_generation: max_gen,
            committed_consumed_recovery_count: entry_count,
            committed_updated_at_ms: 0,
            committed_channels,
            committed_ledger_env_sha256: if entry_count > 0 {
                Some(src_env_sha)
            } else {
                None
            },
            committed_ledger_payload_sha256: if entry_count > 0 {
                Some(sealed.payload_sha256)
            } else {
                None
            },
            committed_key_id: None,
            committed_anchor_env_sha256: None,
            pending_tx: Some(PendingRecoveryTx {
                state: PendingTxState::Prepared,
                tx_kind: PendingTxKind::V1ToV2Migration,
                channel: persisted.channel,
                mode: PendingMode::V1ToV2Migration,
                target_auth_state: AuthState::HmacBound,
                migration_origin: Some(MigrationOrigin::UnauthenticatedLegacyV2),
                target_gen: max_gen,
                target_count: entry_count,
                expected_gen: None,
                started_at_ms: now_ms,
                auth_id_hash: mig_id_hash,
                binding_hash: mig_id_hash,
                target_prev_entry_hash: tip,
                prev_key_id: None,
                target_key_id: Some(new_kid),
                target_ledger_env_sha256: None,
                target_ledger_payload_sha256: if entry_count > 0 {
                    Some(sealed.payload_sha256)
                } else {
                    None
                },
                target_manifest_sha256: None,
                v1_ledger_sha256: Some(src_env_sha),
                delta: ChannelDelta::default(),
            }),
        };
        // Preflight-verify compact encoding fits before mutating vault or disk.
        let _ = vf.encode_compact()?;
        // 1. Permanently latch Prepared (KeylessVaultPinned) in OS vault BEFORE creating key.
        self.write_vault_floor_tx(tx_ctx, &vf)?;
        // 2. Store new vault key and advance to KeyStored.
        self.trust_store
            .store_key(&self.vault_namespace, &new_key)?;
        vf.pending_tx.as_mut().unwrap().state = PendingTxState::KeyStored;
        self.write_vault_floor_tx(tx_ctx, &vf)?;
        // 3. Stage, back up unauth ledger, promote, commit VaultCommitted (Bound), sync, clear pending_tx.
        let tx = vf.pending_tx.clone().unwrap();
        self.finalize_pending_tx_inner(
            tx_ctx,
            &vf,
            Some(&new_key),
            &tx,
            false,
            None,
            None,
            persisted.consumed_recovery_ids.clone(),
        )?;
        Ok(())
    }

    /// Migrates a legacy v1 vault-pinned ledger (missing key, with or without `mac_hex`) into
    /// v2 `KeylessVaultPinned` state without inventing HMAC authentication or losing consumed IDs.
    fn migrate_v1_vault_pinned_to_v2(
        &self,
        tx_ctx: &OtaTxContext<'_>,
        v1_floor: &ReplayAnchor,
        v1_ledger: &RecoveryLedger,
        v1_sha: [u8; 32],
    ) -> Result<VaultFloorV2, String> {
        let committed_channels = channel_floors_from_maps(
            &v1_floor.last_sequence_by_channel,
            &v1_floor.last_version_by_channel,
            &v1_floor.last_build_by_channel,
        )?;
        let v2 = convert_v1_ledger_to_v2(
            v1_ledger,
            v1_sha,
            v1_floor.recovery_generation,
            MigrationOrigin::VaultPinnedV1,
            AuthState::VaultPinned,
            None,
        )?;
        let sealed = seal_recovery_ledger_v2(&v2, AuthState::KeylessVaultPinned, None)?;
        let tip = last_entry_hash_or_zero(&v2)?;
        let entry_count = v2.entries.len() as u64;
        let now_ms = chrono::Utc::now()
            .timestamp_millis()
            .max(v1_floor.updated_at_ms.saturating_add(1));
        let mig_id_hash = sha256_bytes(
            format!(
                "celestial-v1-to-v2-migration-id-v1\0{}\0{}\0{entry_count}",
                hex::encode(v1_sha),
                v1_floor.recovery_generation
            )
            .as_bytes(),
        );
        let vf = VaultFloorV2 {
            schema_version: 2,
            key_state: VaultKeyState::KeylessVaultPinned,
            committed_recovery_generation: v1_floor.recovery_generation,
            committed_consumed_recovery_count: entry_count,
            committed_updated_at_ms: v1_floor.updated_at_ms,
            committed_channels,
            committed_ledger_env_sha256: if entry_count > 0 { Some(v1_sha) } else { None },
            committed_ledger_payload_sha256: if entry_count > 0 {
                Some(sealed.payload_sha256)
            } else {
                None
            },
            committed_key_id: None,
            committed_anchor_env_sha256: None,
            pending_tx: Some(PendingRecoveryTx {
                state: PendingTxState::Prepared,
                tx_kind: PendingTxKind::V1ToV2Migration,
                channel: UpdateChannel::Stable,
                mode: PendingMode::V1ToV2Migration,
                target_auth_state: AuthState::KeylessVaultPinned,
                migration_origin: Some(MigrationOrigin::VaultPinnedV1),
                target_gen: v1_floor.recovery_generation,
                target_count: entry_count,
                expected_gen: None,
                started_at_ms: now_ms,
                auth_id_hash: mig_id_hash,
                binding_hash: mig_id_hash,
                target_prev_entry_hash: tip,
                prev_key_id: None,
                target_key_id: None,
                target_ledger_env_sha256: None,
                target_ledger_payload_sha256: if entry_count > 0 {
                    Some(sealed.payload_sha256)
                } else {
                    None
                },
                target_manifest_sha256: None,
                v1_ledger_sha256: Some(v1_sha),
                delta: ChannelDelta::default(),
            }),
        };
        self.write_vault_floor_tx(tx_ctx, &vf)?;
        let tx = vf.pending_tx.clone().unwrap();
        self.finalize_pending_tx_inner(tx_ctx, &vf, None, &tx, true, None, None, Vec::new())
    }

    fn load_verified_v2_base_ledger_pinned(
        &self,
        vf: &VaultFloorV2,
    ) -> Result<(RecoveryLedgerV2, Option<[u8; 32]>), String> {
        let path = Self::recovery_ledger_path(&self.updates_dir);
        if vf.committed_consumed_recovery_count == 0 {
            if path.exists() {
                return Err(
                    "Unexpected .recovery_ledger.json exists while committed_consumed_recovery_count is 0 (fail-closed)."
                        .to_string(),
                );
            }
            return Ok((RecoveryLedgerV2::default(), None));
        }
        let raw_bytes = read_bounded_bytes(&path, MAX_RECOVERY_LEDGER_BYTES)
            .map_err(|e| format!("Failed reading committed recovery ledger: {e}"))?;
        let env_pin = vf
            .committed_ledger_env_sha256
            .ok_or_else(|| "Missing committed_ledger_env_sha256 while count > 0.".to_string())?;
        let payload_pin = vf.committed_ledger_payload_sha256.ok_or_else(|| {
            "Missing committed_ledger_payload_sha256 while count > 0.".to_string()
        })?;
        let env_sha = sha256_bytes(&raw_bytes);
        if !constant_time_eq(&env_sha, &env_pin) {
            return Err(
                "Committed recovery ledger SHA-256 does not match OS vault pin (fail-closed)."
                    .to_string(),
            );
        }
        let env: crate::updates::recovery_protocol::AuthenticatedRecoveryLedgerV2 =
            serde_json::from_slice(&raw_bytes)
                .map_err(|e| format!("Committed recovery ledger v2 envelope malformed: {e}"))?;
        if env.format != RECOVERY_LEDGER_FORMAT_V2 {
            return Err(format!(
                "Unexpected committed recovery ledger format '{}'.",
                env.format
            ));
        }
        let payload_bytes = decode_canonical_b64_std(&env.payload_b64)?;
        let payload_sha = sha256_bytes(&payload_bytes);
        if !constant_time_eq(&payload_sha, &payload_pin) {
            return Err(
                "Committed recovery ledger payload SHA-256 does not match OS vault pin (fail-closed)."
                    .to_string(),
            );
        }
        let ledger: RecoveryLedgerV2 = serde_json::from_slice(&payload_bytes)
            .map_err(|e| format!("Committed recovery ledger v2 payload malformed: {e}"))?;
        crate::updates::recovery_protocol::validate_recovery_ledger_v2(
            &ledger,
            Some(vf.committed_consumed_recovery_count),
            vf.committed_consumed_recovery_count,
            Some(vf.committed_recovery_generation),
        )?;
        Ok((ledger, Some(env_sha)))
    }

    fn load_verified_v2_base_ledger(
        &self,
        vf: &VaultFloorV2,
        live_key: Option<&[u8; 32]>,
    ) -> Result<(RecoveryLedgerV2, Option<[u8; 32]>), String> {
        let path = Self::recovery_ledger_path(&self.updates_dir);
        if vf.committed_consumed_recovery_count == 0 {
            if path.exists() {
                return Err(
                    "Unexpected .recovery_ledger.json exists while committed_consumed_recovery_count is 0 (fail-closed)."
                        .to_string(),
                );
            }
            return Ok((RecoveryLedgerV2::default(), None));
        }
        let live_key_for_verify = match vf.key_state {
            VaultKeyState::Bound => live_key,
            // When K0 is missing (MissingConfirmed) or KeylessVaultPinned, authenticate strictly via
            // the OS-vault SHA-256 envelope + payload pins!
            VaultKeyState::MissingConfirmed | VaultKeyState::KeylessVaultPinned => None,
            VaultKeyState::None => {
                return Err("Invalid vault key_state=none with committed recoveries.".into())
            }
        };
        if let Some(k) = live_key_for_verify {
            let raw_bytes = read_bounded_bytes(&path, MAX_RECOVERY_LEDGER_BYTES)
                .map_err(|e| format!("Failed reading committed recovery ledger: {e}"))?;
            let env_pin = vf.committed_ledger_env_sha256.ok_or_else(|| {
                "Missing committed_ledger_env_sha256 while count > 0.".to_string()
            })?;
            let payload_pin = vf.committed_ledger_payload_sha256.ok_or_else(|| {
                "Missing committed_ledger_payload_sha256 while count > 0.".to_string()
            })?;
            let verified = verify_recovery_ledger_v2_bytes(
                &raw_bytes,
                Some(k),
                vf.committed_key_id.as_ref(),
                Some(&env_pin),
                Some(&payload_pin),
                false,
                Some(vf.committed_consumed_recovery_count),
                vf.committed_consumed_recovery_count,
                Some(vf.committed_recovery_generation),
            )?;
            Ok((verified.ledger, Some(verified.env_sha256)))
        } else {
            self.load_verified_v2_base_ledger_pinned(vf)
        }
    }

    fn verify_ledger_bytes_matches_tx(
        &self,
        raw_bytes: &[u8],
        tx: &PendingRecoveryTx,
        live_key: Option<&[u8; 32]>,
    ) -> Result<crate::updates::recovery_protocol::VerifiedLedgerV2, String> {
        let exp_env = tx
            .target_ledger_env_sha256
            .as_ref()
            .ok_or_else(|| "Pending tx missing target_ledger_env_sha256.".to_string())?;
        let exp_pl = tx
            .target_ledger_payload_sha256
            .as_ref()
            .ok_or_else(|| "Pending tx missing target_ledger_payload_sha256.".to_string())?;
        let key_for_verify = match tx.target_auth_state {
            AuthState::HmacBound => live_key,
            AuthState::KeylessVaultPinned => None,
            _ => {
                return Err(format!(
                    "Invalid pending tx target_auth_state '{}'.",
                    tx.target_auth_state.as_str()
                ))
            }
        };
        let exp_gen = if tx.tx_kind == PendingTxKind::V1ToV2Migration {
            None
        } else {
            Some(tx.target_gen)
        };
        verify_recovery_ledger_v2_bytes(
            raw_bytes,
            key_for_verify,
            tx.target_key_id.as_ref(),
            Some(exp_env),
            Some(exp_pl),
            false,
            Some(tx.target_count),
            tx.target_count,
            exp_gen,
        )
    }

    /// Verifies a promoted `KeylessVaultPinned` ledger against the still-retained `HmacBound`
    /// payload digest pin (`target_ledger_payload_sha256`) when a crash occurred right after
    /// `promote_staged_ledger_file_tx()` and before the vault recorded the keyless rewrite.
    fn verify_promoted_keyless_against_hmac_pin(
        raw: &[u8],
        tx: &PendingRecoveryTx,
    ) -> Result<(RecoveryLedgerV2, [u8; 32], [u8; 32]), String> {
        let target_pl = tx
            .target_ledger_payload_sha256
            .ok_or_else(|| "Pending recovery missing target_ledger_payload_sha256.".to_string())?;
        let target_kid_hex = tx
            .target_key_id
            .map(hex::encode)
            .ok_or_else(|| "Pending hmac_bound recovery missing target_key_id.".to_string())?;
        let env: crate::updates::recovery_protocol::AuthenticatedRecoveryLedgerV2 =
            serde_json::from_slice(raw)
                .map_err(|e| format!("Promoted keyless ledger envelope malformed: {e}"))?;
        if env.format != RECOVERY_LEDGER_FORMAT_V2
            || env.auth_state != AuthState::KeylessVaultPinned
            || env.key_id.is_some()
            || env.mac_hex.is_some()
        {
            return Err(
                "Active recovery ledger is not a valid keyless_vault_pinned envelope.".into(),
            );
        }
        let payload_bytes = decode_canonical_b64_std(&env.payload_b64)?;
        let keyless_payload_sha = sha256_bytes(&payload_bytes);
        let keyless_ledger: RecoveryLedgerV2 = serde_json::from_slice(&payload_bytes)
            .map_err(|e| format!("Promoted keyless ledger payload malformed: {e}"))?;
        let exp_gen = if tx.tx_kind == PendingTxKind::V1ToV2Migration {
            None
        } else {
            Some(tx.target_gen)
        };
        crate::updates::recovery_protocol::validate_recovery_ledger_v2(
            &keyless_ledger,
            Some(tx.target_count),
            tx.target_count,
            exp_gen,
        )?;
        // Deterministically confirm canonical envelope bytes match raw file on disk.
        let resealed =
            seal_recovery_ledger_v2(&keyless_ledger, AuthState::KeylessVaultPinned, None)?;
        let actual_env_sha = sha256_bytes(raw);
        if !constant_time_eq(&resealed.env_sha256, &actual_env_sha) {
            return Err(
                "Promoted keyless ledger envelope does not match canonical serialization.".into(),
            );
        }
        // Deterministically reconstruct the original HmacBound payload and match target_pl!
        let mut reconstructed = keyless_ledger.clone();
        if tx.tx_kind == PendingTxKind::V1ToV2Migration {
            if tx.migration_origin == Some(MigrationOrigin::HmacV1) {
                if let Some(ref mut mig) = reconstructed.migration {
                    mig.origin = MigrationOrigin::HmacV1;
                }
                for e in &mut reconstructed.entries {
                    if e.auth_state == AuthState::VaultPinned {
                        e.auth_state = AuthState::HmacBound;
                        e.target_key_id = Some(target_kid_hex.clone());
                    }
                }
            }
        } else {
            let last = reconstructed.entries.last_mut().ok_or_else(|| {
                "Promoted keyless recovery ledger unexpectedly empty.".to_string()
            })?;
            last.auth_state = AuthState::HmacBound;
            last.target_key_id = Some(target_kid_hex);
        }
        let reconstructed_bytes = serde_json::to_vec(&reconstructed)
            .map_err(|e| format!("Failed serializing reconstructed intended ledger: {e}"))?;
        let reconstructed_sha = sha256_bytes(&reconstructed_bytes);
        if !constant_time_eq(&reconstructed_sha, &target_pl) {
            return Err(
                "Promoted keyless recovery ledger does not match OS vault intended payload pin (fail-closed)."
                    .into(),
            );
        }
        Ok((keyless_ledger, actual_env_sha, keyless_payload_sha))
    }

    #[allow(clippy::too_many_arguments)]
    fn finalize_keyless_from_prepared(
        &self,
        tx_ctx: &OtaTxContext<'_>,
        cur_vf: &mut VaultFloorV2,
        cur_tx: &mut PendingRecoveryTx,
        base_ledger: &RecoveryLedgerV2,
        base_env_sha: Option<&[u8; 32]>,
        intended_ledger: &RecoveryLedgerV2,
        keyless_ledger: &RecoveryLedgerV2,
    ) -> Result<(), String> {
        let intended_payload_bytes = serde_json::to_vec(intended_ledger)
            .map_err(|e| format!("Failed serializing intended target ledger: {e}"))?;
        let intended_payload_sha = sha256_bytes(&intended_payload_bytes);
        let exp_intended_sha = cur_tx.target_ledger_payload_sha256.ok_or_else(|| {
            "Pending transaction missing target_ledger_payload_sha256.".to_string()
        })?;
        if !constant_time_eq(&intended_payload_sha, &exp_intended_sha) {
            return Err(
                "Reconstructed pending recovery ledger payload digest does not match OS vault metadata (fail-closed)."
                    .to_string(),
            );
        }
        // Seal honestly as keyless_vault_pinned (NEVER pretend K1 was persisted!).
        let sealed_keyless =
            seal_recovery_ledger_v2(keyless_ledger, AuthState::KeylessVaultPinned, None)?;
        self.stage_ledger_file_tx(tx_ctx, &sealed_keyless.env_bytes)?;
        cur_tx.state = PendingTxState::FinalizingPinPromoted;
        cur_tx.target_auth_state = AuthState::KeylessVaultPinned;
        cur_tx.target_key_id = None;
        cur_tx.target_ledger_env_sha256 = Some(sealed_keyless.env_sha256);
        cur_tx.target_ledger_payload_sha256 = Some(sealed_keyless.payload_sha256);
        cur_vf.pending_tx = Some(cur_tx.clone());
        let _ = base_ledger;
        let _ = base_env_sha;
        self.write_vault_floor_tx(tx_ctx, cur_vf).map_err(|e| {
            format!(
                "Failed transitioning pending recovery to finalizing_pin_promoted (authorization remains consumed in ledger/vault): {e}"
            )
        })?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn finalize_pending_tx_inner(
        &self,
        tx_ctx: &OtaTxContext<'_>,
        vf: &VaultFloorV2,
        live_key: Option<&[u8; 32]>,
        tx: &PendingRecoveryTx,
        keep_locked_after_commit: bool,
        recovery_reason: Option<String>,
        last_recovery_mode: Option<String>,
        consumed_ids_tail: Vec<String>,
    ) -> Result<VaultFloorV2, String> {
        if let Some(err) = Self::validate_key_against_pending_tx(live_key, vf, tx) {
            return Err(err);
        }
        let mut cur_vf = vf.clone();
        let mut cur_tx = tx.clone();
        let cur_key = live_key.copied();
        let active_path = Self::recovery_ledger_path(&self.updates_dir);
        let staged_path = Self::staged_ledger_path(&self.updates_dir);

        // --- Branch 1: V1ToV2Migration ---
        if cur_tx.tx_kind == PendingTxKind::V1ToV2Migration {
            let migration_backup_fn =
                if cur_tx.migration_origin == Some(MigrationOrigin::UnauthenticatedLegacyV2) {
                    unique_unauth_v2_backup_name
                } else {
                    unique_v1_backup_name
                };
            if cur_tx.target_count > 0 && cur_tx.state != PendingTxState::VaultCommitted {
                let v1_pin = cur_tx.v1_ledger_sha256.ok_or_else(|| {
                    "V1ToV2Migration pending tx missing v1_ledger_sha256.".to_string()
                })?;
                let active_sha = Self::file_sha256_optional(&active_path)?;
                let staged_sha = Self::file_sha256_optional(&staged_path)?;

                let rebuild_v2_from_v1 = |auth_state: AuthState,
                                          key_for_seal: Option<&[u8; 32]>|
                 -> Result<SealedLedgerV2, String> {
                    let origin = cur_tx.migration_origin.unwrap();
                    if origin == MigrationOrigin::UnauthenticatedLegacyV2 {
                        let raw = read_bounded_bytes(&active_path, MAX_RECOVERY_LEDGER_BYTES)
                            .map_err(|e| {
                                format!(
                                    "Failed reading unauthenticated v2 ledger during migration finalization: {e}"
                                )
                            })?;
                        let verified = verify_recovery_ledger_v2_bytes(
                            &raw,
                            None,
                            None,
                            Some(&v1_pin),
                            cur_tx.target_ledger_payload_sha256.as_ref(),
                            true,
                            Some(cur_tx.target_count),
                            cur_tx.target_count,
                            None,
                        )?;
                        if verified.auth_state != AuthState::LegacyUnauthenticated {
                            return Err(
                                "Active ledger is not LegacyUnauthenticated during v2 migration finalization."
                                    .to_string(),
                            );
                        }
                        return seal_recovery_ledger_v2(&verified.ledger, auth_state, key_for_seal);
                    }
                    let auth_mode = match (origin, key_for_seal) {
                        (MigrationOrigin::HmacV1, Some(k)) => LedgerAuthMode::RequireHmac(k),
                        (MigrationOrigin::VaultPinnedV1, _) => LedgerAuthMode::RequireVaultPin,
                        (MigrationOrigin::UnauthenticatedLegacyV1, _) => {
                            LedgerAuthMode::UnauthenticatedLocal
                        }
                        (MigrationOrigin::HmacV1, None) => {
                            return Err(
                                "Cannot finalize HmacV1 migration without original vault key."
                                    .to_string(),
                            );
                        }
                        (MigrationOrigin::UnauthenticatedLegacyV2, _) => unreachable!(),
                    };
                    let v1_pin_hex = hex::encode(v1_pin);
                    let (v1, actual_sha) = Self::load_and_verify_recovery_ledger_v1(
                        &self.updates_dir,
                        auth_mode,
                        Some(&v1_pin_hex),
                        cur_tx.target_count,
                    )?
                    .ok_or_else(|| {
                        "V1 ledger missing during migration finalization.".to_string()
                    })?;
                    if !constant_time_eq(&actual_sha, &v1_pin) {
                        return Err(
                            "V1 ledger SHA-256 mismatch during migration finalization.".into()
                        );
                    }
                    let (entry_auth, entry_kid_bytes) = match origin {
                        MigrationOrigin::HmacV1 => (AuthState::HmacBound, cur_tx.target_key_id),
                        MigrationOrigin::VaultPinnedV1 => (AuthState::VaultPinned, None),
                        MigrationOrigin::UnauthenticatedLegacyV1 => {
                            (AuthState::LegacyUnauthenticated, None)
                        }
                        MigrationOrigin::UnauthenticatedLegacyV2 => unreachable!(),
                    };
                    let v2 = convert_v1_ledger_to_v2(
                        &v1,
                        v1_pin,
                        cur_tx.target_gen,
                        origin,
                        entry_auth,
                        entry_kid_bytes.as_ref(),
                    )?;
                    seal_recovery_ledger_v2(&v2, auth_state, key_for_seal)
                };

                // Helper for missing-key deadlock recovery during HmacV1 migration: preserves
                // exact VaultPinned provenance on v1 entries and seals the v2 envelope honestly
                // as KeylessVaultPinned (never pretending the vanished key is still present).
                let rebuild_hmac_v1_as_keyless_vault_pinned =
                    |v1_pin_bytes: [u8; 32]| -> Result<SealedLedgerV2, String> {
                        let v1_pin_hex = hex::encode(v1_pin_bytes);
                        let (v1, actual_sha) = Self::load_and_verify_recovery_ledger_v1(
                            &self.updates_dir,
                            LedgerAuthMode::RequireVaultPin,
                            Some(&v1_pin_hex),
                            cur_tx.target_count,
                        )?
                        .ok_or_else(|| {
                            "V1 ledger missing during keyless migration finalization.".to_string()
                        })?;
                        if !constant_time_eq(&actual_sha, &v1_pin_bytes) {
                            return Err(
                                "V1 ledger SHA-256 mismatch during keyless migration finalization."
                                    .into(),
                            );
                        }
                        let v2 = convert_v1_ledger_to_v2(
                            &v1,
                            v1_pin_bytes,
                            cur_tx.target_gen,
                            MigrationOrigin::VaultPinnedV1,
                            AuthState::VaultPinned,
                            None,
                        )?;
                        seal_recovery_ledger_v2(&v2, AuthState::KeylessVaultPinned, None)
                    };

                if matches!(
                    cur_tx.state,
                    PendingTxState::Prepared | PendingTxState::KeyStored
                ) {
                    if active_sha.as_ref() != Some(&v1_pin) {
                        return Err(
                            "Active v1 recovery ledger does not match migration v1_ledger_sha256."
                                .to_string(),
                        );
                    }
                    let (sealed, seal_auth, next_stage_state) = match cur_tx.target_auth_state {
                        AuthState::HmacBound if cur_key.is_some() => (
                            rebuild_v2_from_v1(AuthState::HmacBound, cur_key.as_ref())?,
                            AuthState::HmacBound,
                            PendingTxState::LedgerStaged,
                        ),
                        AuthState::HmacBound
                            if matches!(
                                cur_tx.migration_origin,
                                Some(MigrationOrigin::UnauthenticatedLegacyV1)
                                    | Some(MigrationOrigin::UnauthenticatedLegacyV2)
                                    | Some(MigrationOrigin::VaultPinnedV1)
                            ) =>
                        {
                            (
                                rebuild_v2_from_v1(AuthState::KeylessVaultPinned, None)?,
                                AuthState::KeylessVaultPinned,
                                PendingTxState::FinalizingPinPromoted,
                            )
                        }
                        AuthState::HmacBound
                            if cur_tx.migration_origin == Some(MigrationOrigin::HmacV1) =>
                        {
                            // Deadlock fix: K0 disappeared after HmacV1 migration latched Prepared.
                            (
                                rebuild_hmac_v1_as_keyless_vault_pinned(v1_pin)?,
                                AuthState::KeylessVaultPinned,
                                PendingTxState::FinalizingPinPromoted,
                            )
                        }
                        AuthState::KeylessVaultPinned => (
                            rebuild_v2_from_v1(AuthState::KeylessVaultPinned, None)?,
                            AuthState::KeylessVaultPinned,
                            PendingTxState::LedgerStaged,
                        ),
                        _ => {
                            return Err(
                                "Missing vault key for hmac_bound v1-to-v2 migration.".to_string()
                            );
                        }
                    };
                    if seal_auth == AuthState::HmacBound {
                        if let Some(ref exp_pl) = cur_tx.target_ledger_payload_sha256 {
                            if !constant_time_eq(&sealed.payload_sha256, exp_pl) {
                                return Err(
                                    "Reconstructed migrated v2 ledger payload digest mismatch."
                                        .into(),
                                );
                            }
                        }
                    } else if cur_vf.key_state == VaultKeyState::Bound {
                        cur_vf.key_state = VaultKeyState::MissingConfirmed;
                    }
                    self.stage_ledger_file_tx(tx_ctx, &sealed.env_bytes)?;
                    cur_tx.state = next_stage_state;
                    cur_tx.target_auth_state = seal_auth;
                    if seal_auth == AuthState::KeylessVaultPinned {
                        cur_tx.target_key_id = None;
                    }
                    cur_tx.target_ledger_env_sha256 = Some(sealed.env_sha256);
                    cur_tx.target_ledger_payload_sha256 = Some(sealed.payload_sha256);
                    cur_vf.pending_tx = Some(cur_tx.clone());
                    self.write_vault_floor_tx(tx_ctx, &cur_vf)?;
                    Self::quarantine_file_copy(
                        &self.updates_dir,
                        RECOVERY_LEDGER_NAME,
                        migration_backup_fn,
                    )?;
                    self.promote_staged_ledger_file_tx(tx_ctx)?;
                    cur_tx.state = PendingTxState::LedgerPromoted;
                    cur_vf.pending_tx = Some(cur_tx.clone());
                    self.write_vault_floor_tx(tx_ctx, &cur_vf)?;
                } else if matches!(
                    cur_tx.state,
                    PendingTxState::LedgerStaged | PendingTxState::FinalizingPinPromoted
                ) {
                    let target_env = cur_tx.target_ledger_env_sha256.ok_or_else(|| {
                        "Migration LedgerStaged missing target_ledger_env_sha256.".to_string()
                    })?;
                    if active_sha.as_ref() == Some(&target_env) {
                        // Situation B: rename already occurred before crash!
                        let raw = read_bounded_bytes(&active_path, MAX_RECOVERY_LEDGER_BYTES)
                            .map_err(|e| format!("Failed reading promoted migrated ledger: {e}"))?;
                        if cur_tx.target_auth_state == AuthState::HmacBound && cur_key.is_none() {
                            let target_pl =
                                cur_tx.target_ledger_payload_sha256.ok_or_else(|| {
                                    "Migration LedgerStaged missing target_ledger_payload_sha256."
                                        .to_string()
                                })?;
                            if !constant_time_eq(&sha256_bytes(&raw), &target_env) {
                                return Err(
                                    "Promoted migrated ledger envelope digest mismatch.".into()
                                );
                            }
                            let env: crate::updates::recovery_protocol::AuthenticatedRecoveryLedgerV2 =
                                serde_json::from_slice(&raw)
                                    .map_err(|e| format!("Promoted migrated ledger malformed: {e}"))?;
                            let payload_bytes = decode_canonical_b64_std(&env.payload_b64)?;
                            if !constant_time_eq(&sha256_bytes(&payload_bytes), &target_pl) {
                                return Err(
                                    "Promoted migrated ledger payload digest mismatch.".into()
                                );
                            }
                            let mut v2: RecoveryLedgerV2 = serde_json::from_slice(&payload_bytes)
                                .map_err(|e| {
                                format!("Promoted migrated ledger payload malformed: {e}")
                            })?;
                            if cur_tx.migration_origin == Some(MigrationOrigin::HmacV1) {
                                for e in &mut v2.entries {
                                    if e.auth_state == AuthState::HmacBound {
                                        e.auth_state = AuthState::VaultPinned;
                                        e.target_key_id = None;
                                    }
                                }
                                if let Some(ref mut mig) = v2.migration {
                                    mig.origin = MigrationOrigin::VaultPinnedV1;
                                }
                            }
                            crate::updates::recovery_protocol::validate_recovery_ledger_v2(
                                &v2,
                                Some(cur_tx.target_count),
                                cur_tx.target_count,
                                None,
                            )?;
                            let sealed_keyless =
                                seal_recovery_ledger_v2(&v2, AuthState::KeylessVaultPinned, None)?;
                            self.stage_ledger_file_tx(tx_ctx, &sealed_keyless.env_bytes)?;
                            // Latch MissingConfirmed while preserving E_hmac/P_hmac until promote completes!
                            if cur_vf.key_state == VaultKeyState::Bound {
                                cur_vf.key_state = VaultKeyState::MissingConfirmed;
                                cur_vf.pending_tx = Some(cur_tx.clone());
                                self.write_vault_floor_tx(tx_ctx, &cur_vf)?;
                            }
                            self.promote_staged_ledger_file_tx(tx_ctx)?;
                            cur_tx.state = PendingTxState::LedgerPromoted;
                            cur_tx.target_auth_state = AuthState::KeylessVaultPinned;
                            cur_tx.target_key_id = None;
                            cur_tx.target_ledger_env_sha256 = Some(sealed_keyless.env_sha256);
                            cur_tx.target_ledger_payload_sha256 =
                                Some(sealed_keyless.payload_sha256);
                            cur_vf.pending_tx = Some(cur_tx.clone());
                            self.write_vault_floor_tx(tx_ctx, &cur_vf)?;
                        } else {
                            self.verify_ledger_bytes_matches_tx(&raw, &cur_tx, cur_key.as_ref())?;
                            cur_tx.state = PendingTxState::LedgerPromoted;
                            cur_vf.pending_tx = Some(cur_tx.clone());
                            self.write_vault_floor_tx(tx_ctx, &cur_vf)?;
                        }
                    } else if active_sha.as_ref() == Some(&v1_pin) {
                        // Situation A: rename has not occurred yet!
                        if cur_tx.target_auth_state == AuthState::HmacBound && cur_key.is_none() {
                            let sealed = match cur_tx.migration_origin {
                                Some(MigrationOrigin::UnauthenticatedLegacyV1)
                                | Some(MigrationOrigin::UnauthenticatedLegacyV2)
                                | Some(MigrationOrigin::VaultPinnedV1) => {
                                    rebuild_v2_from_v1(AuthState::KeylessVaultPinned, None)?
                                }
                                Some(MigrationOrigin::HmacV1) => {
                                    rebuild_hmac_v1_as_keyless_vault_pinned(v1_pin)?
                                }
                                _ => {
                                    return Err(
                                        "Missing vault key for hmac_bound v1-to-v2 migration."
                                            .to_string(),
                                    );
                                }
                            };
                            if cur_vf.key_state == VaultKeyState::Bound {
                                cur_vf.key_state = VaultKeyState::MissingConfirmed;
                            }
                            self.stage_ledger_file_tx(tx_ctx, &sealed.env_bytes)?;
                            cur_tx.state = PendingTxState::FinalizingPinPromoted;
                            cur_tx.target_auth_state = AuthState::KeylessVaultPinned;
                            cur_tx.target_key_id = None;
                            cur_tx.target_ledger_env_sha256 = Some(sealed.env_sha256);
                            cur_tx.target_ledger_payload_sha256 = Some(sealed.payload_sha256);
                            cur_vf.pending_tx = Some(cur_tx.clone());
                            self.write_vault_floor_tx(tx_ctx, &cur_vf)?;
                        } else if staged_sha.as_ref() == Some(&target_env) {
                            let raw = read_bounded_bytes(&staged_path, MAX_RECOVERY_LEDGER_BYTES)
                                .map_err(|e| {
                                format!("Failed reading staged migrated ledger: {e}")
                            })?;
                            self.verify_ledger_bytes_matches_tx(&raw, &cur_tx, cur_key.as_ref())?;
                        } else {
                            let sealed = if cur_tx.target_auth_state
                                == AuthState::KeylessVaultPinned
                                && cur_tx.migration_origin == Some(MigrationOrigin::HmacV1)
                            {
                                rebuild_hmac_v1_as_keyless_vault_pinned(v1_pin)?
                            } else {
                                let seal_key = match cur_tx.target_auth_state {
                                    AuthState::HmacBound => cur_key.as_ref(),
                                    AuthState::KeylessVaultPinned => None,
                                    _ => return Err("Invalid migration target_auth_state.".into()),
                                };
                                rebuild_v2_from_v1(cur_tx.target_auth_state, seal_key)?
                            };
                            if !constant_time_eq(&sealed.env_sha256, &target_env) {
                                return Err(
                                    "Rebuilt migrated v2 ledger does not match staged vault digest."
                                        .into(),
                                );
                            }
                            self.stage_ledger_file_tx(tx_ctx, &sealed.env_bytes)?;
                        }
                        Self::quarantine_file_copy(
                            &self.updates_dir,
                            RECOVERY_LEDGER_NAME,
                            migration_backup_fn,
                        )?;
                        self.promote_staged_ledger_file_tx(tx_ctx)?;
                        cur_tx.state = PendingTxState::LedgerPromoted;
                        cur_vf.pending_tx = Some(cur_tx.clone());
                        self.write_vault_floor_tx(tx_ctx, &cur_vf)?;
                    } else if cur_tx.target_auth_state == AuthState::HmacBound && cur_key.is_none()
                    {
                        // Crash occurred strictly after promoting E_keyless and before vault update.
                        let raw = read_bounded_bytes(&active_path, MAX_RECOVERY_LEDGER_BYTES)
                            .map_err(|e| format!("Failed reading promoted migrated ledger: {e}"))?;
                        let (_keyless, keyless_env_sha, keyless_pl_sha) =
                            Self::verify_promoted_keyless_against_hmac_pin(&raw, &cur_tx)?;
                        if cur_vf.key_state == VaultKeyState::Bound {
                            cur_vf.key_state = VaultKeyState::MissingConfirmed;
                        }
                        cur_tx.state = PendingTxState::LedgerPromoted;
                        cur_tx.target_auth_state = AuthState::KeylessVaultPinned;
                        cur_tx.target_key_id = None;
                        cur_tx.target_ledger_env_sha256 = Some(keyless_env_sha);
                        cur_tx.target_ledger_payload_sha256 = Some(keyless_pl_sha);
                        cur_vf.pending_tx = Some(cur_tx.clone());
                        self.write_vault_floor_tx(tx_ctx, &cur_vf)?;
                    } else {
                        return Err(
                            "Active recovery ledger matches neither v1 migration pin nor target v2 pin (fail-closed)."
                                .to_string(),
                        );
                    }
                } else if cur_tx.state == PendingTxState::LedgerPromoted {
                    let raw = read_bounded_bytes(&active_path, MAX_RECOVERY_LEDGER_BYTES)
                        .map_err(|e| format!("Failed reading promoted migrated ledger: {e}"))?;
                    if cur_tx.target_auth_state == AuthState::HmacBound && cur_key.is_none() {
                        // Deadlock fix: vault key vanished after migration reached LedgerPromoted.
                        let target_env = cur_tx.target_ledger_env_sha256.ok_or_else(|| {
                            "Migration LedgerPromoted missing target_ledger_env_sha256.".to_string()
                        })?;
                        let target_pl = cur_tx.target_ledger_payload_sha256.ok_or_else(|| {
                            "Migration LedgerPromoted missing target_ledger_payload_sha256."
                                .to_string()
                        })?;
                        let actual_raw_sha = sha256_bytes(&raw);
                        if constant_time_eq(&actual_raw_sha, &target_env) {
                            let env: crate::updates::recovery_protocol::AuthenticatedRecoveryLedgerV2 =
                                serde_json::from_slice(&raw)
                                    .map_err(|e| format!("Promoted migrated ledger malformed: {e}"))?;
                            let payload_bytes = decode_canonical_b64_std(&env.payload_b64)?;
                            if !constant_time_eq(&sha256_bytes(&payload_bytes), &target_pl) {
                                return Err(
                                    "Promoted migrated ledger payload digest mismatch.".into()
                                );
                            }
                            let mut v2: RecoveryLedgerV2 = serde_json::from_slice(&payload_bytes)
                                .map_err(|e| {
                                format!("Promoted migrated ledger payload malformed: {e}")
                            })?;
                            if cur_tx.migration_origin == Some(MigrationOrigin::HmacV1) {
                                for e in &mut v2.entries {
                                    if e.auth_state == AuthState::HmacBound {
                                        e.auth_state = AuthState::VaultPinned;
                                        e.target_key_id = None;
                                    }
                                }
                                if let Some(ref mut mig) = v2.migration {
                                    mig.origin = MigrationOrigin::VaultPinnedV1;
                                }
                            }
                            crate::updates::recovery_protocol::validate_recovery_ledger_v2(
                                &v2,
                                Some(cur_tx.target_count),
                                cur_tx.target_count,
                                None,
                            )?;
                            let sealed_keyless =
                                seal_recovery_ledger_v2(&v2, AuthState::KeylessVaultPinned, None)?;
                            self.stage_ledger_file_tx(tx_ctx, &sealed_keyless.env_bytes)?;
                            // Latch MissingConfirmed while preserving E_hmac/P_hmac until promote completes!
                            if cur_vf.key_state == VaultKeyState::Bound {
                                cur_vf.key_state = VaultKeyState::MissingConfirmed;
                                cur_vf.pending_tx = Some(cur_tx.clone());
                                self.write_vault_floor_tx(tx_ctx, &cur_vf)?;
                            }
                            self.promote_staged_ledger_file_tx(tx_ctx)?;
                            cur_tx.target_auth_state = AuthState::KeylessVaultPinned;
                            cur_tx.target_key_id = None;
                            cur_tx.target_ledger_env_sha256 = Some(sealed_keyless.env_sha256);
                            cur_tx.target_ledger_payload_sha256 =
                                Some(sealed_keyless.payload_sha256);
                            cur_vf.pending_tx = Some(cur_tx.clone());
                            self.write_vault_floor_tx(tx_ctx, &cur_vf)?;
                        } else {
                            // Crash occurred strictly after promoting E_keyless and before vault update.
                            let (_keyless, keyless_env_sha, keyless_pl_sha) =
                                Self::verify_promoted_keyless_against_hmac_pin(&raw, &cur_tx)?;
                            if cur_vf.key_state == VaultKeyState::Bound {
                                cur_vf.key_state = VaultKeyState::MissingConfirmed;
                            }
                            cur_tx.target_auth_state = AuthState::KeylessVaultPinned;
                            cur_tx.target_key_id = None;
                            cur_tx.target_ledger_env_sha256 = Some(keyless_env_sha);
                            cur_tx.target_ledger_payload_sha256 = Some(keyless_pl_sha);
                            cur_vf.pending_tx = Some(cur_tx.clone());
                            self.write_vault_floor_tx(tx_ctx, &cur_vf)?;
                        }
                    } else {
                        self.verify_ledger_bytes_matches_tx(&raw, &cur_tx, cur_key.as_ref())?;
                    }
                }
            } else if cur_tx.target_count == 0 && cur_tx.state != PendingTxState::VaultCommitted {
                if let Some(v1_pin) = cur_tx.v1_ledger_sha256 {
                    // Empty v1 ledger migration fix: verify, back up, and remove the empty v1 ledger
                    // file so subsequent v2 loads never fail on a leftover v1 file while count == 0.
                    if let Some(active_sha) = Self::file_sha256_optional(&active_path)? {
                        if !constant_time_eq(&active_sha, &v1_pin) {
                            return Err(
                                "Active empty v1 recovery ledger does not match migration v1_ledger_sha256."
                                    .to_string(),
                            );
                        }
                        Self::quarantine_file_copy(
                            &self.updates_dir,
                            RECOVERY_LEDGER_NAME,
                            migration_backup_fn,
                        )?;
                        std::fs::remove_file(&active_path).map_err(|e| {
                            format!("Failed removing migrated empty v1 recovery ledger: {e}")
                        })?;
                        sync_parent_dir(&self.updates_dir)?;
                    }
                }
                if cur_tx.target_auth_state == AuthState::HmacBound && cur_key.is_none() {
                    // Deadlock fix: vault key vanished during zero-entry v1->v2 migration.
                    if cur_vf.key_state == VaultKeyState::Bound {
                        cur_vf.key_state = VaultKeyState::MissingConfirmed;
                    }
                    cur_tx.target_auth_state = AuthState::KeylessVaultPinned;
                    cur_tx.target_key_id = None;
                }
            }
        } else {
            // --- Branch 2: NormalRecovery or RekeyRecovery ---
            // Step A: Prepared or KeyStored
            if cur_tx.state == PendingTxState::Prepared {
                if cur_tx.tx_kind == PendingTxKind::RekeyRecovery {
                    if cur_key.is_some() {
                        // Replacement key K1 WAS stored before crash -> advance to KeyStored!
                        cur_tx.state = PendingTxState::KeyStored;
                        cur_vf.pending_tx = Some(cur_tx.clone());
                        self.write_vault_floor_tx(tx_ctx, &cur_vf).map_err(|e| {
                            format!(
                                "Failed advancing pending recovery to key_stored (authorization remains consumed in ledger/vault): {e}"
                            )
                        })?;
                    } else {
                        // Section 3.4 exact case: K1 was NEVER persisted -> finalize P1 honestly as
                        // keyless vault-pinned ledger without pretending K1 was stored!
                        let (base_ledger, base_env_sha) =
                            self.load_verified_v2_base_ledger(&cur_vf, None)?;
                        let intended = reconstruct_pending_target_ledger(
                            &base_ledger,
                            base_env_sha.as_ref(),
                            &cur_tx,
                            AuthState::HmacBound,
                            cur_tx.target_key_id.as_ref(),
                        )?;
                        let keyless = reconstruct_pending_target_ledger(
                            &base_ledger,
                            base_env_sha.as_ref(),
                            &cur_tx,
                            AuthState::KeylessVaultPinned,
                            None,
                        )?;
                        self.finalize_keyless_from_prepared(
                            tx_ctx,
                            &mut cur_vf,
                            &mut cur_tx,
                            &base_ledger,
                            base_env_sha.as_ref(),
                            &intended,
                            &keyless,
                        )?;
                    }
                } else if let Some(ref k) = cur_key {
                    // NormalRecovery in Prepared state with live original key.
                    let (base_ledger, base_env_sha) =
                        self.load_verified_v2_base_ledger(&cur_vf, Some(k))?;
                    let target_ledger = reconstruct_pending_target_ledger(
                        &base_ledger,
                        base_env_sha.as_ref(),
                        &cur_tx,
                        AuthState::HmacBound,
                        cur_tx.target_key_id.as_ref(),
                    )?;
                    let sealed =
                        seal_recovery_ledger_v2(&target_ledger, AuthState::HmacBound, Some(k))?;
                    let exp_pl = cur_tx.target_ledger_payload_sha256.ok_or_else(|| {
                        "Pending normal recovery missing target_ledger_payload_sha256.".to_string()
                    })?;
                    if !constant_time_eq(&sealed.payload_sha256, &exp_pl) {
                        return Err(
                            "Reconstructed pending normal recovery payload digest mismatch.".into(),
                        );
                    }
                    self.stage_ledger_file_tx(tx_ctx, &sealed.env_bytes)?;
                    cur_tx.state = PendingTxState::LedgerStaged;
                    cur_tx.target_ledger_env_sha256 = Some(sealed.env_sha256);
                    cur_vf.pending_tx = Some(cur_tx.clone());
                    self.write_vault_floor_tx(tx_ctx, &cur_vf).map_err(|e| {
                        format!(
                            "Failed committing ledger_staged to OS vault (authorization remains consumed in ledger): {e}"
                        )
                    })?;
                } else {
                    // Deadlock fix: K0 disappeared after NormalRecovery persisted Prepared.
                    // Authenticate base ledger strictly via OS-vault pins, latch MissingConfirmed
                    // (preserving prev_key_id = K0 so K0 reappearance is rejected), and finalize
                    // P1 honestly as KeylessVaultPinned so a subsequent fresh P2 can re-key.
                    let (base_ledger, base_env_sha) =
                        self.load_verified_v2_base_ledger_pinned(&cur_vf)?;
                    let intended = reconstruct_pending_target_ledger(
                        &base_ledger,
                        base_env_sha.as_ref(),
                        &cur_tx,
                        AuthState::HmacBound,
                        cur_tx.target_key_id.as_ref(),
                    )?;
                    let keyless = reconstruct_pending_target_ledger(
                        &base_ledger,
                        base_env_sha.as_ref(),
                        &cur_tx,
                        AuthState::KeylessVaultPinned,
                        None,
                    )?;
                    cur_vf.key_state = VaultKeyState::MissingConfirmed;
                    cur_tx.tx_kind = PendingTxKind::RekeyRecovery;
                    self.finalize_keyless_from_prepared(
                        tx_ctx,
                        &mut cur_vf,
                        &mut cur_tx,
                        &base_ledger,
                        base_env_sha.as_ref(),
                        &intended,
                        &keyless,
                    )?;
                }
            }

            if cur_tx.state == PendingTxState::KeyStored {
                if let Some(ref k) = cur_key {
                    let (base_ledger, base_env_sha) =
                        self.load_verified_v2_base_ledger(&cur_vf, None)?;
                    let target_ledger = reconstruct_pending_target_ledger(
                        &base_ledger,
                        base_env_sha.as_ref(),
                        &cur_tx,
                        AuthState::HmacBound,
                        cur_tx.target_key_id.as_ref(),
                    )?;
                    let sealed =
                        seal_recovery_ledger_v2(&target_ledger, AuthState::HmacBound, Some(k))?;
                    let exp_pl = cur_tx.target_ledger_payload_sha256.unwrap();
                    if !constant_time_eq(&sealed.payload_sha256, &exp_pl) {
                        return Err(
                            "Reconstructed key_stored recovery ledger payload digest mismatch."
                                .into(),
                        );
                    }
                    self.stage_ledger_file_tx(tx_ctx, &sealed.env_bytes)?;
                    cur_tx.state = PendingTxState::LedgerStaged;
                    cur_tx.target_ledger_env_sha256 = Some(sealed.env_sha256);
                    cur_vf.pending_tx = Some(cur_tx.clone());
                    self.write_vault_floor_tx(tx_ctx, &cur_vf).map_err(|e| {
                        format!(
                            "Failed committing ledger_staged to OS vault (authorization remains consumed in ledger): {e}"
                        )
                    })?;
                } else {
                    // Key vanished after KeyStored while active ledger is still L_prev!
                    let (base_ledger, base_env_sha) =
                        self.load_verified_v2_base_ledger(&cur_vf, None)?;
                    let intended = reconstruct_pending_target_ledger(
                        &base_ledger,
                        base_env_sha.as_ref(),
                        &cur_tx,
                        AuthState::HmacBound,
                        cur_tx.target_key_id.as_ref(),
                    )?;
                    let keyless = reconstruct_pending_target_ledger(
                        &base_ledger,
                        base_env_sha.as_ref(),
                        &cur_tx,
                        AuthState::KeylessVaultPinned,
                        None,
                    )?;
                    self.finalize_keyless_from_prepared(
                        tx_ctx,
                        &mut cur_vf,
                        &mut cur_tx,
                        &base_ledger,
                        base_env_sha.as_ref(),
                        &intended,
                        &keyless,
                    )?;
                }
            }

            // Step B: Explicitly distinguish Situation A (staged, not renamed) vs Situation B
            // (renamed, vault not yet advanced) using exact SHA-256 digests!
            if matches!(
                cur_tx.state,
                PendingTxState::LedgerStaged | PendingTxState::FinalizingPinPromoted
            ) {
                let target_env = cur_tx.target_ledger_env_sha256.ok_or_else(|| {
                    "Pending staged recovery missing target_ledger_env_sha256.".to_string()
                })?;
                let target_pl = cur_tx.target_ledger_payload_sha256.ok_or_else(|| {
                    "Pending staged recovery missing target_ledger_payload_sha256.".to_string()
                })?;
                let active_sha = Self::file_sha256_optional(&active_path)?;
                let staged_sha = Self::file_sha256_optional(&staged_path)?;

                // If K1 vanished during LedgerStaged (HmacBound), transition cleanly via keyless pin!
                if cur_tx.state == PendingTxState::LedgerStaged
                    && cur_tx.target_auth_state == AuthState::HmacBound
                    && cur_key.is_none()
                {
                    if active_sha.as_ref() == Some(&target_env) {
                        // Situation B with vanished K0/K1: verify raw promoted envelope against vault pins,
                        // rebuild keyless from its verified prefix + entry, re-stage via FinalizingPinPromoted!
                        let raw = read_bounded_bytes(&active_path, MAX_RECOVERY_LEDGER_BYTES)
                            .map_err(|e| format!("Failed reading promoted ledger: {e}"))?;
                        let actual_env = sha256_bytes(&raw);
                        if !constant_time_eq(&actual_env, &target_env) {
                            return Err("Promoted recovery ledger envelope digest mismatch.".into());
                        }
                        let env: crate::updates::recovery_protocol::AuthenticatedRecoveryLedgerV2 =
                            serde_json::from_slice(&raw)
                                .map_err(|e| format!("Promoted ledger envelope malformed: {e}"))?;
                        let payload_bytes = decode_canonical_b64_std(&env.payload_b64)?;
                        if !constant_time_eq(&sha256_bytes(&payload_bytes), &target_pl) {
                            return Err("Promoted recovery ledger payload digest mismatch.".into());
                        }
                        let intended: RecoveryLedgerV2 = serde_json::from_slice(&payload_bytes)
                            .map_err(|e| format!("Promoted ledger payload malformed: {e}"))?;
                        crate::updates::recovery_protocol::validate_recovery_ledger_v2(
                            &intended,
                            Some(cur_tx.target_count),
                            cur_tx.target_count,
                            Some(cur_tx.target_gen),
                        )?;
                        let mut keyless = intended;
                        let last = keyless.entries.last_mut().ok_or_else(|| {
                            "Promoted recovery ledger unexpectedly empty.".to_string()
                        })?;
                        last.auth_state = AuthState::KeylessVaultPinned;
                        last.target_key_id = None;
                        crate::updates::recovery_protocol::validate_recovery_ledger_v2(
                            &keyless,
                            Some(cur_tx.target_count),
                            cur_tx.target_count,
                            Some(cur_tx.target_gen),
                        )?;
                        let sealed_keyless =
                            seal_recovery_ledger_v2(&keyless, AuthState::KeylessVaultPinned, None)?;
                        self.stage_ledger_file_tx(tx_ctx, &sealed_keyless.env_bytes)?;
                        // Latch MissingConfirmed while preserving E_hmac/P_hmac until promote completes!
                        if cur_vf.key_state == VaultKeyState::Bound {
                            cur_vf.key_state = VaultKeyState::MissingConfirmed;
                            cur_vf.pending_tx = Some(cur_tx.clone());
                            self.write_vault_floor_tx(tx_ctx, &cur_vf)?;
                        }
                        self.promote_staged_ledger_file_tx(tx_ctx)?;
                        cur_tx.tx_kind = PendingTxKind::RekeyRecovery;
                        cur_tx.state = PendingTxState::LedgerPromoted;
                        cur_tx.target_auth_state = AuthState::KeylessVaultPinned;
                        cur_tx.target_key_id = None;
                        cur_tx.target_ledger_env_sha256 = Some(sealed_keyless.env_sha256);
                        cur_tx.target_ledger_payload_sha256 = Some(sealed_keyless.payload_sha256);
                        cur_vf.pending_tx = Some(cur_tx.clone());
                        self.write_vault_floor_tx(tx_ctx, &cur_vf)?;
                    } else if active_sha == cur_vf.committed_ledger_env_sha256 {
                        let (base_ledger, base_env_sha) =
                            self.load_verified_v2_base_ledger_pinned(&cur_vf)?;
                        let intended = reconstruct_pending_target_ledger(
                            &base_ledger,
                            base_env_sha.as_ref(),
                            &cur_tx,
                            AuthState::HmacBound,
                            cur_tx.target_key_id.as_ref(),
                        )?;
                        let keyless = reconstruct_pending_target_ledger(
                            &base_ledger,
                            base_env_sha.as_ref(),
                            &cur_tx,
                            AuthState::KeylessVaultPinned,
                            None,
                        )?;
                        if cur_vf.key_state == VaultKeyState::Bound {
                            cur_vf.key_state = VaultKeyState::MissingConfirmed;
                        }
                        cur_tx.tx_kind = PendingTxKind::RekeyRecovery;
                        self.finalize_keyless_from_prepared(
                            tx_ctx,
                            &mut cur_vf,
                            &mut cur_tx,
                            &base_ledger,
                            base_env_sha.as_ref(),
                            &intended,
                            &keyless,
                        )?;
                        self.promote_staged_ledger_file_tx(tx_ctx)?;
                        cur_tx.state = PendingTxState::LedgerPromoted;
                        cur_vf.pending_tx = Some(cur_tx.clone());
                        self.write_vault_floor_tx(tx_ctx, &cur_vf)?;
                    } else if cur_tx.state == PendingTxState::LedgerStaged {
                        // Crash occurred strictly after promoting E_keyless and before vault update.
                        let raw = read_bounded_bytes(&active_path, MAX_RECOVERY_LEDGER_BYTES)
                            .map_err(|e| format!("Failed reading promoted keyless ledger: {e}"))?;
                        let (_keyless, keyless_env_sha, keyless_pl_sha) =
                            Self::verify_promoted_keyless_against_hmac_pin(&raw, &cur_tx)?;
                        if cur_vf.key_state == VaultKeyState::Bound {
                            cur_vf.key_state = VaultKeyState::MissingConfirmed;
                        }
                        cur_tx.tx_kind = PendingTxKind::RekeyRecovery;
                        cur_tx.state = PendingTxState::LedgerPromoted;
                        cur_tx.target_auth_state = AuthState::KeylessVaultPinned;
                        cur_tx.target_key_id = None;
                        cur_tx.target_ledger_env_sha256 = Some(keyless_env_sha);
                        cur_tx.target_ledger_payload_sha256 = Some(keyless_pl_sha);
                        cur_vf.pending_tx = Some(cur_tx.clone());
                        self.write_vault_floor_tx(tx_ctx, &cur_vf)?;
                    } else {
                        return Err(
                            "Active recovery ledger matches neither committed nor staged vault pins (fail-closed)."
                                .to_string(),
                        );
                    }
                } else if active_sha.as_ref() == Some(&target_env) {
                    // Situation B: staged ledger WAS promoted to active before crash!
                    let raw = read_bounded_bytes(&active_path, MAX_RECOVERY_LEDGER_BYTES)
                        .map_err(|e| format!("Failed reading promoted recovery ledger: {e}"))?;
                    self.verify_ledger_bytes_matches_tx(&raw, &cur_tx, cur_key.as_ref())?;
                    cur_tx.state = PendingTxState::LedgerPromoted;
                    cur_vf.pending_tx = Some(cur_tx.clone());
                    self.write_vault_floor_tx(tx_ctx, &cur_vf).map_err(|e| {
                        format!(
                            "Failed advancing recovery to ledger_promoted (authorization remains consumed in ledger): {e}"
                        )
                    })?;
                } else if active_sha == cur_vf.committed_ledger_env_sha256 {
                    // Situation A: active ledger is still authoritative L_prev; rename has NOT occurred!
                    if staged_sha.as_ref() == Some(&target_env) {
                        let raw = read_bounded_bytes(&staged_path, MAX_RECOVERY_LEDGER_BYTES)
                            .map_err(|e| format!("Failed reading staged recovery ledger: {e}"))?;
                        self.verify_ledger_bytes_matches_tx(&raw, &cur_tx, cur_key.as_ref())?;
                    } else {
                        // `.staged` vanished/corrupted while active is still valid L_prev: reconstruct
                        // deterministically and verify exact vault digests before staging & promoting!
                        let base_key_for_load = match cur_vf.key_state {
                            VaultKeyState::Bound => cur_key.as_ref(),
                            _ => None,
                        };
                        let (base_ledger, base_env_sha) =
                            self.load_verified_v2_base_ledger(&cur_vf, base_key_for_load)?;
                        let rebuilt = reconstruct_pending_target_ledger(
                            &base_ledger,
                            base_env_sha.as_ref(),
                            &cur_tx,
                            cur_tx.target_auth_state,
                            cur_tx.target_key_id.as_ref(),
                        )?;
                        let seal_key = match cur_tx.target_auth_state {
                            AuthState::HmacBound => cur_key.as_ref(),
                            AuthState::KeylessVaultPinned => None,
                            _ => return Err("Invalid pending tx target_auth_state.".into()),
                        };
                        let sealed =
                            seal_recovery_ledger_v2(&rebuilt, cur_tx.target_auth_state, seal_key)?;
                        if !constant_time_eq(&sealed.payload_sha256, &target_pl)
                            || !constant_time_eq(&sealed.env_sha256, &target_env)
                        {
                            return Err(
                                "Reconstructed staged recovery ledger does not match OS vault digests (fail-closed)."
                                    .to_string(),
                            );
                        }
                        self.stage_ledger_file_tx(tx_ctx, &sealed.env_bytes)?;
                    }
                    self.promote_staged_ledger_file_tx(tx_ctx)?;
                    cur_tx.state = PendingTxState::LedgerPromoted;
                    cur_vf.pending_tx = Some(cur_tx.clone());
                    self.write_vault_floor_tx(tx_ctx, &cur_vf).map_err(|e| {
                        format!(
                            "Failed advancing recovery to ledger_promoted (authorization remains consumed in ledger): {e}"
                        )
                    })?;
                } else {
                    return Err(
                        "Active recovery ledger matches neither committed nor staged OS vault digests (tampered or ambiguous state; staged file preserved)."
                            .to_string(),
                    );
                }
            }

            // Step C: LedgerPromoted
            if cur_tx.state == PendingTxState::LedgerPromoted {
                let raw = read_bounded_bytes(&active_path, MAX_RECOVERY_LEDGER_BYTES)
                    .map_err(|e| format!("Failed reading promoted recovery ledger: {e}"))?;
                if cur_tx.target_auth_state == AuthState::HmacBound && cur_key.is_none() {
                    // Deadlock fix: vault key vanished after NormalRecovery/RekeyRecovery reached
                    // LedgerPromoted. Authenticate raw bytes strictly against OS-vault env + payload
                    // pins, rewrite final entry as KeylessVaultPinned, stage, promote, then commit.
                    let target_env = cur_tx.target_ledger_env_sha256.ok_or_else(|| {
                        "Pending promoted recovery missing target_ledger_env_sha256.".to_string()
                    })?;
                    let target_pl = cur_tx.target_ledger_payload_sha256.ok_or_else(|| {
                        "Pending promoted recovery missing target_ledger_payload_sha256."
                            .to_string()
                    })?;
                    let actual_raw_sha = sha256_bytes(&raw);
                    if constant_time_eq(&actual_raw_sha, &target_env) {
                        let env: crate::updates::recovery_protocol::AuthenticatedRecoveryLedgerV2 =
                            serde_json::from_slice(&raw)
                                .map_err(|e| format!("Promoted recovery ledger malformed: {e}"))?;
                        let payload_bytes = decode_canonical_b64_std(&env.payload_b64)?;
                        if !constant_time_eq(&sha256_bytes(&payload_bytes), &target_pl) {
                            return Err("Promoted recovery ledger payload digest mismatch.".into());
                        }
                        let intended: RecoveryLedgerV2 = serde_json::from_slice(&payload_bytes)
                            .map_err(|e| {
                                format!("Promoted recovery ledger payload malformed: {e}")
                            })?;
                        crate::updates::recovery_protocol::validate_recovery_ledger_v2(
                            &intended,
                            Some(cur_tx.target_count),
                            cur_tx.target_count,
                            Some(cur_tx.target_gen),
                        )?;
                        let mut keyless = intended;
                        let last = keyless.entries.last_mut().ok_or_else(|| {
                            "Promoted recovery ledger unexpectedly empty.".to_string()
                        })?;
                        last.auth_state = AuthState::KeylessVaultPinned;
                        last.target_key_id = None;
                        crate::updates::recovery_protocol::validate_recovery_ledger_v2(
                            &keyless,
                            Some(cur_tx.target_count),
                            cur_tx.target_count,
                            Some(cur_tx.target_gen),
                        )?;
                        let sealed_keyless =
                            seal_recovery_ledger_v2(&keyless, AuthState::KeylessVaultPinned, None)?;
                        self.stage_ledger_file_tx(tx_ctx, &sealed_keyless.env_bytes)?;
                        // Latch MissingConfirmed while preserving E_hmac/P_hmac until promote completes!
                        if cur_vf.key_state == VaultKeyState::Bound {
                            cur_vf.key_state = VaultKeyState::MissingConfirmed;
                            cur_vf.pending_tx = Some(cur_tx.clone());
                            self.write_vault_floor_tx(tx_ctx, &cur_vf)?;
                        }
                        self.promote_staged_ledger_file_tx(tx_ctx)?;
                        cur_tx.tx_kind = PendingTxKind::RekeyRecovery;
                        cur_tx.target_auth_state = AuthState::KeylessVaultPinned;
                        cur_tx.target_key_id = None;
                        cur_tx.target_ledger_env_sha256 = Some(sealed_keyless.env_sha256);
                        cur_tx.target_ledger_payload_sha256 = Some(sealed_keyless.payload_sha256);
                        cur_vf.pending_tx = Some(cur_tx.clone());
                        self.write_vault_floor_tx(tx_ctx, &cur_vf)?;
                    } else {
                        // Crash occurred strictly after promoting E_keyless and before vault update.
                        let (_keyless, keyless_env_sha, keyless_pl_sha) =
                            Self::verify_promoted_keyless_against_hmac_pin(&raw, &cur_tx)?;
                        if cur_vf.key_state == VaultKeyState::Bound {
                            cur_vf.key_state = VaultKeyState::MissingConfirmed;
                        }
                        cur_tx.tx_kind = PendingTxKind::RekeyRecovery;
                        cur_tx.target_auth_state = AuthState::KeylessVaultPinned;
                        cur_tx.target_key_id = None;
                        cur_tx.target_ledger_env_sha256 = Some(keyless_env_sha);
                        cur_tx.target_ledger_payload_sha256 = Some(keyless_pl_sha);
                        cur_vf.pending_tx = Some(cur_tx.clone());
                        self.write_vault_floor_tx(tx_ctx, &cur_vf)?;
                    }
                } else {
                    self.verify_ledger_bytes_matches_tx(&raw, &cur_tx, cur_key.as_ref())?;
                }
            }
        }

        // Step D: Atomically advance OS vault to VaultCommitted (if not already there).
        if cur_tx.state != PendingTxState::VaultCommitted {
            let next_channels =
                apply_channel_delta(&cur_vf.committed_channels, &cur_tx.delta, cur_tx.channel)?;
            let (next_key_state, next_key_id) = match cur_tx.target_auth_state {
                AuthState::HmacBound => (VaultKeyState::Bound, cur_tx.target_key_id),
                AuthState::KeylessVaultPinned => (VaultKeyState::KeylessVaultPinned, None),
                _ => {
                    return Err("Invalid target_auth_state when committing vault floor.".into());
                }
            };
            cur_vf.key_state = next_key_state;
            cur_vf.committed_recovery_generation = cur_tx.target_gen;
            cur_vf.committed_consumed_recovery_count = cur_tx.target_count;
            cur_vf.committed_updated_at_ms = cur_tx.started_at_ms;
            cur_vf.committed_channels = next_channels;
            cur_vf.committed_ledger_env_sha256 = cur_tx.target_ledger_env_sha256;
            cur_vf.committed_ledger_payload_sha256 = cur_tx.target_ledger_payload_sha256;
            cur_vf.committed_key_id = next_key_id;
            // Compute deterministic replay anchor digest BEFORE committing VaultCommitted.
            let det_anchor = build_deterministic_anchor_from_vault_floor(
                &cur_vf,
                next_key_id,
                Vec::new(),
                cur_tx.started_at_ms,
            );
            let anchor_auth = if next_key_state == VaultKeyState::Bound {
                AuthState::HmacBound
            } else {
                AuthState::KeylessVaultPinned
            };
            let seal_key = if anchor_auth == AuthState::HmacBound {
                cur_key.as_ref()
            } else {
                None
            };
            let sealed_anchor = seal_replay_anchor_v2(&det_anchor, anchor_auth, seal_key)?;
            cur_vf.committed_anchor_env_sha256 = Some(sealed_anchor.env_sha256);
            cur_tx.state = PendingTxState::VaultCommitted;
            cur_vf.pending_tx = Some(cur_tx.clone());
            self.write_vault_floor_tx(tx_ctx, &cur_vf).map_err(|e| {
                format!(
                    "Failed committing recovery floor to OS vault (authorization remains consumed in ledger; state stays locked fail-closed): {e}"
                )
            })?;
        }

        // Step E: VaultCommitted -> verify active ledger, remove leftover `.staged` ONLY after
        // active matches committed digest, quarantine old anchor (propagating errors!), sync v2
        // `.replay_anchor.json`, `.initialized`, `state.json`, then clear `pending_tx = None`.
        if cur_vf.key_state == VaultKeyState::Bound && cur_key.is_none() {
            // Deadlock fix: vault key vanished after VaultCommitted and before clearing pending_tx.
            // Authenticate active ledger strictly against OS-vault envelope + payload pins, latch
            // MissingConfirmed (preserving committed_key_id = K0 so K0 reappearance is rejected),
            // clear pending_tx, keep state locked, and allow the caller's fresh P2 to re-key.
            if cur_vf.committed_consumed_recovery_count > 0 {
                let _ = self.load_verified_v2_base_ledger_pinned(&cur_vf)?;
            }
            if staged_path.exists() {
                if let Err(e) = std::fs::remove_file(&staged_path) {
                    if e.kind() != std::io::ErrorKind::NotFound {
                        return Err(format!(
                            "Failed removing leftover staged recovery ledger: {e}"
                        ));
                    }
                }
                sync_parent_dir(&self.updates_dir)?;
            }
            let mut next_state = self.read_state_for_sync(&cur_vf);
            next_state.state_corrupted = true;
            next_state.recovery_required = true;
            next_state.anchor_authenticated = true;
            if let Some(reason) = recovery_reason {
                next_state.recovery_reason = Some(reason);
            }
            let state_bytes = serde_json::to_vec_pretty(&next_state)
                .map_err(|e| format!("Failed serializing locked update state: {e}"))?;
            Self::atomic_write_file(&self.updates_dir, STATE_FILE_NAME, &state_bytes)?;
            cur_vf.key_state = VaultKeyState::MissingConfirmed;
            cur_vf.pending_tx = None;
            self.write_vault_floor_tx(tx_ctx, &cur_vf)?;
            return Ok(cur_vf);
        }
        if cur_vf.committed_consumed_recovery_count > 0 {
            let raw = read_bounded_bytes(&active_path, MAX_RECOVERY_LEDGER_BYTES).map_err(|e| {
                format!("Failed reading committed recovery ledger during sync: {e}")
            })?;
            self.verify_ledger_bytes_matches_tx(&raw, &cur_tx, cur_key.as_ref())?;
        }
        // Safe to delete leftover `.staged` only now that active matches committed vault pin!
        if staged_path.exists() {
            if let Err(e) = std::fs::remove_file(&staged_path) {
                if e.kind() != std::io::ErrorKind::NotFound {
                    return Err(format!(
                        "Failed removing leftover staged recovery ledger: {e}"
                    ));
                }
            }
            sync_parent_dir(&self.updates_dir)?;
        }

        let anchor_auth = if cur_vf.key_state == VaultKeyState::Bound {
            AuthState::HmacBound
        } else {
            AuthState::KeylessVaultPinned
        };
        let seal_key = if anchor_auth == AuthState::HmacBound {
            cur_key.as_ref()
        } else {
            None
        };
        let det_anchor = build_deterministic_anchor_from_vault_floor(
            &cur_vf,
            cur_vf.committed_key_id,
            Vec::new(),
            cur_vf.committed_updated_at_ms,
        );
        let sealed_anchor = seal_replay_anchor_v2(&det_anchor, anchor_auth, seal_key)?;
        if let Some(ref exp_a) = cur_vf.committed_anchor_env_sha256 {
            if !constant_time_eq(&sealed_anchor.env_sha256, exp_a) {
                return Err(
                    "Deterministic replay anchor digest mismatch during VaultCommitted sync."
                        .to_string(),
                );
            }
        }

        let anchor_path = Self::replay_anchor_path(&self.updates_dir);
        let existing_anchor_sha = Self::file_sha256_optional(&anchor_path)?;
        let mut quarantined_anchor_name: Option<String> = None;
        if let Some(ex_sha) = existing_anchor_sha {
            if ex_sha != sealed_anchor.env_sha256 {
                let backup_fn = if cur_tx.tx_kind == PendingTxKind::V1ToV2Migration {
                    unique_v1_backup_name
                } else {
                    unique_quarantine_name
                };
                quarantined_anchor_name =
                    Self::quarantine_file_copy(&self.updates_dir, REPLAY_ANCHOR_NAME, backup_fn)?;
            }
        }
        Self::atomic_write_file(
            &self.updates_dir,
            REPLAY_ANCHOR_NAME,
            &sealed_anchor.env_bytes,
        )?;

        if !Self::initialized_sentinel_path(&self.updates_dir).exists() {
            let sentinel = serde_json::json!({
                "initialized": true,
                "timestamp_ms": cur_vf.committed_updated_at_ms,
            })
            .to_string();
            Self::atomic_write_file(
                &self.updates_dir,
                INITIALIZED_SENTINEL_NAME,
                sentinel.as_bytes(),
            )?;
        }

        let mut next_state = self.read_state_for_sync(&cur_vf);
        if let Some(qname) = quarantined_anchor_name {
            if !next_state.quarantined_state_files.contains(&qname) {
                next_state.quarantined_state_files.push(qname);
                next_state.quarantined_state_files.sort();
            }
        }
        if !consumed_ids_tail.is_empty() {
            next_state.consumed_recovery_ids = consumed_ids_tail;
        }
        next_state.anchor_authenticated = cur_vf.key_state == VaultKeyState::Bound;
        if cur_tx.tx_kind != PendingTxKind::V1ToV2Migration {
            next_state.recovered_at_ms = cur_vf.committed_updated_at_ms;
            if let Some(mode) = last_recovery_mode {
                next_state.last_recovery_mode = Some(mode);
            }
            if let Some(reason) = recovery_reason {
                next_state.recovery_reason = Some(reason);
            }
            next_state.partial_etag = None;
            next_state.partial_file_name = None;
            next_state.partial_sha256 = None;
            next_state.staged_path = None;
            next_state.staged_version = None;
            next_state.staged_build = None;
            next_state.staged_sequence = None;
            next_state.staged_sha256 = None;
            next_state.staged_package_kind = None;
            next_state.staged_signature_hex = None;
            next_state.staged_key_id = None;
        }
        next_state.state_corrupted = keep_locked_after_commit;
        next_state.recovery_required = keep_locked_after_commit;
        let state_bytes = serde_json::to_vec_pretty(&next_state)
            .map_err(|e| format!("Failed serializing synced update state: {e}"))?;
        Self::atomic_write_file(&self.updates_dir, STATE_FILE_NAME, &state_bytes)?;

        // Finally clear pending_tx!
        cur_vf.pending_tx = None;
        self.write_vault_floor_tx(tx_ctx, &cur_vf)?;
        Ok(cur_vf)
    }

    /// Validates imported legacy `consumed_recovery_ids` strictly (bounded to
    /// `MAX_CONSUMED_RECOVERY_IDS = 64`). When an authenticated anchor or ledger is already
    /// present, untrusted `state.json` entries are NOT trusted or allowed to exceed the cap.
    fn collect_validated_legacy_ids(
        anchor_ids: Option<&[String]>,
        state_ids: &[String],
        has_trusted_source: bool,
    ) -> Result<Vec<String>, String> {
        let mut out: Vec<String> = Vec::new();
        if let Some(a_ids) = anchor_ids {
            if a_ids.len() > MAX_CONSUMED_RECOVERY_IDS {
                return Err(format!(
                    "Imported consumed_recovery_ids exceeds maximum bound ({} > {MAX_CONSUMED_RECOVERY_IDS}).",
                    a_ids.len()
                ));
            }
            for raw in a_ids {
                let norm = validate_auth_id(raw)?;
                if !out.contains(&norm) {
                    out.push(norm);
                }
            }
            return Ok(out);
        }
        if has_trusted_source {
            // Do not import unauthenticated state.json IDs when an authenticated ledger/floor exists.
            return Ok(out);
        }
        if state_ids.len() > MAX_CONSUMED_RECOVERY_IDS {
            return Err(format!(
                "Imported consumed_recovery_ids from state.json exceeds maximum bound ({} > {MAX_CONSUMED_RECOVERY_IDS}).",
                state_ids.len()
            ));
        }
        for raw in state_ids {
            let norm = validate_auth_id(raw)?;
            if !out.contains(&norm) {
                out.push(norm);
            }
        }
        Ok(out)
    }

    /// Explicitly recovers from corrupted, tampered, or missing OTA state using the crash-safe
    /// vault-prepared v2 protocol (`VaultFloorV2`).
    pub fn authorize_state_recovery(
        &self,
        auth: &RecoveryAuthorization,
    ) -> Result<UpdateStatusSnapshot, String> {
        let _guard = OperationGuard::try_acquire(&self.active_op, "authorize_state_recovery")?;
        if !auth.explicit_acknowledge_quarantine {
            return Err(
                "Explicit acknowledgment (`explicit_acknowledge_quarantine: true`) is required to recover OTA state."
                    .to_string(),
            );
        }
        let reason = validate_reason(&auth.reason)?;
        let auth_id = validate_auth_id(auth.authorization_id.as_deref().unwrap_or(""))?;
        let auth_id_hash = compute_recovery_id_hash_bytes(&auth_id);
        let auth_id_hash_hex = hex::encode(auth_id_hash);

        if auth.minimum_sequence_by_channel.len() > MAX_RECOVERY_CHANNEL_MAP_INPUT {
            return Err(format!(
                "Too many channels in minimum_sequence_by_channel ({} > {MAX_RECOVERY_CHANNEL_MAP_INPUT}).",
                auth.minimum_sequence_by_channel.len()
            ));
        }
        // Validate caller-supplied channel keys, canonical uniqueness, and > 0 BEFORE any side effect!
        let mut parsed_manual_floors: BTreeMap<String, u64> = BTreeMap::new();
        let mut sorted_floors: Vec<(&String, &u64)> =
            auth.minimum_sequence_by_channel.iter().collect();
        sorted_floors.sort_by_key(|(k, _)| *k);
        for (ch, seq) in sorted_floors {
            let parsed_ch = UpdateChannel::parse_strict(ch)?;
            let k = parsed_ch.as_str().to_string();
            if parsed_manual_floors.contains_key(&k) {
                return Err(format!(
                    "Duplicate canonical channel '{k}' in minimum_sequence_by_channel."
                ));
            }
            if *seq == 0 {
                return Err(format!("Recovery sequence floor for '{k}' must be >= 1."));
            }
            parsed_manual_floors.insert(k, *seq);
        }

        // Decode signed manifest envelope bytes upfront with strict size bound.
        let decoded_manifest_bytes = if let Some(ref b64_env) = auth.signed_manifest_b64 {
            let trimmed = b64_env.trim();
            let max_b64_len = MAX_RECOVERY_MANIFEST_BYTES.div_ceil(3) * 4;
            if trimmed.len() > max_b64_len {
                return Err(
                    "Signed manifest envelope for recovery exceeds maximum allowed size.".into(),
                );
            }
            Some(
                BASE64
                    .decode(trimmed.as_bytes())
                    .map_err(|_| "Malformed base64 signed manifest for recovery.".to_string())?,
            )
        } else {
            None
        };

        // Acquire the cross-process OTA transaction lock (rank 3) for the entire recovery
        // transaction: P1 finalization, v1->v2 migration, P2 preparation, key replacement,
        // ledger staging/promotion, vault commit, anchor/state sync, and pending_tx clearing.
        // Never hold `runtime.lock()` across vault/disk I/O.
        let tx_guard = acquire_tx_lock(&self.updates_dir, self.lock_timeout)?;
        let tx_ctx = OtaTxContext::from_guard(&tx_guard);

        // Re-read independent vault state & floor live under `OtaTxLock`.
        let mut probe = Self::probe_trust_store(self.trust_store.as_ref(), &self.vault_namespace);
        let existing_anchor_authenticated = Self::anchor_has_mac(&self.updates_dir);
        let existing_ledger_authenticated = Self::ledger_has_mac(&self.updates_dir);
        let persisted_anchor_authenticated =
            Self::peek_persisted_anchor_authenticated(&self.updates_dir);
        let existing_auth_evidence = existing_anchor_authenticated
            || existing_ledger_authenticated
            || probe.floor.is_some()
            || persisted_anchor_authenticated;

        let vault_available = match probe.state {
            VaultProbeState::Corrupted(ref err) => {
                return Err(format!(
                    "Cannot recover OTA state while OS credential vault entry is corrupted: {err}"
                ));
            }
            VaultProbeState::Unavailable(ref err) => {
                if self.config.require_authenticated_trust_store || existing_auth_evidence {
                    return Err(format!(
                        "Cannot recover OTA state while authenticated OS trust store is unavailable (fail-closed): {err}"
                    ));
                }
                false
            }
            VaultProbeState::PendingRecovery(_)
            | VaultProbeState::MissingKey(_)
            | VaultProbeState::Ready => true,
        };

        let mut base_state = self.read_authoritative_state_for_recovery(&tx_ctx);
        let active_channel = base_state.channel;
        let ch_key = active_channel.as_str().to_string();

        // --- Phase 1: If a prior recovery transaction P1 is pending in VaultFloorV2, NEVER
        // overwrite or discard P1! Reject replaying P1's auth_id, and finalize P1 first! ---
        if let ParsedVaultFloor::V2(ref vf) = probe.floor {
            if let Some(ref pending_tx) = vf.pending_tx {
                if constant_time_eq(&auth_id_hash, &pending_tx.auth_id_hash) {
                    return Err(
                        "Recovery authorization has already been used (pending transaction replay rejected)."
                            .to_string(),
                    );
                }
                let finalized_vf = self.finalize_pending_tx_inner(
                    &tx_ctx,
                    vf,
                    probe.key.as_ref(),
                    pending_tx,
                    true,
                    Some(format!(
                        "Finalized interrupted prior recovery (gen={}) before preparing new authorization.",
                        pending_tx.target_gen
                    )),
                    None,
                    Vec::new(),
                )?;
                // Reflect P1's newly committed state immediately even if B fails subsequent checks!
                let synced_state = self.read_state_for_sync(&finalized_vf);
                {
                    let mut g = self.runtime.lock().unwrap();
                    g.persisted = synced_state.clone();
                    g.pending_recovery_state = None;
                    g.pending_recovery_target_generation = None;
                    g.state_corrupted = true;
                    g.recovery_required = true;
                }
                base_state = synced_state;
                // Re-probe trust store after finalizing P1.
                probe = Self::probe_trust_store(self.trust_store.as_ref(), &self.vault_namespace);
                if matches!(probe.state, VaultProbeState::Corrupted(_)) {
                    return Err(format!(
                        "OS credential vault failed verification after finalizing pending transaction: {}",
                        probe.error.unwrap_or_default()
                    ));
                }
            }
        }

        // --- Phase 2: If a legacy v1 floor, v1 ledger (H-3), or unauthenticated v2 ledger (H-1)
        // exists, validate caller inputs first, then execute an explicit crash-safe migration! ---
        let mut did_v1_migration = false;
        let is_legacy_v1_floor = matches!(probe.floor, ParsedVaultFloor::LegacyV1(_));
        let has_legacy_v1_ledger = Self::ledger_is_v1(&self.updates_dir);
        let has_unauth_v2_ledger = Self::ledger_is_unauth_v2(&self.updates_dir);
        if vault_available
            && (is_legacy_v1_floor || (!probe.floor.is_some() && has_legacy_v1_ledger))
        {
            let v1_floor_ref = match probe.floor {
                ParsedVaultFloor::LegacyV1(ref f) => Some(f),
                _ => None,
            };
            let v1_pin = v1_floor_ref
                .and_then(|vf| vf.consumed_recovery_ledger_sha256.as_deref())
                .or(base_state.consumed_recovery_ledger_sha256.as_deref());
            let v1_min_count = v1_floor_ref
                .map(|vf| vf.consumed_recovery_count)
                .unwrap_or(0)
                .max(base_state.consumed_recovery_count);
            let v1_gen = v1_floor_ref
                .map(|vf| vf.recovery_generation)
                .unwrap_or(base_state.recovery_generation);
            let v1_raw_sha =
                Self::file_sha256_optional(&Self::recovery_ledger_path(&self.updates_dir))?;
            let v1_unauth_but_vault_pinned = Self::ledger_is_unauth_v1(&self.updates_dir)
                && v1_raw_sha.is_some()
                && v1_floor_ref
                    .and_then(|vf| vf.consumed_recovery_ledger_sha256.as_deref())
                    .and_then(|s| parse_sha256_hex_anycase(s).ok())
                    == v1_raw_sha;
            let v1_auth_mode = if v1_unauth_but_vault_pinned {
                LedgerAuthMode::RequireVaultPin
            } else {
                match probe.key {
                    Some(ref k) => LedgerAuthMode::RequireHmac(k),
                    None if v1_floor_ref
                        .and_then(|vf| vf.consumed_recovery_ledger_sha256.as_deref())
                        .is_some() =>
                    {
                        LedgerAuthMode::RequireVaultPin
                    }
                    None if existing_auth_evidence || base_state.anchor_authenticated => {
                        LedgerAuthMode::RequireAuthUnavailable
                    }
                    None => LedgerAuthMode::UnauthenticatedLocal,
                }
            };
            // Validate caller expected_gen before migrating.
            if let Some(expected_gen) = auth.expected_recovery_generation {
                if expected_gen != v1_gen {
                    return Err(format!(
                        "Recovery authorization generation mismatch (expected {expected_gen}, current {v1_gen})."
                    ));
                }
            }
            if let Some((v1_ledger, v1_sha)) = Self::load_and_verify_recovery_ledger_v1(
                &self.updates_dir,
                v1_auth_mode,
                v1_pin,
                v1_min_count,
            )? {
                if v1_ledger
                    .entries
                    .iter()
                    .any(|e| e.id_hash.trim().to_ascii_lowercase() == auth_id_hash_hex)
                {
                    return Err(
                        "Recovery authorization has already been used (durable ledger replay rejected)."
                            .to_string(),
                    );
                }
                // Check manual floors & manifest strictly against authenticated v1 vault floor
                // when present (never let untrusted state.json deadlock or inflate migration).
                let mut tmp_floors = if let Some(vf) = v1_floor_ref {
                    vf.last_sequence_by_channel.clone()
                } else {
                    base_state.last_sequence_by_channel.clone()
                };
                for (k, seq) in &parsed_manual_floors {
                    let existing = tmp_floors.get(k).copied().unwrap_or(0);
                    if *seq < existing {
                        return Err(format!(
                            "Recovery sequence floor for '{k}' ({seq}) cannot be lower than trusted anti-replay floor ({existing})."
                        ));
                    }
                    let max_allowed = if existing > 0 {
                        existing.saturating_add(MAX_MANUAL_SEQUENCE_STEP)
                    } else {
                        MAX_MANUAL_INITIAL_SEQUENCE
                    };
                    if *seq > max_allowed {
                        return Err(format!(
                            "Recovery sequence floor for '{k}' ({seq}) exceeds safe upper bound ({max_allowed}; prevents update lockout DoS)."
                        ));
                    }
                    tmp_floors.insert(k.clone(), *seq);
                }
                if let Some(ref env_bytes) = decoded_manifest_bytes {
                    let floor_seq = tmp_floors.get(&ch_key).copied().unwrap_or(0);
                    let floor_ver = if let Some(vf) = v1_floor_ref {
                        vf.last_version_by_channel.get(&ch_key).map(String::as_str)
                    } else {
                        base_state
                            .last_version_by_channel
                            .get(&ch_key)
                            .map(String::as_str)
                    };
                    let floor_build = if let Some(vf) = v1_floor_ref {
                        vf.last_build_by_channel.get(&ch_key).copied().unwrap_or(0)
                    } else {
                        base_state
                            .last_build_by_channel
                            .get(&ch_key)
                            .copied()
                            .unwrap_or(0)
                    };
                    let ctx = ManifestValidationContext {
                        expected_channel: active_channel,
                        trusted_keys: &self.config.trusted_public_keys,
                        revoked_key_ids: &self.config.revoked_key_ids,
                        installed_version: &self.config.installed_version,
                        installed_build: self.config.installed_build,
                        installed_engine_version: &self.config.installed_engine_version,
                        last_seen_sequence: floor_seq,
                        last_seen_version: floor_ver,
                        last_seen_build: Some(floor_build),
                        now_ms: chrono::Utc::now().timestamp_millis(),
                        allow_insecure_loopback: self.config.allow_insecure_loopback,
                        require_asset_signature: self.config.require_asset_signature,
                    };
                    verify_and_decode_manifest_ctx(env_bytes, &ctx)?;
                } else if tmp_floors.get(&ch_key).copied().unwrap_or(0) == 0 {
                    return Err(format!(
                        "Recovery without a signed manifest requires an explicit minimum_sequence_by_channel['{ch_key}'] >= 1."
                    ));
                }

                // Now perform the explicit v1->v2 migration preserving exact provenance!
                if let Some(vf) = v1_floor_ref {
                    if let Some(ref k) = probe.key {
                        self.migrate_healthy_v1_to_v2(&tx_ctx, vf, k)?;
                    } else {
                        self.migrate_v1_vault_pinned_to_v2(&tx_ctx, vf, &v1_ledger, v1_sha)?;
                    }
                    did_v1_migration = true;
                } else if !existing_auth_evidence && probe.key.is_none() {
                    self.migrate_unauth_legacy_v1_ledger_with_vault(&tx_ctx, &base_state)?;
                    did_v1_migration = true;
                } else {
                    return Err(
                        "Recovery ledger cannot be authenticated without an OS vault key or vault-pinned ledger SHA-256 digest (fail-closed)."
                            .to_string(),
                    );
                }
                probe = Self::probe_trust_store(self.trust_store.as_ref(), &self.vault_namespace);
                if matches!(probe.state, VaultProbeState::Corrupted(_)) {
                    return Err(format!(
                        "OS credential vault failed verification after v1-to-v2 migration: {}",
                        probe.error.unwrap_or_default()
                    ));
                }
            } else if let Some(vf) = v1_floor_ref {
                if let Some(ref k) = probe.key {
                    self.migrate_healthy_v1_to_v2(&tx_ctx, vf, k)?;
                    did_v1_migration = true;
                    probe =
                        Self::probe_trust_store(self.trust_store.as_ref(), &self.vault_namespace);
                }
            }
        } else if vault_available && !probe.floor.is_some() && has_unauth_v2_ledger {
            if existing_auth_evidence || probe.key.is_some() || base_state.anchor_authenticated {
                return Err(
                    "Unauthenticated v2 recovery ledger cannot be migrated when prior vault authentication evidence or a vault key already exists (fail-closed)."
                        .to_string(),
                );
            }
            let raw = read_bounded_bytes(
                &Self::recovery_ledger_path(&self.updates_dir),
                MAX_RECOVERY_LEDGER_BYTES,
            )
            .map_err(|e| format!("Failed reading unauthenticated v2 recovery ledger: {e}"))?;
            let verified = verify_recovery_ledger_v2_bytes(
                &raw,
                None,
                None,
                None,
                None,
                true,
                None,
                base_state.consumed_recovery_count,
                None,
            )?;
            let ledger_max_gen = verified
                .ledger
                .entries
                .iter()
                .map(|e| e.generation)
                .max()
                .unwrap_or(0)
                .max(base_state.recovery_generation);
            if let Some(expected_gen) = auth.expected_recovery_generation {
                if expected_gen != ledger_max_gen {
                    return Err(format!(
                        "Recovery authorization generation mismatch (expected {expected_gen}, current {ledger_max_gen})."
                    ));
                }
            }
            if verified
                .ledger
                .entries
                .iter()
                .any(|e| e.id_hash.trim().to_ascii_lowercase() == auth_id_hash_hex)
            {
                return Err(
                    "Recovery authorization has already been used (durable ledger replay rejected)."
                        .to_string(),
                );
            }
            let mut tmp_floors = base_state.last_sequence_by_channel.clone();
            for (k, seq) in &parsed_manual_floors {
                let existing = tmp_floors.get(k).copied().unwrap_or(0);
                if *seq < existing {
                    return Err(format!(
                        "Recovery sequence floor for '{k}' ({seq}) cannot be lower than trusted anti-replay floor ({existing})."
                    ));
                }
                let max_allowed = if existing > 0 {
                    existing.saturating_add(MAX_MANUAL_SEQUENCE_STEP)
                } else {
                    MAX_MANUAL_INITIAL_SEQUENCE
                };
                if *seq > max_allowed {
                    return Err(format!(
                        "Recovery sequence floor for '{k}' ({seq}) exceeds safe upper bound ({max_allowed}; prevents update lockout DoS)."
                    ));
                }
                tmp_floors.insert(k.clone(), *seq);
            }
            if let Some(ref env_bytes) = decoded_manifest_bytes {
                let floor_seq = tmp_floors.get(&ch_key).copied().unwrap_or(0);
                let floor_ver = base_state
                    .last_version_by_channel
                    .get(&ch_key)
                    .map(String::as_str);
                let floor_build = base_state
                    .last_build_by_channel
                    .get(&ch_key)
                    .copied()
                    .unwrap_or(0);
                let ctx = ManifestValidationContext {
                    expected_channel: active_channel,
                    trusted_keys: &self.config.trusted_public_keys,
                    revoked_key_ids: &self.config.revoked_key_ids,
                    installed_version: &self.config.installed_version,
                    installed_build: self.config.installed_build,
                    installed_engine_version: &self.config.installed_engine_version,
                    last_seen_sequence: floor_seq,
                    last_seen_version: floor_ver,
                    last_seen_build: Some(floor_build),
                    now_ms: chrono::Utc::now().timestamp_millis(),
                    allow_insecure_loopback: self.config.allow_insecure_loopback,
                    require_asset_signature: self.config.require_asset_signature,
                };
                verify_and_decode_manifest_ctx(env_bytes, &ctx)?;
            } else if tmp_floors.get(&ch_key).copied().unwrap_or(0) == 0 {
                return Err(format!(
                    "Recovery without a signed manifest requires an explicit minimum_sequence_by_channel['{ch_key}'] >= 1."
                ));
            }
            self.migrate_unauth_legacy_v2_ledger_with_vault(&tx_ctx, &base_state)?;
            did_v1_migration = true;
            probe = Self::probe_trust_store(self.trust_store.as_ref(), &self.vault_namespace);
            if matches!(probe.state, VaultProbeState::Corrupted(_)) {
                return Err(format!(
                    "OS credential vault failed verification after unauthenticated v2 ledger migration: {}",
                    probe.error.unwrap_or_default()
                ));
            }
        }
        let _ = did_v1_migration;

        // --- Phase 3: Execute normal v2 recovery step (or unauthenticated_local fallback) ---
        let base_vf = match probe.floor {
            ParsedVaultFloor::V2(ref vf) => vf.as_ref().clone(),
            ParsedVaultFloor::LegacyV1(ref vf) => VaultFloorV2 {
                schema_version: 2,
                key_state: if probe.key.is_some() {
                    VaultKeyState::Bound
                } else {
                    VaultKeyState::KeylessVaultPinned
                },
                committed_recovery_generation: vf.recovery_generation,
                committed_consumed_recovery_count: vf.consumed_recovery_count,
                committed_updated_at_ms: vf.updated_at_ms,
                committed_channels: channel_floors_from_maps(
                    &vf.last_sequence_by_channel,
                    &vf.last_version_by_channel,
                    &vf.last_build_by_channel,
                )?,
                committed_ledger_env_sha256: vf
                    .consumed_recovery_ledger_sha256
                    .as_deref()
                    .and_then(|s| parse_sha256_hex_anycase(s).ok()),
                committed_ledger_payload_sha256: None,
                committed_key_id: probe.key.as_ref().map(compute_vault_key_id),
                committed_anchor_env_sha256: None,
                pending_tx: None,
            },
            ParsedVaultFloor::None => VaultFloorV2::default(),
        };

        // Load and verify current ledger (v2, or unauthenticated_local when vault unavailable).
        let (mut base_ledger, base_env_sha) = if vault_available && probe.floor.as_v2().is_some() {
            self.load_verified_v2_base_ledger(&base_vf, probe.key.as_ref())?
        } else {
            let path = Self::recovery_ledger_path(&self.updates_dir);
            if path.exists() {
                if existing_auth_evidence || base_state.anchor_authenticated {
                    return Err(
                        "Recovery ledger cannot be authenticated without an OS vault key or vault-pinned ledger SHA-256 digest (fail-closed)."
                            .to_string(),
                    );
                }
                let raw = read_bounded_bytes(&path, MAX_RECOVERY_LEDGER_BYTES)
                    .map_err(|e| format!("Failed reading recovery ledger: {e}"))?;
                let verified = verify_recovery_ledger_v2_bytes(
                    &raw,
                    None,
                    None,
                    None,
                    None,
                    true,
                    None,
                    base_state.consumed_recovery_count,
                    None,
                )?;
                (verified.ledger, Some(verified.env_sha256))
            } else if base_state.consumed_recovery_count > 0 {
                return Err(
                    "Recovery ledger .recovery_ledger.json is missing while prior recoveries are recorded (fail-closed)."
                        .to_string(),
                );
            } else {
                (RecoveryLedgerV2::default(), None)
            }
        };

        let mut next = base_state.clone();
        // When an authenticated OS vault floor exists, derive recovery baseline channel floors
        // strictly from the authenticated vault floor (never from untrusted state.json), so a
        // tampered state.json cannot deadlock recovery or inflate VaultFloorV2 to u64::MAX.
        if vault_available && probe.floor.is_some() {
            let (vf_seqs, vf_vers, vf_builds) =
                channel_maps_from_floors(&base_vf.committed_channels);
            next.last_sequence_by_channel = vf_seqs.into_iter().collect();
            next.last_version_by_channel = vf_vers.into_iter().collect();
            next.last_build_by_channel = vf_builds.into_iter().collect();
            next.recovery_generation = base_vf.committed_recovery_generation;
            next.consumed_recovery_count = base_vf.committed_consumed_recovery_count;
        } else if let Some(ref vf_a) = probe.floor.as_replay_anchor() {
            Self::merge_replay_floors(&mut next, vf_a);
        }
        // Validate existing floor version strings on ALL channels before ANY write (H-4)!
        validate_channel_maps_strict(
            &next.last_sequence_by_channel,
            &next.last_version_by_channel,
            &next.last_build_by_channel,
            "trusted recovery floors",
        )?;

        if let Some(expected_gen) = auth.expected_recovery_generation {
            if expected_gen != next.recovery_generation {
                return Err(format!(
                    "Recovery authorization generation mismatch (expected {expected_gen}, current {}).",
                    next.recovery_generation
                ));
            }
        }

        // Validate & bound imported consumed_recovery_ids (never import > 64 or malformed entries!).
        let has_trusted_anchor_or_ledger = base_env_sha.is_some()
            || probe.floor.is_some()
            || existing_anchor_authenticated
            || existing_ledger_authenticated;
        let verified_anchor_ids = if let Some(ref k) = probe.key {
            let (loaded_a, corrupt_a, _) = Self::load_replay_anchor_typed(
                &self.updates_dir,
                false,
                Some(k),
                base_vf.committed_key_id.as_ref(),
                None,
                true,
                probe.floor.as_v2().is_some(),
            );
            if !corrupt_a {
                loaded_a.map(|la| la.as_replay_anchor().consumed_recovery_ids)
            } else {
                None
            }
        } else {
            None
        };
        let mut legacy_ids = Self::collect_validated_legacy_ids(
            verified_anchor_ids.as_deref(),
            &next.consumed_recovery_ids,
            has_trusted_anchor_or_ledger,
        )?;
        // Check uniqueness against both durable ledger and validated legacy IDs.
        if base_ledger
            .entries
            .iter()
            .any(|e| e.id_hash == auth_id_hash_hex)
            || legacy_ids.iter().any(|id| id == &auth_id)
        {
            return Err(
                "Recovery authorization has already been used (durable ledger replay rejected)."
                    .to_string(),
            );
        }

        // Merge caller-supplied manual floors with strict lower AND upper bounds (checked arithmetic).
        let mut target_floors = channel_floors_from_maps(
            &next.last_sequence_by_channel,
            &next.last_version_by_channel,
            &next.last_build_by_channel,
        )?;
        for (k, seq) in &parsed_manual_floors {
            let existing = target_floors.get(k).map(|f| f.seq).unwrap_or(0);
            if *seq < existing {
                return Err(format!(
                    "Recovery sequence floor for '{k}' ({seq}) cannot be lower than trusted anti-replay floor ({existing})."
                ));
            }
            let max_allowed = if existing > 0 {
                existing.saturating_add(MAX_MANUAL_SEQUENCE_STEP)
            } else {
                MAX_MANUAL_INITIAL_SEQUENCE
            };
            if *seq > max_allowed {
                return Err(format!(
                    "Recovery sequence floor for '{k}' ({seq}) exceeds safe upper bound ({max_allowed}; prevents update lockout DoS)."
                ));
            }
            let prev = target_floors.get(k).cloned().unwrap_or(ChannelFloor {
                seq: 0,
                version: None,
                build: None,
            });
            target_floors.insert(
                k.clone(),
                ChannelFloor {
                    seq: *seq,
                    version: prev.version,
                    build: prev.build,
                },
            );
        }

        let now_ms = chrono::Utc::now()
            .timestamp_millis()
            .max(base_vf.committed_updated_at_ms.saturating_add(1));
        let (pending_mode, recovery_mode, target_spec, manifest_sha_opt) = if let Some(
            ref env_bytes,
        ) =
            decoded_manifest_bytes
        {
            let floor_entry = target_floors.get(&ch_key);
            let floor_seq = floor_entry.map(|f| f.seq).unwrap_or(0);
            let floor_ver = floor_entry.and_then(|f| f.version.as_deref());
            let floor_build = floor_entry.and_then(|f| f.build).unwrap_or(0);
            let ctx = ManifestValidationContext {
                expected_channel: active_channel,
                trusted_keys: &self.config.trusted_public_keys,
                revoked_key_ids: &self.config.revoked_key_ids,
                installed_version: &self.config.installed_version,
                installed_build: self.config.installed_build,
                installed_engine_version: &self.config.installed_engine_version,
                last_seen_sequence: floor_seq,
                last_seen_version: floor_ver,
                last_seen_build: Some(floor_build),
                now_ms,
                allow_insecure_loopback: self.config.allow_insecure_loopback,
                require_asset_signature: self.config.require_asset_signature,
            };
            let (manifest, _) = verify_and_decode_manifest_ctx(env_bytes, &ctx)?;
            let canon_ver = normalize_semver_canonical(&manifest.version)?;
            let env_sha = sha256_bytes(env_bytes);
            target_floors.insert(
                ch_key.clone(),
                ChannelFloor {
                    seq: manifest.sequence,
                    version: Some(canon_ver.clone()),
                    build: Some(manifest.build_number),
                },
            );
            (
                PendingMode::SignedManifest,
                "signed_manifest",
                format!(
                    "manifest:{}:{canon_ver}:{}:{}",
                    manifest.sequence,
                    manifest.build_number,
                    hex::encode(env_sha)
                ),
                Some(env_sha),
            )
        } else {
            let ch_floor = target_floors.get(&ch_key).map(|f| f.seq).unwrap_or(0);
            if ch_floor == 0 {
                return Err(format!(
                        "Recovery without a signed manifest requires an explicit minimum_sequence_by_channel['{ch_key}'] >= 1."
                    ));
            }
            (
                PendingMode::ExternalTrustedFloor,
                "external_trusted_floor",
                format!("floor:{ch_key}:{ch_floor}"),
                None,
            )
        };

        // Strict checked_add(1) — NEVER saturating_add(1) (blocks duplicate generations!).
        let base_committed_gen = if vault_available && probe.floor.as_v2().is_some() {
            base_vf.committed_recovery_generation
        } else {
            next.recovery_generation
        };
        let base_committed_count = if vault_available && probe.floor.as_v2().is_some() {
            base_vf.committed_consumed_recovery_count
        } else {
            base_ledger.entries.len() as u64
        };
        let target_gen = base_committed_gen
            .checked_add(1)
            .ok_or_else(|| "Recovery generation overflow (checked_add(1)).".to_string())?;
        let target_count = base_committed_count
            .checked_add(1)
            .ok_or_else(|| "Recovery ledger count overflow (checked_add(1)).".to_string())?;
        if target_count > MAX_RECOVERY_LEDGER_ENTRIES as u64 {
            return Err("Recovery ledger would exceed maximum entry count.".to_string());
        }

        // Update diagnostic tail (bounded <= 64).
        legacy_ids.push(auth_id.clone());
        while legacy_ids.len() > MAX_CONSUMED_RECOVERY_IDS {
            legacy_ids.remove(0);
        }

        // Unauthenticated local path (only when OS vault backend is unavailable and no prior auth evidence).
        if !vault_available {
            let prev_hash = last_entry_hash_or_zero(&base_ledger)?;
            let binding_hash = compute_recovery_binding_hash_v2_bytes(
                &auth_id,
                auth.expected_recovery_generation,
                target_gen,
                target_count,
                active_channel,
                pending_mode.to_entry_mode(),
                &target_spec,
                None,
                &prev_hash,
            );
            base_ledger.entries.push(RecoveryLedgerEntryV2 {
                entry_version: 2,
                id_hash: auth_id_hash_hex,
                generation: target_gen,
                channel: ch_key.clone(),
                mode: pending_mode.to_entry_mode(),
                auth_state: AuthState::LegacyUnauthenticated,
                target_key_id: None,
                binding_hash: hex::encode(binding_hash),
                prev_entry_hash: hex::encode(prev_hash),
                prev_ledger_sha256: base_env_sha.map(hex::encode),
                committed_at_ms: now_ms,
            });
            crate::updates::recovery_protocol::validate_recovery_ledger_v2(
                &base_ledger,
                Some(target_count),
                target_count,
                Some(target_gen),
            )?;
            let sealed_ledger =
                seal_recovery_ledger_v2(&base_ledger, AuthState::LegacyUnauthenticated, None)?;
            let (seqs_b, vers_b, builds_b) = channel_maps_from_floors(&target_floors);
            let anchor_v2 = ReplayAnchorV2 {
                schema_version: 2,
                last_sequence_by_channel: seqs_b.clone(),
                last_version_by_channel: vers_b.clone(),
                last_build_by_channel: builds_b.clone(),
                recovery_generation: target_gen,
                consumed_recovery_count: target_count,
                consumed_recovery_ledger_sha256: Some(hex::encode(sealed_ledger.env_sha256)),
                consumed_recovery_ledger_payload_sha256: Some(hex::encode(
                    sealed_ledger.payload_sha256,
                )),
                key_id: None,
                consumed_recovery_ids: legacy_ids.clone(),
                updated_at_ms: now_ms,
            };
            let sealed_anchor =
                seal_replay_anchor_v2(&anchor_v2, AuthState::LegacyUnauthenticated, None)?;
            next.last_sequence_by_channel = seqs_b.into_iter().collect();
            next.last_version_by_channel = vers_b.into_iter().collect();
            next.last_build_by_channel = builds_b.into_iter().collect();
            next.consumed_recovery_ids = legacy_ids;
            next.recovery_generation = target_gen;
            next.consumed_recovery_count = target_count;
            next.consumed_recovery_ledger_sha256 = Some(hex::encode(sealed_ledger.env_sha256));
            next.consumed_recovery_ledger_payload_sha256 =
                Some(hex::encode(sealed_ledger.payload_sha256));
            next.vault_key_id = None;
            next.anchor_authenticated = false;
            next.state_corrupted = false;
            next.recovery_required = false;
            next.last_recovery_mode = Some(recovery_mode.to_string());
            next.recovery_reason = Some(format!(
                "Authorized recovery ({recovery_mode}, gen={target_gen}): {reason}"
            ));
            next.recovered_at_ms = now_ms;
            next.partial_etag = None;
            next.partial_file_name = None;
            next.partial_sha256 = None;
            next.staged_path = None;
            next.staged_version = None;
            next.staged_build = None;
            next.staged_sequence = None;
            next.staged_sha256 = None;
            next.staged_package_kind = None;
            next.staged_signature_hex = None;
            next.staged_key_id = None;
            let state_bytes = serde_json::to_vec_pretty(&next)
                .map_err(|e| format!("Failed serializing recovered update state: {e}"))?;

            if let Err(err) = Self::atomic_write_file(
                &self.updates_dir,
                RECOVERY_LEDGER_NAME,
                &sealed_ledger.env_bytes,
            ) {
                let mut g = self.runtime.lock().unwrap();
                self.record_persistence_failure(&mut g, &err);
                return Err(err);
            }
            if let Err(err) = Self::atomic_write_file(
                &self.updates_dir,
                REPLAY_ANCHOR_NAME,
                &sealed_anchor.env_bytes,
            ) {
                let mut g = self.runtime.lock().unwrap();
                self.record_persistence_failure(&mut g, &err);
                return Err(err);
            }
            if !Self::initialized_sentinel_path(&self.updates_dir).exists() {
                let sentinel = serde_json::json!({
                    "initialized": true,
                    "timestamp_ms": now_ms,
                })
                .to_string();
                if let Err(err) = Self::atomic_write_file(
                    &self.updates_dir,
                    INITIALIZED_SENTINEL_NAME,
                    sentinel.as_bytes(),
                ) {
                    let mut g = self.runtime.lock().unwrap();
                    self.record_persistence_failure(&mut g, &err);
                    return Err(err);
                }
            }
            if let Err(err) =
                Self::atomic_write_file(&self.updates_dir, STATE_FILE_NAME, &state_bytes)
            {
                let mut g = self.runtime.lock().unwrap();
                self.record_persistence_failure(&mut g, &err);
                return Err(err);
            }

            let mut g = self.runtime.lock().unwrap();
            g.persisted = next;
            g.latest_manifest = None;
            g.latest_asset = None;
            g.anchor_protection_mode = probe.mode;
            g.trust_store_backend = probe.backend;
            g.trust_store_error = None;
            g.vault_auth_unavailable = false;
            g.state_corrupted = false;
            g.recovery_required = false;
            g.persistence_error = None;
            g.pending_recovery_state = None;
            g.pending_recovery_target_generation = None;
            g.phase = "idle".to_string();
            g.last_error = None;
            g.message = format!(
                "OTA state recovered via {recovery_mode} on '{}' channel. Quarantined files preserved.",
                active_channel.as_str()
            );
            return Ok(self.build_snapshot(&g));
        }

        // --- Vault-backed crash-safe v2 recovery transaction ---
        let is_rekey = probe.key.is_none() || base_vf.key_state != VaultKeyState::Bound;
        let tx_kind = if is_rekey {
            PendingTxKind::RekeyRecovery
        } else {
            PendingTxKind::NormalRecovery
        };
        let prev_key_id = base_vf.committed_key_id;
        let newly_generated_key = if is_rekey {
            Some(random_bytes_32()?)
        } else {
            None
        };
        let effective_key = probe.key.or(newly_generated_key).unwrap();
        let target_key_id = compute_vault_key_id(&effective_key);

        let delta =
            build_channel_delta(&base_vf.committed_channels, &target_floors, active_channel)?;
        let prev_hash = last_entry_hash_or_zero(&base_ledger)?;
        let binding_hash = compute_recovery_binding_hash_v2_bytes(
            &auth_id,
            auth.expected_recovery_generation,
            target_gen,
            target_count,
            active_channel,
            pending_mode.to_entry_mode(),
            &target_spec,
            Some(&target_key_id),
            &prev_hash,
        );
        let mut prepared_vf = base_vf.clone();
        // If K0 vanished on a previously Bound vault, latch MissingConfirmed so K0 reappearance
        // is explicitly rejected!
        if is_rekey && prepared_vf.key_state == VaultKeyState::Bound && probe.key.is_none() {
            prepared_vf.key_state = VaultKeyState::MissingConfirmed;
        }
        let mut tx = PendingRecoveryTx {
            state: PendingTxState::Prepared,
            tx_kind,
            channel: active_channel,
            mode: pending_mode,
            target_auth_state: AuthState::HmacBound,
            migration_origin: None,
            target_gen,
            target_count,
            expected_gen: auth.expected_recovery_generation,
            started_at_ms: now_ms,
            auth_id_hash,
            binding_hash,
            target_prev_entry_hash: prev_hash,
            prev_key_id,
            target_key_id: Some(target_key_id),
            target_ledger_env_sha256: None,
            target_ledger_payload_sha256: None,
            target_manifest_sha256: manifest_sha_opt,
            v1_ledger_sha256: None,
            delta,
        };
        let target_ledger = reconstruct_pending_target_ledger(
            &base_ledger,
            base_env_sha.as_ref(),
            &tx,
            AuthState::HmacBound,
            Some(&target_key_id),
        )?;
        let target_payload_bytes = serde_json::to_vec(&target_ledger)
            .map_err(|e| format!("Failed serializing target recovery ledger v2: {e}"))?;
        tx.target_ledger_payload_sha256 = Some(sha256_bytes(&target_payload_bytes));
        prepared_vf.pending_tx = Some(tx.clone());

        // Preflight-verify compact serialization fits within Windows Credential Manager limits BEFORE writing!
        let _ = prepared_vf.encode_compact()?;

        // 1. Durably persist Prepared transaction in the OS vault (permanently consumes intent).
        if let Err(err) = self.write_vault_floor_tx(&tx_ctx, &prepared_vf) {
            let mut g = self.runtime.lock().unwrap();
            self.record_persistence_failure(&mut g, &err);
            return Err(format!(
                "Failed preparing recovery transaction in OS vault (state stays locked fail-closed): {err}"
            ));
        }

        // 2. If re-keying, store the replacement key ONLY AFTER Prepared is committed in the vault,
        //    then transition vault to KeyStored!
        if let Some(ref new_key) = newly_generated_key {
            if let Err(err) = self.trust_store.store_key(&self.vault_namespace, new_key) {
                let mut g = self.runtime.lock().unwrap();
                g.pending_recovery_state = Some(PendingTxState::Prepared.as_str().to_string());
                g.pending_recovery_target_generation = Some(target_gen);
                self.record_persistence_failure(&mut g, &err);
                return Err(format!(
                    "Failed storing replacement OS vault key during recovery (authorization remains consumed in ledger/vault; next fresh authorization will finalize pending transaction): {err}"
                ));
            }
            tx.state = PendingTxState::KeyStored;
            prepared_vf.pending_tx = Some(tx.clone());
            if let Err(err) = self.write_vault_floor_tx(&tx_ctx, &prepared_vf) {
                let mut g = self.runtime.lock().unwrap();
                g.pending_recovery_state = Some(PendingTxState::Prepared.as_str().to_string());
                g.pending_recovery_target_generation = Some(target_gen);
                self.record_persistence_failure(&mut g, &err);
                return Err(format!(
                    "Failed advancing recovery transaction to key_stored (authorization remains consumed in ledger/vault): {err}"
                ));
            }
        }

        // 3. Complete Stage -> LedgerStaged -> Promote -> LedgerPromoted -> VaultCommitted ->
        //    Sync anchor/sentinel/state -> Clear pending_tx!
        let final_reason =
            format!("Authorized recovery ({recovery_mode}, gen={target_gen}): {reason}");
        let committed_vf = match self.finalize_pending_tx_inner(
            &tx_ctx,
            &prepared_vf,
            Some(&effective_key),
            &tx,
            false,
            Some(final_reason),
            Some(recovery_mode.to_string()),
            legacy_ids,
        ) {
            Ok(vf) => vf,
            Err(err) => {
                let latest_pending =
                    match Self::probe_trust_store(self.trust_store.as_ref(), &self.vault_namespace)
                        .floor
                    {
                        ParsedVaultFloor::V2(latest) => latest
                            .pending_tx
                            .map(|p| (p.state.as_str().to_string(), p.target_gen)),
                        _ => None,
                    };
                let mut g = self.runtime.lock().unwrap();
                if let Some((st, tg)) = latest_pending {
                    g.pending_recovery_state = Some(st);
                    g.pending_recovery_target_generation = Some(tg);
                }
                self.record_persistence_failure(&mut g, &err);
                return Err(err);
            }
        };

        let mut next = self.read_state_for_sync(&committed_vf);
        next.anchor_authenticated = committed_vf.key_state == VaultKeyState::Bound;
        let _ = &mut next;
        let mut g = self.runtime.lock().unwrap();
        g.persisted = next;
        g.latest_manifest = None;
        g.latest_asset = None;
        g.anchor_protection_mode = "os_vault_hmac".to_string();
        g.trust_store_backend = probe.backend;
        g.trust_store_error = None;
        g.vault_auth_unavailable = false;
        g.state_corrupted = false;
        g.recovery_required = false;
        g.persistence_error = None;
        g.pending_recovery_state = None;
        g.pending_recovery_target_generation = None;
        g.phase = "idle".to_string();
        g.last_error = None;
        g.message = format!(
            "OTA state recovered via {recovery_mode} on '{}' channel. Quarantined files preserved.",
            active_channel.as_str()
        );
        Ok(self.build_snapshot(&g))
    }

    pub fn set_channel(&self, channel: UpdateChannel) -> Result<UpdateStatusSnapshot, String> {
        let _guard = OperationGuard::try_acquire(&self.active_op, "set_channel")?;
        let tx_guard = acquire_tx_lock(&self.updates_dir, self.lock_timeout)?;
        let tx = OtaTxContext::from_guard(&tx_guard);
        let (mut next, _) = self.revalidate_and_reload_tx(&tx, "switch update channel")?;
        let changed = next.channel != channel;
        if changed {
            next.channel = channel;
            match self.save_persisted_tx(&tx, &next) {
                Ok(used_vault_auth) => {
                    if used_vault_auth {
                        next.anchor_authenticated = true;
                    }
                }
                Err(err) => {
                    let mut g = self.runtime.lock().unwrap();
                    self.record_persistence_failure(&mut g, &err);
                    return Err(err);
                }
            }
        }
        let mut g = self.runtime.lock().unwrap();
        if changed {
            g.persisted = next;
            g.latest_manifest = None;
            g.latest_asset = None;
            g.phase = "idle".to_string();
            g.last_error = None;
            g.message = format!("Switched update channel to {}.", channel.as_str());
        }
        Ok(self.build_snapshot(&g))
    }

    pub fn set_auto_check(&self, enabled: bool) -> Result<UpdateStatusSnapshot, String> {
        let _guard = OperationGuard::try_acquire(&self.active_op, "set_auto_check")?;
        let tx_guard = acquire_tx_lock(&self.updates_dir, self.lock_timeout)?;
        let tx = OtaTxContext::from_guard(&tx_guard);
        let mut next = if enabled {
            self.revalidate_and_reload_tx(&tx, "enable automatic update checks")?
                .0
        } else {
            let local_persistence_err = self.runtime.lock().unwrap().persistence_error.clone();
            if let Some(ref p_err) = local_persistence_err {
                return Err(format!(
                    "Cannot update auto_check: OTA persistence is unavailable ({p_err})."
                ));
            }
            let probe = Self::probe_trust_store(self.trust_store.as_ref(), &self.vault_namespace);
            let probe = self.reconcile_auto_finalizable_tx(&tx, probe)?;
            let vault_corrupted = matches!(probe.state, VaultProbeState::Corrupted(_));
            let vault_pending = matches!(probe.state, VaultProbeState::PendingRecovery(_));
            let vault_key_missing = matches!(probe.state, VaultProbeState::MissingKey(_));
            let existing_auth = Self::anchor_has_mac(&self.updates_dir)
                || Self::ledger_has_mac(&self.updates_dir)
                || probe.floor.is_some()
                || Self::peek_persisted_anchor_authenticated(&self.updates_dir);
            let vault_policy_blocked = matches!(probe.state, VaultProbeState::Unavailable(_))
                && (self.config.require_authenticated_trust_store || existing_auth);
            if vault_corrupted
                || vault_pending
                || vault_key_missing
                || vault_policy_blocked
                || (self.config.require_authenticated_trust_store && probe.mode != "os_vault_hmac")
            {
                let reason = probe
                    .error
                    .clone()
                    .unwrap_or_else(|| "OS credential vault failed live verification.".to_string());
                let mut g = self.runtime.lock().unwrap();
                g.anchor_protection_mode = if matches!(probe.state, VaultProbeState::Unavailable(_))
                {
                    "unauthenticated_local".to_string()
                } else {
                    "vault_corrupted".to_string()
                };
                g.trust_store_backend = probe.backend.clone();
                g.trust_store_error = Some(reason.clone());
                g.vault_auth_unavailable = vault_policy_blocked;
                g.pending_recovery_state = probe
                    .floor
                    .pending_tx()
                    .map(|ptx| ptx.state.as_str().to_string());
                g.pending_recovery_target_generation =
                    probe.floor.pending_tx().map(|ptx| ptx.target_gen);
                if vault_corrupted || vault_key_missing || vault_pending {
                    g.state_corrupted = true;
                    g.recovery_required = true;
                }
                g.phase = "error".to_string();
                g.last_error = Some(reason.clone());
                g.message = format!(
                    "Cannot modify update preferences while trust store is locked: {reason}"
                );
                return Err(g.message.clone());
            }
            let auth_required = probe.key.is_some()
                || existing_auth
                || self.config.require_authenticated_trust_store;
            let (loaded, load_corrupted, load_err) = Self::load_persisted_strict(
                &self.updates_dir,
                false,
                false,
                probe.key.as_ref(),
                &probe.floor,
                auth_required,
            );
            if load_corrupted {
                let reason = load_err.unwrap_or_else(|| {
                    "Update state is corrupted or untrusted and locked fail-closed.".to_string()
                });
                let mut g = self.runtime.lock().unwrap();
                g.state_corrupted = true;
                g.recovery_required = true;
                g.phase = "error".to_string();
                g.last_error = Some(reason.clone());
                g.message = format!(
                    "Cannot modify update preferences while OTA state is corrupted (corrupt file preserved): {reason}"
                );
                return Err(g.message.clone());
            }
            self.sync_runtime_from_valid_reload(&loaded, &probe, auth_required);
            loaded
        };
        next.auto_check = enabled;
        match self.save_persisted_tx(&tx, &next) {
            Ok(used_vault_auth) => {
                if used_vault_auth {
                    next.anchor_authenticated = true;
                }
            }
            Err(err) => {
                let mut g = self.runtime.lock().unwrap();
                self.record_persistence_failure(&mut g, &err);
                return Err(err);
            }
        }
        let mut g = self.runtime.lock().unwrap();
        g.state_corrupted = next.state_corrupted;
        g.recovery_required = next.recovery_required;
        g.persisted = next;
        Ok(self.build_snapshot(&g))
    }

    pub fn defer_update(&self) -> Result<UpdateStatusSnapshot, String> {
        let _guard = OperationGuard::try_acquire(&self.active_op, "defer_update")?;
        let tx_guard = acquire_tx_lock(&self.updates_dir, self.lock_timeout)?;
        let tx = OtaTxContext::from_guard(&tx_guard);
        let (mut next, _) = self.revalidate_and_reload_tx(&tx, "defer update")?;
        let ver = {
            let g = self.runtime.lock().unwrap();
            g.latest_manifest
                .as_ref()
                .map(|m| m.version.clone())
                .or_else(|| next.staged_version.clone())
        };
        if let Some(v) = ver {
            next.deferred_version = Some(v.clone());
            match self.save_persisted_tx(&tx, &next) {
                Ok(used_vault_auth) => {
                    if used_vault_auth {
                        next.anchor_authenticated = true;
                    }
                }
                Err(err) => {
                    let mut g = self.runtime.lock().unwrap();
                    self.record_persistence_failure(&mut g, &err);
                    return Err(err);
                }
            }
            let mut g = self.runtime.lock().unwrap();
            g.persisted = next;
            g.phase = "deferred".to_string();
            g.message = format!("Update {v} deferred until next manual install or restart.");
            return Ok(self.build_snapshot(&g));
        }
        let g = self.runtime.lock().unwrap();
        Ok(self.build_snapshot(&g))
    }

    pub fn cancel_download(&self) {
        self.cancel_flag.store(true, AtomicOrdering::SeqCst);
    }

    pub fn status(&self) -> UpdateStatusSnapshot {
        let g = self.runtime.lock().unwrap();
        self.build_snapshot(&g)
    }

    fn build_snapshot(&self, g: &RuntimeState) -> UpdateStatusSnapshot {
        let avail_ver = g
            .latest_manifest
            .as_ref()
            .map(|m| m.version.clone())
            .or_else(|| g.persisted.staged_version.clone());
        let progress = if g.total_bytes > 0 {
            (g.downloaded_bytes as f64 / g.total_bytes as f64).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let staged_ready = !g.state_corrupted
            && !g.recovery_required
            && !g.vault_auth_unavailable
            && g.pending_recovery_state.is_none()
            && g.anchor_protection_mode != "vault_corrupted"
            && g.persistence_error.is_none()
            && g.persisted.staged_path.as_ref().is_some_and(|p| {
                Self::is_contained_in_dir(Path::new(p), &self.updates_dir.join("staged"))
            })
            && g.persisted.staged_sha256.is_some();

        UpdateStatusSnapshot {
            phase: g.phase.clone(),
            channel: g.persisted.channel.as_str().to_string(),
            auto_check: g.persisted.auto_check,
            installed_version: self.config.installed_version.clone(),
            installed_build: self.config.installed_build,
            rust_engine_version: self.config.installed_engine_version.clone(),
            os: self.config.target_os.clone(),
            arch: self.config.target_arch.clone(),
            has_trusted_key: !self.config.trusted_public_keys.is_empty(),
            available_version: avail_ver,
            available_build: g
                .latest_manifest
                .as_ref()
                .map(|m| m.build_number)
                .or(g.persisted.staged_build),
            available_engine_version: g
                .latest_manifest
                .as_ref()
                .map(|m| m.rust_engine_version.clone()),
            release_notes: g
                .latest_manifest
                .as_ref()
                .map(|m| m.release_notes.clone())
                .unwrap_or_default(),
            critical: g.latest_manifest.as_ref().is_some_and(|m| m.critical),
            asset_file_name: g.latest_asset.as_ref().map(|a| a.file_name.clone()),
            asset_package_kind: g
                .latest_asset
                .as_ref()
                .map(|a| a.package_kind.clone())
                .or_else(|| g.persisted.staged_package_kind.clone()),
            asset_size_bytes: g
                .latest_asset
                .as_ref()
                .map(|a| a.size_bytes)
                .unwrap_or(g.total_bytes),
            downloaded_bytes: g.downloaded_bytes,
            progress_fraction: progress,
            staged_ready,
            deferred_version: g.persisted.deferred_version.clone(),
            last_checked_at_ms: g.persisted.last_checked_at_ms,
            last_error: g.last_error.clone(),
            message: g.message.clone(),
            rollback_available_version: g.persisted.rollback_available_version.clone(),
            pending_install_version: g.persisted.pending_install_version.clone(),
            install_outcome: g.persisted.install_outcome.clone(),
            state_corrupted: g.state_corrupted,
            recovery_required: g.recovery_required,
            persistence_error: g.persistence_error.clone(),
            quarantined_state_files: g.persisted.quarantined_state_files.clone(),
            anchor_protection_mode: g.anchor_protection_mode.clone(),
            trust_store_backend: g.trust_store_backend.clone(),
            trust_store_error: g.trust_store_error.clone(),
            require_authenticated_trust_store: self.config.require_authenticated_trust_store,
            recovery_generation: g.persisted.recovery_generation,
            last_recovery_mode: g.persisted.last_recovery_mode.clone(),
            pending_recovery_state: g.pending_recovery_state.clone(),
            pending_recovery_target_generation: g.pending_recovery_target_generation,
        }
    }

    pub async fn check_for_updates(&self) -> Result<UpdateStatusSnapshot, String> {
        let _guard = OperationGuard::try_acquire(&self.active_op, "check_for_updates")?;

        // Phase 1: Under cross-process `OtaTxLock` (off async worker threads), re-read
        // authoritative state, validate trust store/vault/ledger/anchor, and capture baseline.
        let mgr_p1 = self.clone();
        let (channel, base_recovery_gen) =
            run_with_tx_lock_async(self.updates_dir.clone(), self.lock_timeout, move |tx| {
                let (fresh, _) = mgr_p1.revalidate_and_reload_tx(tx, "check for updates")?;
                let mut g = mgr_p1.runtime.lock().unwrap();
                mgr_p1.ensure_state_trusted(&g, "check for updates")?;
                g.phase = "checking".to_string();
                g.last_error = None;
                g.message = format!("Checking {} channel for updates...", fresh.channel.as_str());
                Ok((fresh.channel, fresh.recovery_generation))
            })
            .await?;

        // Phase 2: Network I/O with NO cross-process lock and NO runtime mutex held across `.await`.
        let url = channel.manifest_url(&self.config.manifest_base_url);
        let bytes = match fetch_manifest_bytes(&url, self.config.allow_insecure_loopback).await {
            Ok(b) => b,
            Err(err) => {
                let mut g = self.runtime.lock().unwrap();
                g.phase = "error".to_string();
                g.last_error = Some(err.clone());
                g.message = format!("Update check failed: {err}");
                return Err(err);
            }
        };

        // Phase 3: Re-acquire `OtaTxLock`, reload authoritative state fresh from disk + vault,
        // verify manifest strictly against the FRESH high-water marks (rejecting concurrent
        // channel/recovery/sequence conflicts), persist, and update cached runtime state.
        let mgr_p3 = self.clone();
        run_with_tx_lock_async(
            self.updates_dir.clone(),
            self.lock_timeout,
            move |tx| {
                let (fresh, _) = mgr_p3.revalidate_and_reload_tx(tx, "check for updates")?;
                if fresh.channel != channel {
                    let err = format!(
                        "Update channel changed concurrently from '{}' to '{}' during check; retry check.",
                        channel.as_str(),
                        fresh.channel.as_str()
                    );
                    let mut g = mgr_p3.runtime.lock().unwrap();
                    g.phase = "idle".to_string();
                    g.last_error = Some(err.clone());
                    g.message = err.clone();
                    return Err(err);
                }
                if fresh.recovery_generation != base_recovery_gen {
                    let err = format!(
                        "OTA state was recovered concurrently (generation {} -> {}) during check; retry check.",
                        base_recovery_gen, fresh.recovery_generation
                    );
                    let mut g = mgr_p3.runtime.lock().unwrap();
                    g.phase = "idle".to_string();
                    g.last_error = Some(err.clone());
                    g.message = err.clone();
                    return Err(err);
                }

                let last_seq = fresh
                    .last_sequence_by_channel
                    .get(channel.as_str())
                    .copied()
                    .unwrap_or(0);
                let last_ver = fresh.last_version_by_channel.get(channel.as_str()).cloned();
                let last_build = fresh
                    .last_build_by_channel
                    .get(channel.as_str())
                    .copied()
                    .unwrap_or(0);
                let now_ms = chrono::Utc::now().timestamp_millis();

                let ctx = ManifestValidationContext {
                    expected_channel: channel,
                    trusted_keys: &mgr_p3.config.trusted_public_keys,
                    revoked_key_ids: &mgr_p3.config.revoked_key_ids,
                    installed_version: &mgr_p3.config.installed_version,
                    installed_build: mgr_p3.config.installed_build,
                    installed_engine_version: &mgr_p3.config.installed_engine_version,
                    last_seen_sequence: last_seq,
                    last_seen_version: last_ver.as_deref(),
                    last_seen_build: Some(last_build),
                    now_ms,
                    allow_insecure_loopback: mgr_p3.config.allow_insecure_loopback,
                    require_asset_signature: mgr_p3.config.require_asset_signature,
                };

                let (manifest, cmp) = match verify_and_decode_manifest_ctx(&bytes, &ctx) {
                    Ok(res) => res,
                    Err(err) => {
                        let mut g = mgr_p3.runtime.lock().unwrap();
                        g.phase = "error".to_string();
                        g.last_error = Some(err.clone());
                        g.message = err.clone();
                        return Err(err);
                    }
                };
                let manifest_key_id = serde_json::from_slice::<EnvelopeFormatPeek>(&bytes)
                    .ok()
                    .and_then(|p| p.key_id)
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());

                if manifest.sequence == last_seq {
                    if let Some(ref prev_ver_str) = last_ver {
                        let prev_v = match parse_semver_strict(prev_ver_str) {
                            Ok(v) => v,
                            Err(e) => {
                                let err = format!(
                                    "Malformed stored anti-replay version '{prev_ver_str}' at sequence {last_seq}: {e}"
                                );
                                let mut g = mgr_p3.runtime.lock().unwrap();
                                g.phase = "error".to_string();
                                g.last_error = Some(err.clone());
                                g.message = err.clone();
                                return Err(err);
                            }
                        };
                        let cand_v = match parse_semver_strict(&manifest.version) {
                            Ok(v) => v,
                            Err(e) => {
                                let err = format!(
                                    "Malformed manifest version '{}' at sequence {}: {e}",
                                    manifest.version, manifest.sequence
                                );
                                let mut g = mgr_p3.runtime.lock().unwrap();
                                g.phase = "error".to_string();
                                g.last_error = Some(err.clone());
                                g.message = err.clone();
                                return Err(err);
                            }
                        };
                        if cmp_version_with_build(&cand_v, manifest.build_number, &prev_v, last_build)
                            == Ordering::Less
                        {
                            let err = format!(
                                "Update manifest replay/substitution detected at sequence {} (version {} build {} < {} build {}).",
                                manifest.sequence, manifest.version, manifest.build_number, prev_ver_str, last_build
                            );
                            let mut g = mgr_p3.runtime.lock().unwrap();
                            g.phase = "error".to_string();
                            g.last_error = Some(err.clone());
                            g.message = err.clone();
                            return Err(err);
                        }
                    } else if manifest.build_number < last_build {
                        let err = format!(
                            "Update manifest build replay/substitution detected at sequence {} (build {} < {}).",
                            manifest.sequence, manifest.build_number, last_build
                        );
                        let mut g = mgr_p3.runtime.lock().unwrap();
                        g.phase = "error".to_string();
                        g.last_error = Some(err.clone());
                        g.message = err.clone();
                        return Err(err);
                    }
                }

                let mut next = fresh;
                next.last_checked_at_ms = next.last_checked_at_ms.max(now_ms);
                next.last_sequence_by_channel
                    .insert(channel.as_str().to_string(), manifest.sequence);
                next.last_version_by_channel
                    .insert(channel.as_str().to_string(), manifest.version.clone());
                next.last_build_by_channel
                    .insert(channel.as_str().to_string(), manifest.build_number);

                if cmp != Ordering::Greater {
                    match mgr_p3.save_persisted_tx(tx, &next) {
                        Ok(used_vault_auth) => {
                            if used_vault_auth {
                                next.anchor_authenticated = true;
                            }
                        }
                        Err(err) => {
                            let mut g = mgr_p3.runtime.lock().unwrap();
                            mgr_p3.record_persistence_failure(&mut g, &err);
                            return Err(err);
                        }
                    }
                    let mut g = mgr_p3.runtime.lock().unwrap();
                    g.persisted = next;
                    g.phase = "up_to_date".to_string();
                    g.latest_manifest = None;
                    g.latest_asset = None;
                    g.last_error = None;
                    g.message = format!(
                        "CELESTIAL Mail {} is up to date on the {} channel.",
                        mgr_p3.config.installed_version,
                        channel.as_str()
                    );
                    return Ok(mgr_p3.build_snapshot(&g));
                }

                let Some(asset) = select_best_asset(
                    &manifest,
                    &mgr_p3.config.target_os,
                    &mgr_p3.config.target_arch,
                    mgr_p3.config.running_as_appimage,
                )
                .cloned() else {
                    let msg = format!(
                        "Update {} is available, but no compatible package exists for {}/{}.",
                        manifest.version, mgr_p3.config.target_os, mgr_p3.config.target_arch
                    );
                    match mgr_p3.save_persisted_tx(tx, &next) {
                        Ok(used_vault_auth) => {
                            if used_vault_auth {
                                next.anchor_authenticated = true;
                            }
                        }
                        Err(err) => {
                            let mut g = mgr_p3.runtime.lock().unwrap();
                            mgr_p3.record_persistence_failure(&mut g, &err);
                            return Err(err);
                        }
                    }
                    let mut g = mgr_p3.runtime.lock().unwrap();
                    g.persisted = next;
                    g.phase = "error".to_string();
                    g.last_error = Some(msg.clone());
                    g.message = msg.clone();
                    return Err(msg);
                };

                match mgr_p3.save_persisted_tx(tx, &next) {
                    Ok(used_vault_auth) => {
                        if used_vault_auth {
                            next.anchor_authenticated = true;
                        }
                    }
                    Err(err) => {
                        let mut g = mgr_p3.runtime.lock().unwrap();
                        mgr_p3.record_persistence_failure(&mut g, &err);
                        return Err(err);
                    }
                }
                let mut g = mgr_p3.runtime.lock().unwrap();
                g.persisted = next;
                g.total_bytes = asset.size_bytes;
                g.latest_manifest = Some(manifest.clone());
                g.latest_manifest_key_id = manifest_key_id;
                g.latest_asset = Some(asset);
                g.last_error = None;
                if g.persisted.deferred_version.as_deref() == Some(manifest.version.as_str()) {
                    g.phase = "deferred".to_string();
                    g.message = format!("Update {} is available (deferred).", manifest.version);
                } else {
                    g.phase = "available".to_string();
                    g.message = format!(
                        "CELESTIAL Mail {} is available on {}.",
                        manifest.version,
                        channel.as_str()
                    );
                }
                Ok(mgr_p3.build_snapshot(&g))
            },
        )
        .await
    }

    fn promote_verified_package(
        &self,
        _tx: &OtaTxContext<'_>,
        part_path: &Path,
        safe_name: &str,
    ) -> Result<PathBuf, String> {
        let safe_name = validate_safe_filename(safe_name)
            .map_err(|e| format!("Refusing unsafe staged update filename: {e}"))?;
        verify_dir_no_reparse(&self.updates_dir)
            .map_err(|e| format!("Refusing unsafe Updates directory during promotion: {e}"))?;
        let staged_dir = self.updates_dir.join("staged");
        ensure_dir_no_reparse(&staged_dir)
            .map_err(|e| format!("Failed verifying staged directory: {e}"))?;
        let backups_dir = self.updates_dir.join("backups");
        ensure_dir_no_reparse(&backups_dir)
            .map_err(|e| format!("Failed verifying backups directory: {e}"))?;
        let dest = staged_dir.join(&safe_name);
        let temp_dest = staged_dir.join(format!(".{safe_name}.promoting"));
        let prev_backup = backups_dir.join(format!("{safe_name}.prev"));

        // Validate every path involved BEFORE modifying, deleting, or renaming anything.
        if temp_dest.exists() || std::fs::symlink_metadata(&temp_dest).is_ok() {
            verify_file_no_reparse(&temp_dest)
                .map_err(|e| format!("Refusing unsafe staged promotion temp path: {e}"))?;
        }
        if dest.exists() || std::fs::symlink_metadata(&dest).is_ok() {
            verify_file_no_reparse(&dest)
                .map_err(|e| format!("Refusing unsafe staged destination path: {e}"))?;
        }
        if prev_backup.exists() || std::fs::symlink_metadata(&prev_backup).is_ok() {
            verify_file_no_reparse(&prev_backup)
                .map_err(|e| format!("Refusing unsafe staged backup path: {e}"))?;
        }
        verify_file_no_reparse(part_path)
            .map_err(|e| format!("Refusing unsafe download file for promotion: {e}"))?;

        if temp_dest.exists() || std::fs::symlink_metadata(&temp_dest).is_ok() {
            std::fs::remove_file(&temp_dest)
                .map_err(|e| format!("Failed clearing stale staged promotion temp file: {e}"))?;
        }
        std::fs::rename(part_path, &temp_dest)
            .map_err(|e| format!("Failed moving verified download into staged area: {e}"))?;

        let had_existing = std::fs::symlink_metadata(&dest).is_ok();
        if had_existing {
            if let Err(e) =
                verify_dir_no_reparse(&backups_dir).and_then(|()| verify_file_no_reparse(&dest))
            {
                let _ = std::fs::rename(&temp_dest, part_path);
                return Err(format!(
                    "Refusing unsafe destination or backups directory during promotion: {e}"
                ));
            }
            if std::fs::symlink_metadata(&prev_backup).is_ok() {
                if let Err(e) = verify_file_no_reparse(&prev_backup) {
                    let _ = std::fs::rename(&temp_dest, part_path);
                    return Err(format!("Refusing unsafe staged backup path: {e}"));
                }
                if let Err(e) = std::fs::remove_file(&prev_backup) {
                    let _ = std::fs::rename(&temp_dest, part_path);
                    return Err(format!(
                        "Failed replacing previous staged backup (previous package preserved): {e}"
                    ));
                }
            }
            if let Err(e) = std::fs::rename(&dest, &prev_backup) {
                let _ = std::fs::rename(&temp_dest, part_path);
                return Err(format!(
                    "Failed backing up previous staged update (previous package preserved): {e}"
                ));
            }
            sync_parent_dir(&backups_dir)?;
        }

        if let Err(e) = std::fs::rename(&temp_dest, &dest) {
            if had_existing
                && verify_dir_no_reparse(&backups_dir).is_ok()
                && std::fs::symlink_metadata(&prev_backup).is_ok()
                && verify_file_no_reparse(&prev_backup).is_ok()
            {
                let _ = std::fs::rename(&prev_backup, &dest);
            }
            let _ = std::fs::rename(&temp_dest, part_path);
            return Err(format!(
                "Failed promoting verified update package (previous package preserved): {e}"
            ));
        }
        sync_parent_dir(&staged_dir)?;

        if std::fs::symlink_metadata(&prev_backup).is_ok() {
            verify_dir_no_reparse(&backups_dir)
                .map_err(|e| format!("Refusing unsafe backups directory during cleanup: {e}"))?;
            verify_file_no_reparse(&prev_backup)
                .map_err(|e| format!("Refusing unsafe backup file during cleanup: {e}"))?;
            let _ = std::fs::remove_file(&prev_backup);
            let _ = sync_parent_dir(&backups_dir);
        }
        Ok(dest)
    }

    pub async fn download_and_verify(&self) -> Result<UpdateStatusSnapshot, String> {
        let _guard = OperationGuard::try_acquire(&self.active_op, "download_and_verify")?;
        // Reset cancel_flag BEFORE acquiring DownloadLease or running Phase 2 so a cancel_download()
        // called during lock acquisition / revalidation is never overwritten by a late reset.
        self.cancel_flag.store(false, AtomicOrdering::SeqCst);

        // Fail fast before taking the download lease if startup already failed closed.
        if let Some(p_err) = self.runtime.lock().unwrap().persistence_error.clone() {
            return Err(format!(
                "Cannot download updates: OTA persistence is unavailable ({p_err})."
            ));
        }

        // Acquire cross-process `OtaDownloadLock` (rank 2) on a dedicated owner thread so
        // concurrent processes cannot clobber `downloads/<name>.part` while NEVER blocking
        // `OtaTxLock` callers (settings, recovery, install checks) or Tokio worker threads.
        let dl_lease = DownloadLease::try_acquire(
            self.updates_dir.clone(),
            DEFAULT_DOWNLOAD_LOCK_TIMEOUT.min(self.lock_timeout),
        )
        .await?;

        // Phase 2: Under `OtaTxLock` (rank 3), revalidate trust state and capture fresh baseline.
        let mgr_p2 = self.clone();
        let (
            manifest,
            manifest_key_id,
            asset,
            saved_etag,
            allow_resume,
            base_recovery_gen,
            base_channel,
        ) = run_with_tx_lock_async(self.updates_dir.clone(), self.lock_timeout, move |tx| {
            let (fresh, _) = mgr_p2.revalidate_and_reload_tx(tx, "download updates")?;
            if let Some(ref pend) = fresh.pending_install_version {
                return Err(format!(
                    "Cannot download update while installation of {pend} is already scheduled."
                ));
            }
            if let Some(rec) = read_install_status(&mgr_p2.updates_dir) {
                if rec.state == "scheduled" {
                    return Err(format!(
                        "Cannot download update while installation of {} is already scheduled.",
                        rec.target_version
                    ));
                }
            }
            let (m, mk, a) = {
                let g = mgr_p2.runtime.lock().unwrap();
                mgr_p2.ensure_state_trusted(&g, "download updates")?;
                let Some(m) = g.latest_manifest.clone() else {
                    return Err(
                        "No update available to download. Check for updates first.".to_string()
                    );
                };
                let mk = g.latest_manifest_key_id.clone();
                let Some(a) = g.latest_asset.clone() else {
                    return Err("No matching update package for this platform.".to_string());
                };
                (m, mk, a)
            };
            let now_ms = chrono::Utc::now().timestamp_millis();
            validate_manifest_against_fresh_state(&m, &fresh, fresh.channel, now_ms)?;
            let expected_sha_lower = a.sha256.trim().to_ascii_lowercase();
            let same_partial = fresh.partial_file_name.as_deref() == Some(a.file_name.as_str())
                && fresh.partial_sha256.as_deref() == Some(expected_sha_lower.as_str());
            let etag = if same_partial {
                fresh.partial_etag.clone()
            } else {
                None
            };
            let mut g = mgr_p2.runtime.lock().unwrap();
            g.phase = "downloading".to_string();
            g.last_error = None;
            g.total_bytes = a.size_bytes;
            g.message = format!("Downloading {}...", a.file_name);
            Ok((
                m,
                mk,
                a,
                etag,
                same_partial,
                fresh.recovery_generation,
                fresh.channel,
            ))
        })
        .await?;

        let safe_name = validate_safe_filename(&asset.file_name)?;
        let expected_sha = asset.sha256.trim().to_ascii_lowercase();
        let part_path = self
            .updates_dir
            .join("downloads")
            .join(format!("{safe_name}.part"));

        if part_path.exists() || std::fs::symlink_metadata(&part_path).is_ok() {
            if let Err(e) = verify_file_no_reparse(&part_path) {
                dl_lease.release();
                return Err(format!(
                    "Refusing symlink, reparse point, or non-regular partial download file: {e}"
                ));
            }
        }
        if !allow_resume && part_path.exists() {
            let _ = std::fs::remove_file(&part_path);
        }

        let rt_prog = self.runtime.clone();
        let mgr_for_etag = self.clone();
        let asset_name_for_etag = asset.file_name.clone();
        let expected_sha_for_etag = expected_sha.clone();

        // Phase 3: Network download holding only OperationGuard (rank 1) + DownloadLease (rank 2).
        // `on_strong_etag` runs asynchronously via `run_with_tx_lock_async` (`spawn_blocking`)
        // so it works identically on multi_thread and current_thread Tokio runtimes without
        // blocking any async worker thread.
        let dl_res = download_file_resumable_with_async_etag(
            &asset.url,
            &part_path,
            asset.size_bytes,
            saved_etag.as_deref(),
            allow_resume,
            self.config.allow_insecure_loopback,
            Some(&self.cancel_flag),
            |etag_s| {
                let mgr_cb = mgr_for_etag.clone();
                let name_cb = asset_name_for_etag.clone();
                let sha_cb = expected_sha_for_etag.clone();
                let updates_dir_cb = mgr_for_etag.updates_dir.clone();
                let timeout_cb = mgr_for_etag.lock_timeout;
                async move {
                    run_with_tx_lock_async(updates_dir_cb, timeout_cb, move |tx| {
                        let (mut next, _) =
                            mgr_cb.revalidate_and_reload_tx(tx, "record download ETag")?;
                        if next.recovery_generation != base_recovery_gen
                            || next.channel != base_channel
                            || next.pending_install_version.is_some()
                            || read_install_status(&mgr_cb.updates_dir)
                                .is_some_and(|rec| rec.state == "scheduled")
                        {
                            return Err(
                                "OTA state changed concurrently during download; aborting ETag persistence."
                                    .to_string(),
                            );
                        }
                        next.partial_etag = Some(etag_s);
                        next.partial_file_name = Some(name_cb);
                        next.partial_sha256 = Some(sha_cb);
                        match mgr_cb.save_persisted_tx(tx, &next) {
                            Ok(used_vault_auth) => {
                                if used_vault_auth {
                                    next.anchor_authenticated = true;
                                }
                                let mut g = mgr_cb.runtime.lock().unwrap();
                                g.persisted = next;
                                Ok(())
                            }
                            Err(err) => {
                                let mut g = mgr_cb.runtime.lock().unwrap();
                                mgr_cb.record_persistence_failure(&mut g, &err);
                                Err(err)
                            }
                        }
                    })
                    .await
                }
            },
            |done, total| {
                if let Ok(mut g) = rt_prog.lock() {
                    g.downloaded_bytes = done;
                    if let Some(t) = total {
                        g.total_bytes = t;
                    }
                }
            },
        )
        .await;

        // Phase 4: Under `OtaTxLock` (rank 3), verify checksum/signature, promote atomically,
        // and persist metadata against freshly reloaded authoritative state.
        let mgr_p4 = self.clone();
        let part_path_p4 = part_path.clone();
        let safe_name_p4 = safe_name.clone();
        let expected_sha_p4 = expected_sha.clone();
        let outcome_res = run_with_tx_lock_async(
            self.updates_dir.clone(),
            self.lock_timeout,
            move |tx| {
                let outcome = match dl_res {
                    Ok(o) => o,
                    Err(err) => {
                        let reloaded = mgr_p4.revalidate_and_reload_tx(tx, "record download state");
                        if err == "OTA_CANCELLED" {
                            if let Ok((mut next, _)) = reloaded {
                                if next.recovery_generation == base_recovery_gen
                                    && next.channel == base_channel
                                {
                                    next.partial_file_name = Some(asset.file_name.clone());
                                    next.partial_sha256 = Some(expected_sha_p4.clone());
                                    match mgr_p4.save_persisted_tx(tx, &next) {
                                        Ok(used_vault_auth) => {
                                            if used_vault_auth {
                                                next.anchor_authenticated = true;
                                            }
                                        }
                                        Err(pe) => {
                                            let mut g = mgr_p4.runtime.lock().unwrap();
                                            mgr_p4.record_persistence_failure(&mut g, &pe);
                                            return Err(pe);
                                        }
                                    }
                                    let mut g = mgr_p4.runtime.lock().unwrap();
                                    g.persisted = next;
                                    g.phase = "available".to_string();
                                    g.message =
                                        "Download paused. You can resume anytime.".to_string();
                                    return Ok(mgr_p4.build_snapshot(&g));
                                }
                            }
                            let mut g = mgr_p4.runtime.lock().unwrap();
                            g.phase = "available".to_string();
                            g.message = "Download paused. You can resume anytime.".to_string();
                            return Ok(mgr_p4.build_snapshot(&g));
                        }
                        if let Ok((mut next, _)) = reloaded {
                            if next.recovery_generation == base_recovery_gen
                                && next.channel == base_channel
                            {
                                next.partial_file_name = Some(asset.file_name.clone());
                                next.partial_sha256 = Some(expected_sha_p4.clone());
                                match mgr_p4.save_persisted_tx(tx, &next) {
                                    Ok(used_vault_auth) => {
                                        if used_vault_auth {
                                            next.anchor_authenticated = true;
                                        }
                                    }
                                    Err(pe) => {
                                        let mut g = mgr_p4.runtime.lock().unwrap();
                                        mgr_p4.record_persistence_failure(&mut g, &pe);
                                        return Err(format!(
                                            "{err} (additionally failed saving state: {pe})"
                                        ));
                                    }
                                }
                                let mut g = mgr_p4.runtime.lock().unwrap();
                                g.persisted = next;
                                g.phase = "error".to_string();
                                g.last_error = Some(err.clone());
                                g.message = format!("Download failed: {err}");
                                return Err(err);
                            }
                        }
                        let mut g = mgr_p4.runtime.lock().unwrap();
                        g.phase = "error".to_string();
                        g.last_error = Some(err.clone());
                        g.message = format!("Download failed: {err}");
                        return Err(err);
                    }
                };

                let (mut next, _) =
                    mgr_p4.revalidate_and_reload_tx(tx, "stage verified update")?;
                if next.recovery_generation != base_recovery_gen || next.channel != base_channel {
                    let _ = std::fs::remove_file(&part_path_p4);
                    return Err(
                        "OTA state or channel changed concurrently during download; downloaded package discarded."
                            .to_string(),
                    );
                }
                if let Some(ref pend) = next.pending_install_version {
                    let _ = std::fs::remove_file(&part_path_p4);
                    return Err(format!(
                        "Refusing to overwrite staged package while installation of {pend} is scheduled."
                    ));
                }
                if let Some(rec) = read_install_status(&mgr_p4.updates_dir) {
                    if rec.state == "scheduled" {
                        let _ = std::fs::remove_file(&part_path_p4);
                        return Err(format!(
                            "Refusing to overwrite staged package while installation of {} is scheduled.",
                            rec.target_version
                        ));
                    }
                }
                let now_p4 = chrono::Utc::now().timestamp_millis();
                if let Err(err) =
                    validate_manifest_against_fresh_state(&manifest, &next, base_channel, now_p4)
                {
                    let _ = std::fs::remove_file(&part_path_p4);
                    return Err(err);
                }

                next.partial_etag = outcome.etag;
                next.partial_file_name = Some(asset.file_name.clone());
                next.partial_sha256 = Some(expected_sha_p4.clone());
                match mgr_p4.save_persisted_tx(tx, &next) {
                    Ok(used_vault_auth) => {
                        if used_vault_auth {
                            next.anchor_authenticated = true;
                        }
                    }
                    Err(err) => {
                        let mut g = mgr_p4.runtime.lock().unwrap();
                        mgr_p4.record_persistence_failure(&mut g, &err);
                        return Err(err);
                    }
                }
                {
                    let mut g = mgr_p4.runtime.lock().unwrap();
                    g.persisted = next.clone();
                    g.phase = "verifying".to_string();
                    g.message = format!(
                        "Verifying SHA-256 and signature for {}...",
                        asset.file_name
                    );
                }

                let (actual_sha_hex, actual_size) = match sha256_file_hex(&part_path_p4) {
                    Ok(res) => res,
                    Err(err) => {
                        let _ = std::fs::remove_file(&part_path_p4);
                        let mut g = mgr_p4.runtime.lock().unwrap();
                        g.phase = "error".to_string();
                        g.last_error = Some(err.clone());
                        g.message = err.clone();
                        return Err(err);
                    }
                };

                if !constant_time_eq(actual_sha_hex.as_bytes(), expected_sha_p4.as_bytes())
                    || actual_size != asset.size_bytes
                {
                    let _ = std::fs::remove_file(&part_path_p4);
                    let err = format!(
                        "Update package verification failed for '{}' (expected SHA-256 {}, got {}). Package rejected and deleted.",
                        asset.file_name, expected_sha_p4, actual_sha_hex
                    );
                    next.partial_etag = None;
                    next.partial_file_name = None;
                    next.partial_sha256 = None;
                    match mgr_p4.save_persisted_tx(tx, &next) {
                        Ok(used_vault_auth) => {
                            if used_vault_auth {
                                next.anchor_authenticated = true;
                            }
                        }
                        Err(pe) => {
                            let mut g = mgr_p4.runtime.lock().unwrap();
                            mgr_p4.record_persistence_failure(&mut g, &pe);
                            return Err(format!("{err} (additionally failed saving state: {pe})"));
                        }
                    }
                    let mut g = mgr_p4.runtime.lock().unwrap();
                    g.persisted = next;
                    g.downloaded_bytes = 0;
                    g.phase = "error".to_string();
                    g.last_error = Some(err.clone());
                    g.message = err.clone();
                    return Err(err);
                }

                let mut staged_sig_to_store: Option<String> = None;
                let mut staged_kid_to_store: Option<String> = None;
                if let Some(ref sig_hex) = asset.signature_hex {
                    if !sig_hex.trim().is_empty() {
                        let digest_bytes = hex::decode(&actual_sha_hex)
                            .map_err(|e| format!("Internal digest decode error: {e}"))?;
                        if let Err(e) = verify_asset_signature_bound_to_key(
                            &mgr_p4.config.trusted_public_keys,
                            &mgr_p4.config.revoked_key_ids,
                            manifest_key_id.as_deref(),
                            &digest_bytes,
                            sig_hex,
                        ) {
                            let _ = std::fs::remove_file(&part_path_p4);
                            let err = format!(
                                "Asset Ed25519 signature verification failed for '{}': {e} Package deleted.",
                                asset.file_name
                            );
                            next.partial_etag = None;
                            next.partial_file_name = None;
                            next.partial_sha256 = None;
                            if let Err(pe) = mgr_p4.save_persisted_tx(tx, &next) {
                                let mut g = mgr_p4.runtime.lock().unwrap();
                                mgr_p4.record_persistence_failure(&mut g, &pe);
                                return Err(format!("{err} (additionally failed saving state: {pe})"));
                            }
                            let mut g = mgr_p4.runtime.lock().unwrap();
                            g.persisted = next;
                            g.downloaded_bytes = 0;
                            g.phase = "error".to_string();
                            g.last_error = Some(err.clone());
                            g.message = err.clone();
                            return Err(err);
                        }
                        staged_sig_to_store = Some(sig_hex.trim().to_ascii_lowercase());
                        staged_kid_to_store = manifest_key_id.clone();
                    } else if mgr_p4.config.require_asset_signature {
                        let _ = std::fs::remove_file(&part_path_p4);
                        let err = format!(
                            "Missing required detached Ed25519 signature for '{}'.",
                            asset.file_name
                        );
                        next.partial_etag = None;
                        next.partial_file_name = None;
                        next.partial_sha256 = None;
                        if let Err(pe) = mgr_p4.save_persisted_tx(tx, &next) {
                            let mut g = mgr_p4.runtime.lock().unwrap();
                            mgr_p4.record_persistence_failure(&mut g, &pe);
                            return Err(format!("{err} (additionally failed saving state: {pe})"));
                        }
                        let mut g = mgr_p4.runtime.lock().unwrap();
                        g.persisted = next;
                        g.downloaded_bytes = 0;
                        g.phase = "error".to_string();
                        g.last_error = Some(err.clone());
                        g.message = err.clone();
                        return Err(err);
                    }
                } else if mgr_p4.config.require_asset_signature {
                    let _ = std::fs::remove_file(&part_path_p4);
                    let err = format!(
                        "Missing required detached Ed25519 signature for '{}'.",
                        asset.file_name
                    );
                    next.partial_etag = None;
                    next.partial_file_name = None;
                    next.partial_sha256 = None;
                    if let Err(pe) = mgr_p4.save_persisted_tx(tx, &next) {
                        let mut g = mgr_p4.runtime.lock().unwrap();
                        mgr_p4.record_persistence_failure(&mut g, &pe);
                        return Err(format!("{err} (additionally failed saving state: {pe})"));
                    }
                    let mut g = mgr_p4.runtime.lock().unwrap();
                    g.persisted = next;
                    g.downloaded_bytes = 0;
                    g.phase = "error".to_string();
                    g.last_error = Some(err.clone());
                    g.message = err.clone();
                    return Err(err);
                }

                let staged_path = mgr_p4.promote_verified_package(tx, &part_path_p4, &safe_name_p4)?;

                next.partial_etag = None;
                next.partial_file_name = None;
                next.partial_sha256 = None;
                next.staged_version = Some(manifest.version.clone());
                next.staged_build = Some(manifest.build_number);
                next.staged_sequence = Some(manifest.sequence);
                next.staged_path = Some(staged_path.to_string_lossy().to_string());
                next.staged_sha256 = Some(actual_sha_hex);
                next.staged_package_kind = Some(asset.package_kind.clone());
                next.staged_signature_hex = staged_sig_to_store;
                next.staged_key_id = staged_kid_to_store;
                match mgr_p4.save_persisted_tx(tx, &next) {
                    Ok(used_vault_auth) => {
                        if used_vault_auth {
                            next.anchor_authenticated = true;
                        }
                    }
                    Err(err) => {
                        let mut g = mgr_p4.runtime.lock().unwrap();
                        mgr_p4.record_persistence_failure(&mut g, &err);
                        return Err(err);
                    }
                }
                let mut g = mgr_p4.runtime.lock().unwrap();
                g.persisted = next;
                g.downloaded_bytes = actual_size;
                g.total_bytes = actual_size;
                g.phase = "ready_to_install".to_string();
                g.last_error = None;
                g.message = format!(
                    "Update {} verified and staged. Install and restart when convenient.",
                    manifest.version
                );
                Ok(mgr_p4.build_snapshot(&g))
            },
        )
        .await;
        dl_lease.release();
        outcome_res
    }

    pub fn install_staged_update(&self, restart_after: bool) -> Result<String, String> {
        self.install_staged_update_with_launcher(restart_after, launch_verified_install)
    }

    fn install_staged_update_with_launcher<F>(
        &self,
        restart_after: bool,
        launcher: F,
    ) -> Result<String, String>
    where
        F: FnOnce(&InstallPlan, &Path) -> Result<String, String>,
    {
        let _guard = OperationGuard::try_acquire(&self.active_op, "install_staged_update")?;
        // Hold cross-process `OtaTxLock` (rank 3) across the entire final trust check,
        // duplicate-install check, staged-package integrity verification, installer handoff,
        // and `pending_install_*` state persistence.
        let tx_guard = acquire_tx_lock(&self.updates_dir, self.lock_timeout)?;
        let tx = OtaTxContext::from_guard(&tx_guard);

        let (mut next, probe) = self.revalidate_and_reload_tx(&tx, "install update")?;

        // Reject duplicate installations across both threads and separate processes.
        if let Some(ref pend) = next.pending_install_version {
            return Err(format!(
                "An update installation to {pend} is already scheduled. Restart to finish installation before starting another install."
            ));
        }
        if let Some(rec) = read_install_status(&self.updates_dir) {
            if rec.state == "scheduled" {
                return Err(format!(
                    "An update installation to {} is already scheduled (install_status.json). Restart to finish installation before starting another install.",
                    rec.target_version
                ));
            }
        }

        let (Some(ver), Some(path), Some(sha), Some(kind)) = (
            next.staged_version.clone(),
            next.staged_path.clone(),
            next.staged_sha256.clone(),
            next.staged_package_kind.clone(),
        ) else {
            return Err("No verified update package is staged for installation.".to_string());
        };
        let staged_build = next.staged_build.ok_or_else(|| {
            "Staged update metadata is missing required build number (staged_build); refusing installation."
                .to_string()
        })?;
        let staged_sequence = next.staged_sequence.ok_or_else(|| {
            "Staged update metadata is missing required sequence (staged_sequence); refusing installation."
                .to_string()
        })?;
        let staged_path = PathBuf::from(&path);
        if !Self::is_contained_in_dir(&staged_path, &self.updates_dir.join("staged")) {
            return Err(
                "Refusing to install package outside the verified Updates/staged directory."
                    .to_string(),
            );
        }
        validate_install_compatibility(&self.config.target_os, &kind)?;
        validate_staged_update_anti_rollback(
            next.channel,
            &ver,
            staged_build,
            staged_sequence,
            &self.config.installed_version,
            self.config.installed_build,
            &next,
            &probe.floor,
        )?;
        // Verify exact staged package digest immediately before handoff under `OtaTxLock`.
        verify_staged_package(&staged_path, &sha)?;
        // Re-verify detached Ed25519 asset signature bound to its signing key_id when present
        // or when `require_asset_signature` is enabled.
        match next.staged_signature_hex.as_deref().map(str::trim) {
            Some(sig_hex) if !sig_hex.is_empty() => {
                let digest_bytes = hex::decode(sha.trim())
                    .map_err(|e| format!("Staged SHA-256 decode error: {e}"))?;
                verify_asset_signature_bound_to_key(
                    &self.config.trusted_public_keys,
                    &self.config.revoked_key_ids,
                    next.staged_key_id.as_deref(),
                    &digest_bytes,
                    sig_hex,
                )
                .map_err(|e| {
                    format!("Staged update package failed pre-install Ed25519 signature check: {e}")
                })?;
            }
            _ if self.config.require_asset_signature => {
                return Err(
                    "Staged update package is missing required detached Ed25519 signature; refusing installation."
                        .to_string(),
                );
            }
            _ => {}
        }

        let plan = InstallPlan {
            staged_path,
            package_kind: kind,
            expected_sha256: sha,
            version: ver,
            build_number: staged_build,
            restart_after,
        };

        let result = launcher(&plan, &self.updates_dir);
        match result {
            Ok(msg) => {
                if self.config.target_os == "windows" || plan.package_kind == "appimage" {
                    next.pending_install_version = Some(plan.version.clone());
                    next.pending_install_build = Some(plan.build_number);
                    next.pending_install_previous_version =
                        Some(self.config.installed_version.clone());
                    next.pending_install_started_at_ms = chrono::Utc::now().timestamp_millis();
                    next.rollback_available_version = Some(self.config.installed_version.clone());
                    next.install_outcome = Some("scheduled".to_string());
                    match self.save_persisted_tx(&tx, &next) {
                        Ok(used_vault_auth) => {
                            if used_vault_auth {
                                next.anchor_authenticated = true;
                            }
                        }
                        Err(err) => {
                            let mut g = self.runtime.lock().unwrap();
                            self.record_persistence_failure(&mut g, &err);
                            return Err(err);
                        }
                    }
                    let mut g = self.runtime.lock().unwrap();
                    g.persisted = next;
                    g.phase = "scheduled".to_string();
                    g.message = msg.clone();
                    g.last_error = None;
                } else {
                    match self.save_persisted_tx(&tx, &next) {
                        Ok(used_vault_auth) => {
                            if used_vault_auth {
                                next.anchor_authenticated = true;
                            }
                        }
                        Err(err) => {
                            let mut g = self.runtime.lock().unwrap();
                            self.record_persistence_failure(&mut g, &err);
                            return Err(err);
                        }
                    }
                    let mut g = self.runtime.lock().unwrap();
                    g.persisted = next;
                    g.phase = "ready_to_install".to_string();
                    g.message = msg.clone();
                    g.last_error = None;
                }
                Ok(msg)
            }
            Err(err) => {
                next.install_outcome = Some("failed".to_string());
                match self.save_persisted_tx(&tx, &next) {
                    Ok(used_vault_auth) => {
                        if used_vault_auth {
                            next.anchor_authenticated = true;
                        }
                    }
                    Err(pe) => {
                        let mut g = self.runtime.lock().unwrap();
                        self.record_persistence_failure(&mut g, &pe);
                        return Err(format!("{err} (additionally failed saving state: {pe})"));
                    }
                }
                let mut g = self.runtime.lock().unwrap();
                g.persisted = next;
                g.phase = "install_failed".to_string();
                g.last_error = Some(err.clone());
                g.message = format!("Install failed: {err}");
                Err(err)
            }
        }
    }
}

#[cfg(test)]
mod concurrency_unit_tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[derive(Default)]
    struct MemTrustStore {
        keys: Mutex<HashMap<String, [u8; 32]>>,
        floors: Mutex<HashMap<String, String>>,
    }

    impl AnchorTrustStore for MemTrustStore {
        fn mode_label(&self) -> &'static str {
            "os_vault_hmac"
        }
        fn load_key(&self, ns: &str) -> Result<Option<[u8; 32]>, String> {
            Ok(self.keys.lock().unwrap().get(ns).copied())
        }
        fn store_key(&self, ns: &str, key: &[u8; 32]) -> Result<(), String> {
            self.keys.lock().unwrap().insert(ns.to_string(), *key);
            Ok(())
        }
        fn load_floor(&self, ns: &str) -> Result<Option<String>, String> {
            Ok(self.floors.lock().unwrap().get(ns).cloned())
        }
        fn store_floor(&self, ns: &str, floor_json: &str) -> Result<(), String> {
            self.floors
                .lock()
                .unwrap()
                .insert(ns.to_string(), floor_json.to_string());
            Ok(())
        }
    }

    fn temp_storage(label: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "celestial-ota-unit-{label}-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(p.join("Updates").join("staged")).unwrap();
        p
    }

    fn test_config() -> UpdateManagerConfig {
        UpdateManagerConfig {
            manifest_base_url: "https://example.com/updates".to_string(),
            trusted_public_keys: vec![],
            revoked_key_ids: vec![],
            installed_version: "2.0.0".to_string(),
            installed_build: 1,
            installed_engine_version: "0.1.0".to_string(),
            target_os: "windows".to_string(),
            target_arch: "x64".to_string(),
            running_as_appimage: false,
            allow_insecure_loopback: true,
            require_asset_signature: false,
            require_authenticated_trust_store: false,
        }
    }

    fn seed_staged_package(storage: &Path, store: &Arc<MemTrustStore>) -> (PathBuf, String) {
        let updates = storage.join("Updates");
        let pkg_path = updates.join("staged").join("CelestialMail-Setup-2.1.0.exe");
        let payload = b"verified-installer-payload-bytes-v210";
        std::fs::write(&pkg_path, payload).unwrap();
        let sha = hex::encode(sha256_bytes(payload));
        let mgr =
            UpdateManager::try_with_config_and_trust_store(storage, test_config(), store.clone())
                .unwrap();
        let tx_guard = acquire_tx_lock(&updates, DEFAULT_TX_LOCK_TIMEOUT).unwrap();
        let tx = OtaTxContext::from_guard(&tx_guard);
        let state = PersistedUpdateState {
            channel: UpdateChannel::Stable,
            auto_check: true,
            staged_version: Some("2.1.0".to_string()),
            staged_build: Some(2),
            staged_sequence: Some(1),
            staged_path: Some(pkg_path.to_string_lossy().to_string()),
            staged_sha256: Some(sha.clone()),
            staged_package_kind: Some("inno_installer".to_string()),
            ..Default::default()
        };
        mgr.save_persisted_tx(&tx, &state).unwrap();
        (pkg_path, sha)
    }

    #[test]
    fn duplicate_install_serialized_across_two_managers_and_launcher_failures_preserve_state() {
        let storage = temp_storage("dup-install");
        let store = Arc::new(MemTrustStore::default());
        let (pkg_path, sha) = seed_staged_package(&storage, &store);

        let m1 = Arc::new(
            UpdateManager::try_with_config_and_trust_store(&storage, test_config(), store.clone())
                .unwrap(),
        );
        let m2 = Arc::new(
            UpdateManager::try_with_config_and_trust_store(&storage, test_config(), store.clone())
                .unwrap(),
        );

        // 1. Launcher failure must NOT corrupt state or delete staged package, and leaves install retryable.
        let fail_res = m1.install_staged_update_with_launcher(false, |_plan, _dir| {
            Err("simulated installer spawn failure".to_string())
        });
        assert!(fail_res.is_err());
        assert!(pkg_path.is_file());
        assert_eq!(m1.status().phase, "install_failed");
        assert!(m1.status().pending_install_version.is_none());

        // 2. Concurrent install attempts across two independent managers: EXACTLY ONE launches!
        let launch_count = Arc::new(AtomicUsize::new(0));
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let lc1 = launch_count.clone();
        let lc2 = launch_count.clone();
        let b1 = barrier.clone();
        let b2 = barrier.clone();
        let sha_exp = sha.clone();
        let sha_exp2 = sha;

        let t1 = std::thread::spawn(move || {
            b1.wait();
            m1.install_staged_update_with_launcher(false, move |plan, _dir| {
                assert_eq!(plan.expected_sha256, sha_exp);
                lc1.fetch_add(1, AtomicOrdering::SeqCst);
                std::thread::sleep(Duration::from_millis(80));
                Ok("scheduled-1".to_string())
            })
        });
        let t2 = std::thread::spawn(move || {
            b2.wait();
            m2.install_staged_update_with_launcher(false, move |plan, _dir| {
                assert_eq!(plan.expected_sha256, sha_exp2);
                lc2.fetch_add(1, AtomicOrdering::SeqCst);
                std::thread::sleep(Duration::from_millis(80));
                Ok("scheduled-2".to_string())
            })
        });

        let r1 = t1.join().unwrap();
        let r2 = t2.join().unwrap();
        let ok_count = usize::from(r1.is_ok()) + usize::from(r2.is_ok());
        assert_eq!(ok_count, 1, "r1={r1:?} r2={r2:?}");
        let loser_err = r1.err().or_else(|| r2.err()).unwrap();
        assert!(
            loser_err.contains("already scheduled"),
            "expected duplicate install rejection, got: {loser_err}"
        );
        assert_eq!(launch_count.load(AtomicOrdering::SeqCst), 1);

        let _ = std::fs::remove_dir_all(&storage);
    }

    #[test]
    fn install_rejects_tampered_staged_package_before_invoking_launcher() {
        let storage = temp_storage("tampered-install");
        let store = Arc::new(MemTrustStore::default());
        let (pkg_path, _sha) = seed_staged_package(&storage, &store);

        // Initialize manager while staged package is still valid, THEN tamper with it right
        // before `install_staged_update_with_launcher` to test pre-launch TOCTOU detection.
        let mgr =
            UpdateManager::try_with_config_and_trust_store(&storage, test_config(), store).unwrap();
        assert!(mgr.status().staged_ready);

        // Tamper with staged package bytes before install_staged_update runs.
        std::fs::write(&pkg_path, b"evil-substituted-installer").unwrap();

        let invoked = AtomicBool::new(false);
        let err = mgr
            .install_staged_update_with_launcher(false, |_plan, _dir| {
                invoked.store(true, AtomicOrdering::SeqCst);
                Ok("should never run".to_string())
            })
            .expect_err("tampered staged package must be rejected");
        assert!(err.contains("SHA-256"), "unexpected error: {err}");
        assert!(!invoked.load(AtomicOrdering::SeqCst));

        let _ = std::fs::remove_dir_all(&storage);
    }

    #[test]
    fn windows_install_binds_immutable_snapshot_and_rejects_duplicate_status() {
        let storage = temp_storage("status-dup");
        let store = Arc::new(MemTrustStore::default());
        let (_pkg_path, sha) = seed_staged_package(&storage, &store);
        let updates = storage.join("Updates");

        // Pre-seed install_status.json with `scheduled` (simulating process crash right after
        // helper spawn and before state.json update).
        crate::updates::installer::write_install_status(
            &updates,
            &crate::updates::installer::InstallStatusRecord {
                state: "scheduled".to_string(),
                target_version: "2.1.0".to_string(),
                target_build: 2,
                exit_code: None,
                error: None,
                restart_error: None,
                timestamp_ms: chrono::Utc::now().timestamp_millis(),
            },
        )
        .unwrap();

        let mgr =
            UpdateManager::try_with_config_and_trust_store(&storage, test_config(), store).unwrap();
        let invoked = AtomicBool::new(false);
        let err = mgr
            .install_staged_update_with_launcher(false, |_plan, _dir| {
                invoked.store(true, AtomicOrdering::SeqCst);
                Ok("should never run".to_string())
            })
            .expect_err("existing scheduled install_status.json must block duplicate install");
        assert!(err.contains("already scheduled"), "unexpected error: {err}");
        assert!(!invoked.load(AtomicOrdering::SeqCst));

        // Verify Windows updater script cleans up pending_install snapshot ONLY inside pending_install\.
        let snap_path = updates.join("pending_install").join("pkg-abc123.exe");
        let script = crate::updates::installer::build_windows_updater_script(
            1234,
            &snap_path,
            &sha,
            Path::new(r"C:\Program Files\Celestial Mail\celestial_mail.exe"),
            &updates,
            "2.1.0",
            2,
            true,
        )
        .unwrap();
        assert!(script.contains("$pendingDirPrefix ="));
        assert!(script.contains("pending_install\\"));
        assert!(script.contains("$sha256.ComputeHash($pkgLockStream)"));
        assert!(script.contains("[System.IO.FileShare]::Read"));
        assert!(script.contains(".LinkType"));
        assert!(script.contains("Test-UnsafeReparsePoint"));
        assert!(script.contains("fsutil.exe"));

        let _ = std::fs::remove_dir_all(&storage);
    }

    #[test]
    fn production_config_enforces_fail_closed_security_flags() {
        let cfg = UpdateManagerConfig::production();
        assert!(cfg.require_asset_signature);
        assert!(cfg.require_authenticated_trust_store);
        assert!(!cfg.allow_insecure_loopback);
    }

    #[test]
    fn key_config_error_fails_closed_and_surfaces_in_status() {
        let storage = std::env::temp_dir().join(format!(
            "celestial-key-cfg-err-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let mgr = UpdateManager::with_config_and_trust_store(
            &storage,
            test_config(),
            Arc::new(MemTrustStore::default()),
        )
        .with_key_config_error(Some("revoked primary key_id 'old-1'".to_string()));
        let st = mgr.status();
        assert!(!st.has_trusted_key);
        assert!(st
            .last_error
            .as_deref()
            .unwrap_or("")
            .contains("revoked primary key_id"));
        let err = mgr
            .check_operation_allowed("check for updates")
            .unwrap_err();
        assert!(err.contains("configuration is invalid"), "got: {err}");
        let _ = std::fs::remove_dir_all(&storage);
    }

    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    #[test]
    fn unsupported_platform_keyring_store_reports_unavailable_and_fails_closed() {
        let store = KeyringAnchorTrustStore;
        assert_eq!(store.mode_label(), "unauthenticated_local");
        assert_eq!(store.backend_label(), "unavailable");
        assert!(store.load_key("test-ns").is_err());
        assert!(store.store_key("test-ns", &[0x11u8; 32]).is_err());
        assert!(store.load_floor("test-ns").is_err());
        assert!(store.store_floor("test-ns", "{}").is_err());
    }

    // -----------------------------------------------------------------------
    // Fault-injectable trust store for H-1 migration boundary testing
    // -----------------------------------------------------------------------
    struct FaultTrustStore {
        available: Mutex<bool>,
        keys: Mutex<HashMap<String, [u8; 32]>>,
        floors: Mutex<HashMap<String, String>>,
        store_key_calls: Mutex<usize>,
        store_floor_calls: Mutex<usize>,
        fail_store_key_at: Mutex<Option<usize>>,
        fail_store_floor_at: Mutex<Option<usize>>,
    }

    impl FaultTrustStore {
        fn new(available: bool) -> Self {
            Self {
                available: Mutex::new(available),
                keys: Mutex::new(HashMap::new()),
                floors: Mutex::new(HashMap::new()),
                store_key_calls: Mutex::new(0),
                store_floor_calls: Mutex::new(0),
                fail_store_key_at: Mutex::new(None),
                fail_store_floor_at: Mutex::new(None),
            }
        }
        fn set_available(&self, avail: bool) {
            *self.available.lock().unwrap() = avail;
        }
        fn reset_faults(&self) {
            *self.store_key_calls.lock().unwrap() = 0;
            *self.store_floor_calls.lock().unwrap() = 0;
            *self.fail_store_key_at.lock().unwrap() = None;
            *self.fail_store_floor_at.lock().unwrap() = None;
        }
        fn fail_store_key_on(&self, n: usize) {
            *self.store_key_calls.lock().unwrap() = 0;
            *self.fail_store_key_at.lock().unwrap() = Some(n);
        }
        fn fail_store_floor_on(&self, n: usize) {
            *self.store_floor_calls.lock().unwrap() = 0;
            *self.fail_store_floor_at.lock().unwrap() = Some(n);
        }
    }

    impl AnchorTrustStore for FaultTrustStore {
        fn mode_label(&self) -> &'static str {
            if *self.available.lock().unwrap() {
                "os_vault_hmac"
            } else {
                "unauthenticated_local"
            }
        }
        fn load_key(&self, ns: &str) -> Result<Option<[u8; 32]>, String> {
            if !*self.available.lock().unwrap() {
                return Err("simulated vault unavailable".to_string());
            }
            Ok(self.keys.lock().unwrap().get(ns).copied())
        }
        fn store_key(&self, ns: &str, key: &[u8; 32]) -> Result<(), String> {
            if !*self.available.lock().unwrap() {
                return Err("simulated vault unavailable".to_string());
            }
            let mut c = self.store_key_calls.lock().unwrap();
            *c += 1;
            if *self.fail_store_key_at.lock().unwrap() == Some(*c) {
                return Err(format!("injected store_key failure at call {c}"));
            }
            self.keys.lock().unwrap().insert(ns.to_string(), *key);
            Ok(())
        }
        fn load_floor(&self, ns: &str) -> Result<Option<String>, String> {
            if !*self.available.lock().unwrap() {
                return Err("simulated vault unavailable".to_string());
            }
            Ok(self.floors.lock().unwrap().get(ns).cloned())
        }
        fn store_floor(&self, ns: &str, floor_json: &str) -> Result<(), String> {
            if !*self.available.lock().unwrap() {
                return Err("simulated vault unavailable".to_string());
            }
            let mut c = self.store_floor_calls.lock().unwrap();
            *c += 1;
            if *self.fail_store_floor_at.lock().unwrap() == Some(*c) {
                return Err(format!("injected store_floor failure at call {c}"));
            }
            self.floors
                .lock()
                .unwrap()
                .insert(ns.to_string(), floor_json.to_string());
            Ok(())
        }
    }

    fn seed_unauth_v2_offline_recovery(
        storage: &Path,
        store: &Arc<FaultTrustStore>,
        auth_id: &str,
    ) -> ([u8; 32], [u8; 32], String) {
        let updates = storage.join("Updates");
        std::fs::create_dir_all(&updates).unwrap();
        let mgr_off =
            UpdateManager::try_with_config_and_trust_store(storage, test_config(), store.clone())
                .unwrap();
        let mut floors = HashMap::new();
        floors.insert("stable".to_string(), 10u64);
        let rec = mgr_off
            .authorize_state_recovery(&RecoveryAuthorization {
                explicit_acknowledge_quarantine: true,
                authorization_id: Some(auth_id.to_string()),
                reason: "offline recovery while vault unavailable".to_string(),
                minimum_sequence_by_channel: floors,
                ..Default::default()
            })
            .expect("offline recovery must succeed when vault unavailable");
        assert_eq!(rec.anchor_protection_mode, "unauthenticated_local");
        assert_eq!(rec.recovery_generation, 1);

        let raw = std::fs::read(updates.join(".recovery_ledger.json")).unwrap();
        let verified = verify_recovery_ledger_v2_bytes(
            &raw,
            None,
            None,
            None,
            None,
            true,
            Some(1),
            1,
            Some(1),
        )
        .expect("offline ledger must be valid LegacyUnauthenticated v2");
        assert_eq!(verified.auth_state, AuthState::LegacyUnauthenticated);
        let id_hash = verified.ledger.entries[0].id_hash.clone();
        (verified.env_sha256, verified.payload_sha256, id_hash)
    }

    // -----------------------------------------------------------------------
    // Phase 1 (H-1) regression tests
    // -----------------------------------------------------------------------
    #[test]
    fn h1_unauth_v2_ledger_migrates_safely_when_vault_becomes_available_and_preserves_history() {
        let storage = temp_storage("h1-migrate-ok");
        let updates = storage.join("Updates");
        let ns = compute_vault_namespace(&updates);
        let store = Arc::new(FaultTrustStore::new(false));
        let (orig_env_sha, orig_pl_sha, orig_id_hash) =
            seed_unauth_v2_offline_recovery(&storage, &store, "offline-auth-1");

        // Vault becomes available later.
        store.set_available(true);
        let mgr =
            UpdateManager::try_with_config_and_trust_store(&storage, test_config(), store.clone())
                .unwrap();
        assert!(!mgr.status().state_corrupted);
        // Before migration, VaultFloorV2 must NOT be marked Bound.
        assert!(store.floors.lock().unwrap().get(&ns).is_none());

        // Trigger migration via normal state save.
        let snap = mgr
            .set_channel(UpdateChannel::Beta)
            .expect("H-1 migration via set_channel must succeed");
        assert_eq!(snap.anchor_protection_mode, "os_vault_hmac");
        assert!(!snap.state_corrupted);

        let new_key = *store
            .keys
            .lock()
            .unwrap()
            .get(&ns)
            .expect("vault key created");
        let new_kid = compute_vault_key_id(&new_key);
        let vf = VaultFloorV2::decode_compact(store.floors.lock().unwrap().get(&ns).unwrap())
            .expect("valid VaultFloorV2");
        assert_eq!(vf.key_state, VaultKeyState::Bound);
        assert_eq!(vf.committed_key_id, Some(new_kid));
        assert_eq!(vf.committed_consumed_recovery_count, 1);
        assert_eq!(vf.committed_recovery_generation, 1);
        assert!(vf.pending_tx.is_none());

        // Active ledger must now be HmacBound with unchanged payload digest & preserved entry.
        let l2_raw = std::fs::read(updates.join(".recovery_ledger.json")).unwrap();
        let v_l2 = verify_recovery_ledger_v2_bytes(
            &l2_raw,
            Some(&new_key),
            Some(&new_kid),
            vf.committed_ledger_env_sha256.as_ref(),
            vf.committed_ledger_payload_sha256.as_ref(),
            false,
            Some(1),
            1,
            Some(1),
        )
        .expect("re-sealed ledger must verify as HmacBound");
        assert_eq!(v_l2.auth_state, AuthState::HmacBound);
        assert_ne!(v_l2.env_sha256, orig_env_sha);
        assert_eq!(v_l2.payload_sha256, orig_pl_sha);
        assert_eq!(v_l2.ledger.entries[0].id_hash, orig_id_hash);
        assert_eq!(
            v_l2.ledger.entries[0].auth_state,
            AuthState::LegacyUnauthenticated
        );
        assert!(v_l2.ledger.entries[0].target_key_id.is_none());

        // Backup of original unauthenticated v2 ledger must exist.
        let has_backup = std::fs::read_dir(&updates)
            .unwrap()
            .filter_map(Result::ok)
            .any(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with(".recovery_ledger.json.v2-unauth-migrated-")
            });
        assert!(
            has_backup,
            "expected backup copy of unauthenticated v2 ledger"
        );

        // Repeated persistence / reopen must NOT re-migrate or rotate the key.
        let reopened =
            UpdateManager::try_with_config_and_trust_store(&storage, test_config(), store.clone())
                .unwrap();
        reopened.set_channel(UpdateChannel::Dev).unwrap();
        assert_eq!(*store.keys.lock().unwrap().get(&ns).unwrap(), new_key);

        // Replaying the pre-migration consumed recovery ID must remain rejected.
        let mut floors = HashMap::new();
        floors.insert("stable".to_string(), 12u64);
        let replay_err = reopened
            .authorize_state_recovery(&RecoveryAuthorization {
                explicit_acknowledge_quarantine: true,
                authorization_id: Some("offline-auth-1".to_string()),
                reason: "replay attempt after migration".to_string(),
                minimum_sequence_by_channel: floors,
                ..Default::default()
            })
            .expect_err("consumed pre-migration auth_id must stay rejected");
        assert!(
            replay_err.contains("already been used"),
            "got: {replay_err}"
        );

        let _ = std::fs::remove_dir_all(&storage);
    }

    #[test]
    fn h1_unauth_v2_ledger_migrates_directly_during_authorize_state_recovery() {
        let storage = temp_storage("h1-migrate-recovery");
        let updates = storage.join("Updates");
        let ns = compute_vault_namespace(&updates);
        let store = Arc::new(FaultTrustStore::new(false));
        let (_env_sha, _pl_sha, orig_id_hash) =
            seed_unauth_v2_offline_recovery(&storage, &store, "offline-rec-auth");

        store.set_available(true);
        let mgr =
            UpdateManager::try_with_config_and_trust_store(&storage, test_config(), store.clone())
                .unwrap();

        let mut floors = HashMap::new();
        floors.insert("stable".to_string(), 15u64);
        // Replaying old auth_id before migration must be rejected without mutating vault.
        let replay_err = mgr
            .authorize_state_recovery(&RecoveryAuthorization {
                explicit_acknowledge_quarantine: true,
                authorization_id: Some("offline-rec-auth".to_string()),
                reason: "replay".to_string(),
                minimum_sequence_by_channel: floors.clone(),
                ..Default::default()
            })
            .expect_err("replay must be rejected");
        assert!(
            replay_err.contains("already been used"),
            "got: {replay_err}"
        );
        assert!(store.floors.lock().unwrap().get(&ns).is_none());

        // Fresh authorization migrates unauth v2 -> HmacBound and appends entry #2.
        let snap = mgr
            .authorize_state_recovery(&RecoveryAuthorization {
                explicit_acknowledge_quarantine: true,
                authorization_id: Some("post-vault-fresh-auth".to_string()),
                reason: "upgrade offline ledger and recover".to_string(),
                minimum_sequence_by_channel: floors,
                ..Default::default()
            })
            .expect("fresh recovery must migrate unauth v2 ledger and succeed");
        assert_eq!(snap.anchor_protection_mode, "os_vault_hmac");
        assert_eq!(snap.recovery_generation, 2);

        let key = *store.keys.lock().unwrap().get(&ns).unwrap();
        let vf =
            VaultFloorV2::decode_compact(store.floors.lock().unwrap().get(&ns).unwrap()).unwrap();
        assert_eq!(vf.key_state, VaultKeyState::Bound);
        assert_eq!(vf.committed_consumed_recovery_count, 2);
        let l2_raw = std::fs::read(updates.join(".recovery_ledger.json")).unwrap();
        let v_l2 = verify_recovery_ledger_v2_bytes(
            &l2_raw,
            Some(&key),
            vf.committed_key_id.as_ref(),
            vf.committed_ledger_env_sha256.as_ref(),
            vf.committed_ledger_payload_sha256.as_ref(),
            false,
            Some(2),
            2,
            Some(2),
        )
        .unwrap();
        assert_eq!(v_l2.ledger.entries[0].id_hash, orig_id_hash);
        assert_eq!(
            v_l2.ledger.entries[0].auth_state,
            AuthState::LegacyUnauthenticated
        );
        assert_eq!(v_l2.ledger.entries[1].auth_state, AuthState::HmacBound);

        let _ = std::fs::remove_dir_all(&storage);
    }

    #[test]
    fn h1_unauth_v2_migration_recovers_safely_from_faults_at_every_persistence_boundary() {
        // Test failing at store_floor #1 (Prepared), store_key #1, store_floor #2 (KeyStored),
        // store_floor #3 (LedgerStaged), store_floor #4 (LedgerPromoted), and store_floor #5 (VaultCommitted).
        enum FaultCase {
            Floor(usize, &'static str),
            Key(usize, &'static str),
        }
        let cases = [
            FaultCase::Floor(1, "before-prepared"),
            FaultCase::Key(1, "store-key-after-prepared"),
            FaultCase::Floor(2, "after-store-key-before-keystored"),
            FaultCase::Floor(3, "before-ledger-staged"),
            FaultCase::Floor(4, "before-ledger-promoted"),
            FaultCase::Floor(5, "before-vault-committed"),
            FaultCase::Floor(6, "after-vault-committed-before-clear"),
        ];

        for case in cases {
            let label = match case {
                FaultCase::Floor(_, l) | FaultCase::Key(_, l) => l,
            };
            let storage = temp_storage(&format!("h1-crash-{label}"));
            let updates = storage.join("Updates");
            let ns = compute_vault_namespace(&updates);
            let store = Arc::new(FaultTrustStore::new(false));
            let (_orig_env, orig_pl, orig_id_hash) =
                seed_unauth_v2_offline_recovery(&storage, &store, "offline-boundary-id");

            store.set_available(true);
            let mgr = UpdateManager::try_with_config_and_trust_store(
                &storage,
                test_config(),
                store.clone(),
            )
            .unwrap();
            match case {
                FaultCase::Floor(n, _) => store.fail_store_floor_on(n),
                FaultCase::Key(n, _) => store.fail_store_key_on(n),
            }

            let err = mgr.set_channel(UpdateChannel::Beta).unwrap_err();
            assert!(!err.is_empty(), "injected fault '{label}' must fail");

            // Invariant: VaultFloorV2 must NOT be Bound unless VaultCommitted already happened
            // (and if VaultCommitted happened, active ledger must ALREADY be HmacBound!).
            if let Some(raw_vf) = store.floors.lock().unwrap().get(&ns).cloned() {
                let vf = VaultFloorV2::decode_compact(&raw_vf).unwrap();
                let ledger_is_unauth = UpdateManager::ledger_is_unauth_v2(&updates);
                if ledger_is_unauth {
                    assert_ne!(
                        vf.key_state,
                        VaultKeyState::Bound,
                        "VaultFloorV2 must never be Bound while ledger is unauthenticated ({label})"
                    );
                }
            }

            // Clear faults and reopen manager.
            store.reset_faults();
            let reopened = UpdateManager::try_with_config_and_trust_store(
                &storage,
                test_config(),
                store.clone(),
            )
            .unwrap();

            match case {
                FaultCase::Floor(1, _) => {
                    // Failed before Prepared was persisted: retry migrates cleanly!
                    let snap = reopened
                        .set_channel(UpdateChannel::Beta)
                        .expect("retry after Prepared write failure must succeed");
                    assert_eq!(snap.anchor_protection_mode, "os_vault_hmac");
                }
                FaultCase::Floor(6, _) => {
                    // Crashed after VaultCommitted: startup auto-finishes Step E cleanly!
                    assert!(!reopened.status().state_corrupted);
                    assert_eq!(reopened.status().anchor_protection_mode, "os_vault_hmac");
                }
                _ => {
                    // Intermediate crash stays fail-closed until explicit fresh recovery.
                    assert!(
                        reopened.status().state_corrupted || reopened.status().recovery_required,
                        "case '{label}' must stay locked fail-closed"
                    );
                    assert!(reopened.set_channel(UpdateChannel::Beta).is_err());

                    let mut floors = HashMap::new();
                    floors.insert("stable".to_string(), 14u64);
                    let rec = reopened
                        .authorize_state_recovery(&RecoveryAuthorization {
                            explicit_acknowledge_quarantine: true,
                            authorization_id: Some(format!("recover-after-{label}")),
                            reason: format!("recover interrupted migration ({label})"),
                            minimum_sequence_by_channel: floors,
                            ..Default::default()
                        })
                        .unwrap_or_else(|e| panic!("recovery after '{label}' must succeed: {e}"));
                    assert_eq!(rec.anchor_protection_mode, "os_vault_hmac");
                    assert!(!rec.state_corrupted);
                }
            }

            // In all cases, final state must be Bound, HmacBound ledger, and preserve orig_id_hash!
            let final_key = *store
                .keys
                .lock()
                .unwrap()
                .get(&ns)
                .expect("final vault key");
            let final_vf =
                VaultFloorV2::decode_compact(store.floors.lock().unwrap().get(&ns).unwrap())
                    .unwrap();
            assert_eq!(final_vf.key_state, VaultKeyState::Bound, "case {label}");
            assert!(final_vf.pending_tx.is_none(), "case {label}");
            let final_raw = std::fs::read(updates.join(".recovery_ledger.json")).unwrap();
            let final_l2 = verify_recovery_ledger_v2_bytes(
                &final_raw,
                Some(&final_key),
                final_vf.committed_key_id.as_ref(),
                final_vf.committed_ledger_env_sha256.as_ref(),
                final_vf.committed_ledger_payload_sha256.as_ref(),
                false,
                Some(final_vf.committed_consumed_recovery_count),
                1,
                Some(final_vf.committed_recovery_generation),
            )
            .unwrap_or_else(|e| panic!("final ledger invalid for '{label}': {e}"));
            assert_eq!(final_l2.auth_state, AuthState::HmacBound, "case {label}");
            assert_eq!(final_l2.ledger.entries[0].id_hash, orig_id_hash);
            if final_l2.ledger.entries.len() == 1 {
                assert_eq!(final_l2.payload_sha256, orig_pl);
            }

            let _ = std::fs::remove_dir_all(&storage);
        }
    }

    #[test]
    fn h1_unauth_v2_migration_fails_closed_on_mismatched_or_corrupted_state() {
        // 1. Mismatched consumed_recovery_ledger_sha256 in state.json
        {
            let storage = temp_storage("h1-mismatch-sha");
            let updates = storage.join("Updates");
            let ns = compute_vault_namespace(&updates);
            let store = Arc::new(FaultTrustStore::new(false));
            let _ = seed_unauth_v2_offline_recovery(&storage, &store, "offline-mm-1");
            let state_path = updates.join("state.json");
            let mut st: PersistedUpdateState =
                serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
            st.consumed_recovery_ledger_sha256 = Some("a".repeat(64));
            std::fs::write(&state_path, serde_json::to_string_pretty(&st).unwrap()).unwrap();
            store.set_available(true);
            let mgr = UpdateManager::try_with_config_and_trust_store(
                &storage,
                test_config(),
                store.clone(),
            )
            .unwrap();
            assert!(mgr.set_channel(UpdateChannel::Beta).is_err());
            assert!(store.floors.lock().unwrap().get(&ns).is_none());
            assert!(store.keys.lock().unwrap().get(&ns).is_none());
            let _ = std::fs::remove_dir_all(&storage);
        }

        // 2. Unexpected pre-existing vault key alongside unauthenticated v2 ledger
        {
            let storage = temp_storage("h1-unexpected-key");
            let updates = storage.join("Updates");
            let ns = compute_vault_namespace(&updates);
            let store = Arc::new(FaultTrustStore::new(false));
            let _ = seed_unauth_v2_offline_recovery(&storage, &store, "offline-uk-1");
            store.set_available(true);
            store.keys.lock().unwrap().insert(ns.clone(), [0x99u8; 32]);
            let mgr = UpdateManager::try_with_config_and_trust_store(
                &storage,
                test_config(),
                store.clone(),
            )
            .unwrap();
            assert!(mgr.status().state_corrupted);
            assert!(mgr.set_channel(UpdateChannel::Beta).is_err());
            let mut floors = HashMap::new();
            floors.insert("stable".to_string(), 12u64);
            assert!(mgr
                .authorize_state_recovery(&RecoveryAuthorization {
                    explicit_acknowledge_quarantine: true,
                    authorization_id: Some("fresh-uk".to_string()),
                    reason: "must fail closed with stray vault key".to_string(),
                    minimum_sequence_by_channel: floors,
                    ..Default::default()
                })
                .is_err());
            assert!(store.floors.lock().unwrap().get(&ns).is_none());
            let _ = std::fs::remove_dir_all(&storage);
        }

        // 3. Corrupted LegacyUnauthenticated v2 envelope (stray mac_hex)
        {
            let storage = temp_storage("h1-corrupt-env");
            let updates = storage.join("Updates");
            let ns = compute_vault_namespace(&updates);
            let store = Arc::new(FaultTrustStore::new(false));
            let _ = seed_unauth_v2_offline_recovery(&storage, &store, "offline-ce-1");
            let ledger_path = updates.join(".recovery_ledger.json");
            let mut env: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&ledger_path).unwrap()).unwrap();
            env["mac_hex"] = serde_json::Value::String("b".repeat(64));
            std::fs::write(&ledger_path, serde_json::to_vec_pretty(&env).unwrap()).unwrap();
            store.set_available(true);
            let mgr = UpdateManager::try_with_config_and_trust_store(
                &storage,
                test_config(),
                store.clone(),
            )
            .unwrap();
            assert!(mgr.status().state_corrupted);
            assert!(mgr.set_channel(UpdateChannel::Beta).is_err());
            assert!(store.floors.lock().unwrap().get(&ns).is_none());
            let _ = std::fs::remove_dir_all(&storage);
        }
    }

    // -----------------------------------------------------------------------
    // Phase 2 (M-1) regression tests
    // -----------------------------------------------------------------------
    #[allow(clippy::too_many_arguments)]
    fn seed_custom_staged(
        storage: &Path,
        store: &Arc<MemTrustStore>,
        staged_ver: &str,
        staged_build: Option<u64>,
        staged_seq: Option<u64>,
        floor_seq: u64,
        floor_ver: Option<&str>,
        floor_build: Option<u64>,
    ) {
        let updates = storage.join("Updates");
        let pkg_path = updates.join("staged").join("CelestialMail-Setup-test.exe");
        let payload = b"staged-test-binary-bytes";
        std::fs::write(&pkg_path, payload).unwrap();
        let sha = hex::encode(sha256_bytes(payload));
        let mgr =
            UpdateManager::try_with_config_and_trust_store(storage, test_config(), store.clone())
                .unwrap();
        let tx_guard = acquire_tx_lock(&updates, DEFAULT_TX_LOCK_TIMEOUT).unwrap();
        let tx = OtaTxContext::from_guard(&tx_guard);
        let mut last_seq = HashMap::new();
        let mut last_ver = HashMap::new();
        let mut last_build = HashMap::new();
        if floor_seq > 0 {
            last_seq.insert("stable".to_string(), floor_seq);
            if let Some(v) = floor_ver {
                last_ver.insert("stable".to_string(), v.to_string());
            }
            if let Some(b) = floor_build {
                last_build.insert("stable".to_string(), b);
            }
        }
        let state = PersistedUpdateState {
            channel: UpdateChannel::Stable,
            auto_check: true,
            last_sequence_by_channel: last_seq,
            last_version_by_channel: last_ver,
            last_build_by_channel: last_build,
            staged_version: Some(staged_ver.to_string()),
            staged_build,
            staged_sequence: staged_seq,
            staged_path: Some(pkg_path.to_string_lossy().to_string()),
            staged_sha256: Some(sha),
            staged_package_kind: Some("inno_installer".to_string()),
            ..Default::default()
        };
        mgr.save_persisted_tx(&tx, &state).unwrap();
    }

    #[test]
    fn m1_install_enforces_staged_metadata_anti_downgrade_and_channel_floor() {
        #[allow(clippy::type_complexity)]
        let reject_cases: &[(
            &str,
            &str,
            Option<u64>,
            Option<u64>,
            u64,
            Option<&str>,
            Option<u64>,
        )] = &[
            (
                "missing-build",
                "2.1.0",
                None,
                Some(2),
                1,
                Some("2.1.0"),
                Some(2),
            ),
            (
                "missing-sequence",
                "2.1.0",
                Some(2),
                None,
                1,
                Some("2.1.0"),
                Some(2),
            ),
            ("zero-sequence", "2.1.0", Some(2), Some(0), 0, None, None),
            (
                "lower-version-high-seq",
                "1.9.9",
                Some(99),
                Some(999),
                1,
                Some("2.0.0"),
                Some(1),
            ),
            (
                "same-ver-lower-build",
                "2.0.0",
                Some(0),
                Some(999),
                1,
                Some("2.0.0"),
                Some(1),
            ),
            (
                "same-ver-same-build",
                "2.0.0",
                Some(1),
                Some(999),
                1,
                Some("2.0.0"),
                Some(1),
            ),
            (
                "stale-sequence",
                "2.1.0",
                Some(2),
                Some(4),
                5,
                Some("2.1.0"),
                Some(2),
            ),
            (
                "channel-floor-ver",
                "2.1.0",
                Some(2),
                Some(5),
                5,
                Some("2.2.0"),
                Some(1),
            ),
            (
                "channel-floor-build",
                "2.1.0",
                Some(1),
                Some(5),
                5,
                Some("2.1.0"),
                Some(2),
            ),
        ];
        for (name, ver, build, seq, f_seq, f_ver, f_build) in reject_cases {
            let storage = temp_storage(&format!("m1-rej-{name}"));
            let store = Arc::new(MemTrustStore::default());
            seed_custom_staged(
                &storage, &store, ver, *build, *seq, *f_seq, *f_ver, *f_build,
            );
            let mgr =
                UpdateManager::try_with_config_and_trust_store(&storage, test_config(), store)
                    .unwrap();
            let called = AtomicBool::new(false);
            let res = mgr.install_staged_update_with_launcher(false, |_plan, _dir| {
                called.store(true, AtomicOrdering::SeqCst);
                Ok("should-not-launch".to_string())
            });
            assert!(res.is_err(), "expected rejection for case '{name}'");
            assert!(
                !called.load(AtomicOrdering::SeqCst),
                "launcher invoked for '{name}'"
            );
            let _ = std::fs::remove_dir_all(&storage);
        }

        // Valid higher version/build at matching floor sequence must succeed.
        {
            let storage = temp_storage("m1-ok-valid");
            let store = Arc::new(MemTrustStore::default());
            seed_custom_staged(
                &storage,
                &store,
                "2.1.0",
                Some(2),
                Some(5),
                5,
                Some("2.1.0"),
                Some(2),
            );
            let mgr =
                UpdateManager::try_with_config_and_trust_store(&storage, test_config(), store)
                    .unwrap();
            let seen_build = Mutex::new(None);
            let sb = &seen_build;
            let res = mgr.install_staged_update_with_launcher(false, |plan, _dir| {
                *sb.lock().unwrap() = Some(plan.build_number);
                Ok("scheduled".to_string())
            });
            assert!(res.is_ok(), "valid staged update failed: {res:?}");
            assert_eq!(*seen_build.lock().unwrap(), Some(2));
            let _ = std::fs::remove_dir_all(&storage);
        }

        // Legitimate higher-sequence hotfix above installed version/build must still succeed
        // even if an earlier un-installed sequence had a higher version.
        {
            let storage = temp_storage("m1-ok-higher-seq");
            let store = Arc::new(MemTrustStore::default());
            seed_custom_staged(
                &storage,
                &store,
                "2.1.1",
                Some(3),
                Some(6),
                5,
                Some("2.2.0"),
                Some(1),
            );
            let mgr =
                UpdateManager::try_with_config_and_trust_store(&storage, test_config(), store)
                    .unwrap();
            let res = mgr.install_staged_update_with_launcher(false, |_plan, _dir| {
                Ok("scheduled".to_string())
            });
            assert!(
                res.is_ok(),
                "higher-seq hotfix above installed failed: {res:?}"
            );
            let _ = std::fs::remove_dir_all(&storage);
        }

        // State changing between staging and launcher invocation must be caught via reload.
        {
            let storage = temp_storage("m1-toctou-floor");
            let updates = storage.join("Updates");
            let store = Arc::new(MemTrustStore::default());
            seed_custom_staged(
                &storage,
                &store,
                "2.1.0",
                Some(2),
                Some(5),
                5,
                Some("2.1.0"),
                Some(2),
            );
            let m1 = UpdateManager::try_with_config_and_trust_store(
                &storage,
                test_config(),
                store.clone(),
            )
            .unwrap();
            let m2 = UpdateManager::try_with_config_and_trust_store(
                &storage,
                test_config(),
                store.clone(),
            )
            .unwrap();
            // Simulate another process advancing channel floor sequence from 5 -> 9.
            {
                let tx_guard = acquire_tx_lock(&updates, DEFAULT_TX_LOCK_TIMEOUT).unwrap();
                let tx = OtaTxContext::from_guard(&tx_guard);
                let (mut st, _) = m2.revalidate_and_reload_tx(&tx, "bump floor").unwrap();
                st.last_sequence_by_channel.insert("stable".to_string(), 9);
                st.last_version_by_channel
                    .insert("stable".to_string(), "2.3.0".to_string());
                st.last_build_by_channel.insert("stable".to_string(), 5);
                m2.save_persisted_tx(&tx, &st).unwrap();
            }
            let called = AtomicBool::new(false);
            let err = m1
                .install_staged_update_with_launcher(false, |_plan, _dir| {
                    called.store(true, AtomicOrdering::SeqCst);
                    Ok("should-not-launch".to_string())
                })
                .expect_err("stale staged_sequence after floor advance must be rejected");
            assert!(err.contains("staged_sequence"), "unexpected err: {err}");
            assert!(!called.load(AtomicOrdering::SeqCst));
            let _ = std::fs::remove_dir_all(&storage);
        }
    }

    // -----------------------------------------------------------------------
    // Phase 3 (M-2) regression tests
    // -----------------------------------------------------------------------
    #[test]
    fn m2_promote_verified_package_normal_and_interrupted_recovery() {
        let storage = temp_storage("m2-normal");
        let updates = storage.join("Updates");
        std::fs::create_dir_all(updates.join("downloads")).unwrap();
        std::fs::create_dir_all(updates.join("backups")).unwrap();
        let store = Arc::new(MemTrustStore::default());
        let mgr =
            UpdateManager::try_with_config_and_trust_store(&storage, test_config(), store).unwrap();
        let tx_guard = acquire_tx_lock(&updates, DEFAULT_TX_LOCK_TIMEOUT).unwrap();
        let tx = OtaTxContext::from_guard(&tx_guard);

        // Initial promotion.
        let part1 = updates.join("downloads").join("pkg.exe.part");
        std::fs::write(&part1, b"v1-bytes").unwrap();
        let dest = mgr
            .promote_verified_package(&tx, &part1, "CelestialMail-Setup-2.1.0.exe")
            .unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"v1-bytes");
        assert!(!updates
            .join("backups")
            .join("CelestialMail-Setup-2.1.0.exe.prev")
            .exists());

        // Replacement promotion with stale .promoting and leftover .prev (interrupted promotion).
        let stale_tmp = updates
            .join("staged")
            .join(".CelestialMail-Setup-2.1.0.exe.promoting");
        let leftover_prev = updates
            .join("backups")
            .join("CelestialMail-Setup-2.1.0.exe.prev");
        std::fs::write(&stale_tmp, b"partial-junk").unwrap();
        std::fs::write(&leftover_prev, b"old-prev").unwrap();
        let part2 = updates.join("downloads").join("pkg.exe.part");
        std::fs::write(&part2, b"v2-bytes").unwrap();
        let dest2 = mgr
            .promote_verified_package(&tx, &part2, "CelestialMail-Setup-2.1.0.exe")
            .unwrap();
        assert_eq!(dest2, dest);
        assert_eq!(std::fs::read(&dest2).unwrap(), b"v2-bytes");
        assert!(!stale_tmp.exists());
        assert!(!leftover_prev.exists());

        let _ = std::fs::remove_dir_all(&storage);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn m2_promote_verified_package_rejects_reparse_points_and_dangling_links() {
        let storage = temp_storage("m2-reparse");
        let updates = storage.join("Updates");
        let downloads = updates.join("downloads");
        let staged = updates.join("staged");
        let backups = updates.join("backups");
        let outside = storage.join("outside");
        std::fs::create_dir_all(&downloads).unwrap();
        std::fs::create_dir_all(&staged).unwrap();
        std::fs::create_dir_all(&backups).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let sentinel = outside.join("keep.txt");
        std::fs::write(&sentinel, b"do-not-touch").unwrap();

        let store = Arc::new(MemTrustStore::default());
        let mgr =
            UpdateManager::try_with_config_and_trust_store(&storage, test_config(), store).unwrap();
        let tx_guard = acquire_tx_lock(&updates, DEFAULT_TX_LOCK_TIMEOUT).unwrap();
        let tx = OtaTxContext::from_guard(&tx_guard);

        let make_junction = |link: &Path, target: &Path| -> bool {
            std::process::Command::new("cmd")
                .args(["/c", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false)
        };
        let remove_junction = |link: &Path| {
            let _ = std::process::Command::new("cmd")
                .args(["/c", "rmdir"])
                .arg(link)
                .output();
        };

        // 1. Updates/backups/ as NTFS junction.
        let _ = std::fs::remove_dir(&backups);
        if make_junction(&backups, &outside) {
            let part = downloads.join("a.part");
            std::fs::write(&part, b"pkg").unwrap();
            let err = mgr
                .promote_verified_package(&tx, &part, "CelestialMail-Setup-2.1.0.exe")
                .expect_err("backups junction must be rejected");
            assert!(
                err.contains("reparse") || err.contains("backups"),
                "got: {err}"
            );
            assert!(part.exists(), "part file must remain intact on rejection");
            assert_eq!(std::fs::read(&sentinel).unwrap(), b"do-not-touch");
            remove_junction(&backups);
        }
        std::fs::create_dir_all(&backups).unwrap();

        // 2. prev_backup as junction (and dangling junction target).
        let prev_backup = backups.join("CelestialMail-Setup-2.1.0.exe.prev");
        if make_junction(&prev_backup, &outside) {
            let part = downloads.join("b.part");
            std::fs::write(&part, b"pkg").unwrap();
            let err = mgr
                .promote_verified_package(&tx, &part, "CelestialMail-Setup-2.1.0.exe")
                .expect_err("prev_backup junction must be rejected");
            assert!(
                err.contains("reparse") || err.contains("backup"),
                "got: {err}"
            );
            assert!(part.exists());
            assert_eq!(std::fs::read(&sentinel).unwrap(), b"do-not-touch");
            remove_junction(&prev_backup);
        }

        // 3. dest as junction.
        let dest = staged.join("CelestialMail-Setup-2.1.0.exe");
        if make_junction(&dest, &outside) {
            let part = downloads.join("c.part");
            std::fs::write(&part, b"pkg").unwrap();
            let err = mgr
                .promote_verified_package(&tx, &part, "CelestialMail-Setup-2.1.0.exe")
                .expect_err("dest junction must be rejected");
            assert!(
                err.contains("reparse") || err.contains("destination"),
                "got: {err}"
            );
            assert!(part.exists());
            assert_eq!(std::fs::read(&sentinel).unwrap(), b"do-not-touch");
            remove_junction(&dest);
        }

        // 4. Dangling file symlinks (run when OS privilege permits).
        let missing_target = outside.join("nonexistent.exe");
        for (label, link_path) in [
            ("dangling-dest", dest.clone()),
            ("dangling-prev", prev_backup.clone()),
        ] {
            match std::os::windows::fs::symlink_file(&missing_target, &link_path) {
                Ok(()) => {
                    let part = downloads.join(format!("{label}.part"));
                    std::fs::write(&part, b"pkg").unwrap();
                    let err = mgr
                        .promote_verified_package(&tx, &part, "CelestialMail-Setup-2.1.0.exe")
                        .unwrap_err();
                    assert!(
                        err.contains("reparse") || err.contains("unsafe"),
                        "{label}: got: {err}"
                    );
                    assert!(part.exists());
                    let _ = std::fs::remove_file(&link_path);
                }
                Err(e) => {
                    eprintln!("SKIPPED {label} symlink test (privilege unavailable): {e}");
                }
            }
        }

        // 5. Dangling Updates/backups/ junction.
        let missing_dir = storage.join("does-not-exist-dir");
        let _ = std::fs::remove_dir(&backups);
        if make_junction(&backups, &missing_dir) {
            let part = downloads.join("d.part");
            std::fs::write(&part, b"pkg").unwrap();
            let err = mgr
                .promote_verified_package(&tx, &part, "CelestialMail-Setup-2.1.0.exe")
                .expect_err("dangling backups junction must be rejected");
            assert!(
                err.contains("reparse") || err.contains("backups"),
                "got: {err}"
            );
            assert!(part.exists());
            remove_junction(&backups);
        }

        let _ = std::fs::remove_dir_all(&storage);
    }
}
