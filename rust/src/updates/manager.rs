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
use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex};

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use serde::{Deserialize, Serialize};

use crate::updates::crypto::{
    constant_time_eq, hmac_sha256_hex, parse_ed25519_signature_hex, random_bytes_32, sha256_bytes,
    sha256_file_hex, verify_ed25519, verify_hmac_sha256_hex,
};
use crate::updates::http::{download_file_resumable_with_etag, fetch_manifest_bytes};
use crate::updates::installer::{
    clear_install_status, launch_verified_install, read_install_status,
    validate_install_compatibility, verify_staged_package, InstallPlan,
};
use crate::updates::manifest::{
    cmp_version_with_build, current_arch, current_os, default_revoked_key_ids,
    default_trusted_public_keys, parse_semver_strict, select_best_asset, validate_safe_filename,
    verify_and_decode_manifest_ctx, ManifestValidationContext, UpdateAsset, UpdateChannel,
    UpdateManifest, APP_BUILD_NUMBER, APP_VERSION, DEFAULT_MANIFEST_BASE_URL, RUST_ENGINE_VERSION,
};

const STATE_FILE_NAME: &str = "state.json";
const INITIALIZED_SENTINEL_NAME: &str = ".initialized";
const REPLAY_ANCHOR_NAME: &str = ".replay_anchor.json";
const RECOVERY_LEDGER_NAME: &str = ".recovery_ledger.json";
const ANCHOR_ENVELOPE_FORMAT: &str = "celestial-anchor-v1";
const RECOVERY_LEDGER_FORMAT: &str = "celestial-recovery-ledger-v1";
const KEYRING_SERVICE_NAME: &str = "CelestialMail";
/// Recent diagnostic tail length kept inside `state.json` / `.replay_anchor.json`.
/// NOT the sole replay-protection mechanism — durable uniqueness across unlimited recoveries
/// is enforced by the OS-vault-pinned `.recovery_ledger.json` + monotonic `recovery_generation`.
const MAX_CONSUMED_RECOVERY_IDS: usize = 64;
const MAX_RECOVERY_LEDGER_BYTES: u64 = 16 * 1024 * 1024;
/// Prefix used by `AnchorTrustStore` implementations to distinguish corrupted/ambiguous stored
/// secrets (must fail closed as `vault_corrupted`) from unreachable/locked vault services.
pub const VAULT_CORRUPTED_PREFIX: &str = "VAULT_SECRET_CORRUPTED:";
/// Upper bound guarding against caller-supplied artificially high sequence floors (update DoS).
const MAX_MANUAL_SEQUENCE_STEP: u64 = 10_000;
const MAX_MANUAL_INITIAL_SEQUENCE: u64 = 1_000_000;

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
fn run_keyring_op<T, F>(op_name: &'static str, f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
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
        run_keyring_op("load_key", move || {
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
        run_keyring_op("store_key", move || {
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
        run_keyring_op("load_floor", move || {
            let entry = platform_keyring_entry(&user)?;
            match entry.get_password() {
                Ok(s) => Ok(Some(s)),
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
        let user = format!("ota_anchor_floor_v1_{namespace}");
        let payload = floor_json.to_string();
        run_keyring_op("store_floor", move || {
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

/// Computes a deterministic namespace derived from the updates directory path so multiple profiles
/// on the same user account do not collide in the OS credential vault.
fn compute_vault_namespace(updates_dir: &Path) -> String {
    let normalized = updates_dir
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    let digest = sha256_bytes(normalized.as_bytes());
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

/// Compact O(1)-size snapshot persisted inside the OS credential vault (always fits well below
/// Windows Credential Manager's 2,560-byte / 1,280-UTF-16 limit regardless of recovery count).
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
    fn from_anchor(a: &ReplayAnchor) -> Self {
        Self {
            last_sequence_by_channel: a.last_sequence_by_channel.clone(),
            last_version_by_channel: a.last_version_by_channel.clone(),
            last_build_by_channel: a.last_build_by_channel.clone(),
            recovery_generation: a.recovery_generation,
            consumed_recovery_count: a.consumed_recovery_count,
            consumed_recovery_ledger_sha256: a.consumed_recovery_ledger_sha256.clone(),
            updated_at_ms: a.updated_at_ms,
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

enum VaultProbeState {
    Ready,
    Unavailable(String),
    Corrupted(String),
}

struct VaultProbeResult {
    key: Option<[u8; 32]>,
    floor: Option<ReplayAnchor>,
    mode: String,
    backend: String,
    error: Option<String>,
    state: VaultProbeState,
}

fn compute_recovery_id_hash(auth_id: &str) -> String {
    let mut input = Vec::with_capacity(28 + auth_id.len());
    input.extend_from_slice(b"celestial-recovery-id-v1\0");
    input.extend_from_slice(auth_id.as_bytes());
    hex::encode(sha256_bytes(&input))
}

fn compute_recovery_binding_hash(
    auth_id: &str,
    expected_gen: Option<u64>,
    target_gen: u64,
    channel: &str,
    mode: &str,
    target_spec: &str,
) -> String {
    let gen_s = expected_gen
        .map(|g| g.to_string())
        .unwrap_or_else(|| "any".to_string());
    let payload = format!(
        "celestial-recovery-bind-v1\0{auth_id}\0{gen_s}\0{target_gen}\0{channel}\0{mode}\0{target_spec}"
    );
    hex::encode(sha256_bytes(payload.as_bytes()))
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
    pub staged_path: Option<String>,
    #[serde(default)]
    pub staged_sha256: Option<String>,
    #[serde(default)]
    pub staged_package_kind: Option<String>,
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
            staged_path: None,
            staged_sha256: None,
            staged_package_kind: None,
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
}

struct RuntimeState {
    phase: String,
    persisted: PersistedUpdateState,
    latest_manifest: Option<UpdateManifest>,
    latest_asset: Option<UpdateAsset>,
    downloaded_bytes: u64,
    total_bytes: u64,
    last_error: Option<String>,
    message: String,
    state_corrupted: bool,
    recovery_required: bool,
    persistence_error: Option<String>,
    anchor_protection_mode: String,
    trust_store_backend: String,
    trust_store_error: Option<String>,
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
    runtime: Arc<Mutex<RuntimeState>>,
    active_op: Arc<Mutex<Option<String>>>,
    cancel_flag: Arc<AtomicBool>,
}

impl UpdateManager {
    pub fn new(storage_dir: &Path) -> Self {
        Self::with_config(storage_dir, UpdateManagerConfig::default())
    }

    pub fn try_new(storage_dir: &Path) -> Result<Self, String> {
        Self::try_with_config(storage_dir, UpdateManagerConfig::default())
    }

    pub fn with_config(storage_dir: &Path, config: UpdateManagerConfig) -> Self {
        Self::init_internal(
            storage_dir,
            config,
            Arc::new(KeyringAnchorTrustStore),
            false,
        )
        .unwrap_or_else(|_| unreachable!())
    }

    pub fn try_with_config(
        storage_dir: &Path,
        config: UpdateManagerConfig,
    ) -> Result<Self, String> {
        Self::init_internal(storage_dir, config, Arc::new(KeyringAnchorTrustStore), true)
    }

    pub fn with_config_and_trust_store(
        storage_dir: &Path,
        config: UpdateManagerConfig,
        trust_store: Arc<dyn AnchorTrustStore>,
    ) -> Self {
        Self::init_internal(storage_dir, config, trust_store, false)
            .unwrap_or_else(|_| unreachable!())
    }

    pub fn try_with_config_and_trust_store(
        storage_dir: &Path,
        config: UpdateManagerConfig,
        trust_store: Arc<dyn AnchorTrustStore>,
    ) -> Result<Self, String> {
        Self::init_internal(storage_dir, config, trust_store, true)
    }

    fn init_internal(
        storage_dir: &Path,
        config: UpdateManagerConfig,
        trust_store: Arc<dyn AnchorTrustStore>,
        fail_on_persistence_error: bool,
    ) -> Result<Self, String> {
        let updates_dir = storage_dir.join("Updates");
        let vault_namespace = compute_vault_namespace(&updates_dir);
        let mut persistence_error: Option<String> = None;

        for sub in ["downloads", "staged", "backups"] {
            if let Err(e) = std::fs::create_dir_all(updates_dir.join(sub)) {
                let msg = format!(
                    "Failed creating OTA directory '{}': {e}",
                    updates_dir.join(sub).display()
                );
                tracing::error!(target: "celestial_ota", "{msg}");
                if fail_on_persistence_error {
                    return Err(msg);
                }
                persistence_error = Some(msg);
                break;
            }
        }

        let probe = Self::probe_trust_store(trust_store.as_ref(), &vault_namespace);
        let vault_key = probe.key;
        let vault_floor = probe.floor;
        let anchor_mode = probe.mode;
        let trust_store_backend = probe.backend;
        let trust_store_error = probe.error;
        let vault_corrupted = matches!(probe.state, VaultProbeState::Corrupted(_));
        let vault_unavailable = matches!(probe.state, VaultProbeState::Unavailable(_));
        let existing_anchor_authenticated = Self::anchor_has_mac(&updates_dir);
        let vault_policy_blocked = vault_unavailable
            && (config.require_authenticated_trust_store || existing_anchor_authenticated);

        let (mut persisted, load_corrupted, load_err) = Self::load_persisted_strict(
            &updates_dir,
            persistence_error.is_none(),
            vault_key.as_ref(),
            vault_floor.as_ref(),
        );
        let mut state_corrupted = load_corrupted || persisted.state_corrupted || vault_corrupted;
        let mut recovery_required =
            load_corrupted || persisted.recovery_required || vault_corrupted;
        let mut initial_err = if vault_corrupted || vault_policy_blocked {
            trust_store_error.clone()
        } else {
            load_err
                .clone()
                .or_else(|| persisted.recovery_reason.clone())
        };
        if vault_corrupted {
            persisted.state_corrupted = true;
            persisted.recovery_required = true;
            persisted.recovery_reason = trust_store_error.clone();
            state_corrupted = true;
            recovery_required = true;
        }

        let (mut initial_phase, mut initial_msg) = if let Some(ref p_err) = persistence_error {
            (
                "error".to_string(),
                format!("OTA persistence unavailable; updates disabled until resolved: {p_err}"),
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
                    persisted.staged_sha256 = None;
                    persisted.staged_package_kind = None;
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
                if contained {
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
                        persisted.staged_sha256 = None;
                        persisted.staged_package_kind = None;
                        did_mutate_state = true;
                    }
                } else {
                    persisted.staged_path = None;
                    persisted.staged_version = None;
                    persisted.staged_build = None;
                    persisted.staged_sha256 = None;
                    persisted.staged_package_kind = None;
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
            runtime: Arc::new(Mutex::new(RuntimeState {
                phase: initial_phase,
                persisted,
                latest_manifest: None,
                latest_asset: None,
                downloaded_bytes: initial_downloaded,
                total_bytes: initial_total,
                last_error: initial_err,
                message: initial_msg,
                state_corrupted,
                recovery_required,
                persistence_error: persistence_error.clone(),
                anchor_protection_mode: anchor_mode,
                trust_store_backend,
                trust_store_error,
            })),
            active_op: Arc::new(Mutex::new(None)),
            cancel_flag: Arc::new(AtomicBool::new(false)),
        };

        if did_mutate_state && persistence_error.is_none() {
            let snapshot_to_save = manager.runtime.lock().unwrap().persisted.clone();
            match manager.save_persisted(&snapshot_to_save) {
                Ok(()) => {
                    if pending_clear_install_status {
                        clear_install_status(&updates_dir);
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
                    let mut g = manager.runtime.lock().unwrap();
                    let (orig_persisted, orig_corrupted, _) = Self::load_persisted_strict(
                        &updates_dir,
                        false,
                        vault_key.as_ref(),
                        vault_floor.as_ref(),
                    );
                    g.persisted = orig_persisted;
                    g.state_corrupted = state_corrupted || orig_corrupted;
                    g.recovery_required = recovery_required || orig_corrupted;
                    g.persistence_error = Some(msg.clone());
                    g.phase = "error".to_string();
                    g.last_error = Some(msg.clone());
                    g.message = msg;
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
                    floor: None,
                    mode: "vault_corrupted".to_string(),
                    backend,
                    error: Some(e.clone()),
                    state: VaultProbeState::Corrupted(e),
                };
            }
            Err(e) => {
                return VaultProbeResult {
                    key: None,
                    floor: None,
                    mode: "unauthenticated_local".to_string(),
                    backend,
                    error: Some(e.clone()),
                    state: VaultProbeState::Unavailable(e),
                };
            }
        };
        let floor = match store.load_floor(namespace) {
            Ok(Some(json)) => match serde_json::from_str::<ReplayAnchor>(&json) {
                Ok(parsed) => Some(parsed),
                Err(pe) => {
                    let msg = format!(
                        "{VAULT_CORRUPTED_PREFIX} Stored OS vault replay floor JSON is corrupted: {pe}"
                    );
                    return VaultProbeResult {
                        key,
                        floor: None,
                        mode: "vault_corrupted".to_string(),
                        backend,
                        error: Some(msg.clone()),
                        state: VaultProbeState::Corrupted(msg),
                    };
                }
            },
            Ok(None) => None,
            Err(e) if e.starts_with(VAULT_CORRUPTED_PREFIX) => {
                return VaultProbeResult {
                    key,
                    floor: None,
                    mode: "vault_corrupted".to_string(),
                    backend,
                    error: Some(e.clone()),
                    state: VaultProbeState::Corrupted(e),
                };
            }
            Err(e) => {
                return VaultProbeResult {
                    key,
                    floor: None,
                    mode: "unauthenticated_local".to_string(),
                    backend,
                    error: Some(e.clone()),
                    state: VaultProbeState::Unavailable(e),
                };
            }
        };
        VaultProbeResult {
            key,
            floor,
            mode: store.mode_label().to_string(),
            backend,
            error: None,
            state: VaultProbeState::Ready,
        }
    }

    fn ensure_or_create_vault_key(&self) -> Result<Option<[u8; 32]>, String> {
        match self.trust_store.load_key(&self.vault_namespace) {
            Ok(Some(k)) => Ok(Some(k)),
            Ok(None) => {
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

    fn anchor_has_mac(updates_dir: &Path) -> bool {
        let anchor_path = Self::replay_anchor_path(updates_dir);
        let Ok(raw) = std::fs::read_to_string(anchor_path) else {
            return false;
        };
        let Ok(env) = serde_json::from_str::<AuthenticatedReplayAnchor>(&raw) else {
            return false;
        };
        env.format == ANCHOR_ENVELOPE_FORMAT && env.mac_hex.is_some()
    }

    fn recovery_ledger_path(updates_dir: &Path) -> PathBuf {
        updates_dir.join(RECOVERY_LEDGER_NAME)
    }

    fn load_and_verify_recovery_ledger(
        updates_dir: &Path,
        vault_key: Option<&[u8; 32]>,
        pinned_sha256: Option<&str>,
        min_count: u64,
    ) -> Result<Option<RecoveryLedger>, String> {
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
        let meta = std::fs::metadata(&path)
            .map_err(|e| format!("Failed inspecting recovery ledger metadata: {e}"))?;
        if meta.len() > MAX_RECOVERY_LEDGER_BYTES {
            return Err(format!(
                "Recovery ledger exceeds maximum allowed size ({} > {MAX_RECOVERY_LEDGER_BYTES} bytes).",
                meta.len()
            ));
        }
        let raw_bytes =
            std::fs::read(&path).map_err(|e| format!("Failed reading recovery ledger: {e}"))?;
        if let Some(expected_sha) = pinned_sha256 {
            let actual_sha = hex::encode(sha256_bytes(&raw_bytes));
            if !constant_time_eq(
                actual_sha.as_bytes(),
                expected_sha.trim().to_ascii_lowercase().as_bytes(),
            ) {
                return Err(
                    "Recovery ledger SHA-256 does not match OS vault pin (possible tampering or mid-recovery crash)."
                        .to_string(),
                );
            }
        }
        let env: AuthenticatedRecoveryLedger = serde_json::from_slice(&raw_bytes)
            .map_err(|e| format!("Recovery ledger envelope is malformed JSON: {e}"))?;
        if env.format != RECOVERY_LEDGER_FORMAT {
            return Err(format!(
                "Unexpected recovery ledger format '{}'.",
                env.format
            ));
        }
        let payload_b64 = env.payload_b64.trim();
        if let Some(key) = vault_key {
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
        let decoded = BASE64
            .decode(payload_b64.as_bytes())
            .map_err(|_| "Recovery ledger base64 payload is malformed.".to_string())?;
        let ledger: RecoveryLedger = serde_json::from_slice(&decoded)
            .map_err(|e| format!("Recovery ledger JSON payload is invalid: {e}"))?;
        if (ledger.entries.len() as u64) < min_count {
            return Err(format!(
                "Recovery ledger entry count ({}) is lower than trusted count ({min_count}).",
                ledger.entries.len()
            ));
        }
        Ok(Some(ledger))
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
        let Ok(canon_dir) = std::fs::canonicalize(allowed_dir) else {
            return false;
        };
        let Ok(canon_file) = std::fs::canonicalize(candidate) else {
            return false;
        };
        canon_file.starts_with(&canon_dir)
    }

    fn atomic_write_file(dir: &Path, target_name: &str, bytes: &[u8]) -> Result<(), String> {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("Failed creating updates directory: {e}"))?;
        let target = dir.join(target_name);
        let tmp = dir.join(format!(
            ".{target_name}.{}.{}.tmp",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        let mut f = File::create(&tmp)
            .map_err(|e| format!("Failed creating temporary file '{target_name}': {e}"))?;
        f.write_all(bytes).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("Failed writing temporary file '{target_name}': {e}")
        })?;
        f.flush().map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("Failed flushing temporary file '{target_name}': {e}")
        })?;
        f.sync_all().map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("Failed syncing temporary file '{target_name}': {e}")
        })?;
        drop(f);
        if let Err(e) = std::fs::rename(&tmp, &target) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!(
                "Failed atomically replacing '{target_name}' (previous file preserved): {e}"
            ));
        }
        #[cfg(unix)]
        if let Ok(dir_f) = File::open(dir) {
            let _ = dir_f.sync_all();
        }
        Ok(())
    }

    fn list_quarantined_state_files(updates_dir: &Path) -> Vec<String> {
        let mut out = Vec::new();
        if let Ok(entries) = std::fs::read_dir(updates_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with("state.json.corrupt-")
                    || name.starts_with(".replay_anchor.json.corrupt-")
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
            || updates_dir.join("install_status.json").exists()
            || !Self::list_quarantined_state_files(updates_dir).is_empty()
            || Self::dir_has_entries(&updates_dir.join("staged"))
            || Self::dir_has_entries(&updates_dir.join("downloads"))
            || Self::dir_has_entries(&updates_dir.join("backups"))
    }

    fn parse_replay_anchor(
        raw: &str,
        vault_key: Option<&[u8; 32]>,
    ) -> Result<ReplayAnchor, String> {
        if let Ok(env) = serde_json::from_str::<AuthenticatedReplayAnchor>(raw) {
            if env.format == ANCHOR_ENVELOPE_FORMAT {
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
                }
                let decoded = BASE64
                    .decode(payload_b64.as_bytes())
                    .map_err(|_| "Replay anchor base64 payload is malformed.".to_string())?;
                return serde_json::from_slice::<ReplayAnchor>(&decoded)
                    .map_err(|e| format!("Replay anchor JSON payload invalid: {e}"));
            }
        }
        // Reject downgrade from vault-authenticated anchor format to legacy unauthenticated JSON!
        if vault_key.is_some() {
            return Err(
                "Unauthenticated legacy replay anchor rejected while OS vault key is active (possible tampering/downgrade)."
                    .to_string(),
            );
        }
        serde_json::from_str::<ReplayAnchor>(raw)
            .map_err(|e| format!("Legacy replay anchor invalid: {e}"))
    }

    fn load_replay_anchor(
        updates_dir: &Path,
        allow_quarantine: bool,
        vault_key: Option<&[u8; 32]>,
    ) -> (Option<ReplayAnchor>, bool, Option<String>) {
        let path = Self::replay_anchor_path(updates_dir);
        if !path.exists() {
            return (None, false, None);
        }
        let raw = match std::fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) => {
                return (
                    None,
                    true,
                    Some(format!("Failed reading OTA replay anchor: {e}")),
                );
            }
        };
        match Self::parse_replay_anchor(&raw, vault_key) {
            Ok(anchor) => (Some(anchor), false, None),
            Err(e) => {
                let detail = if allow_quarantine {
                    let ts = chrono::Utc::now().timestamp_millis();
                    let qname = format!("{REPLAY_ANCHOR_NAME}.corrupt-{ts}");
                    let _ = std::fs::rename(&path, updates_dir.join(&qname));
                    format!("Corrupt/tampered OTA replay anchor quarantined to {qname}: {e}")
                } else {
                    format!("Corrupt/tampered OTA replay anchor detected: {e}")
                };
                (None, true, Some(detail))
            }
        }
    }

    /// Detects whether `candidate` regressed below `reference` in ANY channel's `(sequence, version, build)`.
    fn has_floor_regression(
        candidate: &PersistedUpdateState,
        reference: &ReplayAnchor,
    ) -> Option<String> {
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
                if let Some(ref_ver_s) = reference.last_version_by_channel.get(ch) {
                    let ref_build = reference
                        .last_build_by_channel
                        .get(ch)
                        .copied()
                        .unwrap_or(0);
                    let cand_ver_s = candidate.last_version_by_channel.get(ch);
                    let cand_build = candidate
                        .last_build_by_channel
                        .get(ch)
                        .copied()
                        .unwrap_or(0);
                    if let (Some(cv_s), Ok(rv)) = (cand_ver_s, parse_semver_strict(ref_ver_s)) {
                        if let Ok(cv) = parse_semver_strict(cv_s) {
                            if cmp_version_with_build(&cv, cand_build, &rv, ref_build)
                                == Ordering::Less
                            {
                                return Some(format!(
                                    "Anti-replay version/build regression detected for channel '{ch}' at sequence {cand_seq}: ({cv} build {cand_build}) < trusted ({rv} build {ref_build})."
                                ));
                            }
                        }
                    } else if cand_ver_s.is_none() {
                        return Some(format!(
                            "Anti-replay version metadata missing for channel '{ch}' at sequence {cand_seq}."
                        ));
                    }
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
                        state.last_version_by_channel.insert(ch.clone(), v.clone());
                    }
                    state.last_build_by_channel.insert(ch.clone(), prev_build);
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
                    state.consumed_recovery_ledger_sha256 = Some(digest.clone());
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
        allow_quarantine: bool,
        vault_key: Option<&[u8; 32]>,
        vault_floor: Option<&ReplayAnchor>,
    ) -> (PersistedUpdateState, bool, Option<String>) {
        let (anchor_opt, anchor_corrupt, anchor_err) =
            Self::load_replay_anchor(updates_dir, allow_quarantine, vault_key);
        let path = Self::state_path(updates_dir);
        let sentinel_exists = Self::initialized_sentinel_path(updates_dir).exists();
        let existing_quarantined = Self::list_quarantined_state_files(updates_dir);

        let apply_trusted_floors = |state: &mut PersistedUpdateState| {
            if let Some(ref anchor) = anchor_opt {
                Self::merge_replay_floors(state, anchor);
            }
            if let Some(vf) = vault_floor {
                Self::merge_replay_floors(state, vf);
            }
        };

        if !path.exists() {
            if Self::has_prior_initialization_evidence(updates_dir)
                || anchor_corrupt
                || vault_floor.is_some()
            {
                let mut state = PersistedUpdateState {
                    state_corrupted: true,
                    recovery_required: true,
                    quarantined_state_files: existing_quarantined,
                    recovery_reason: anchor_err.or_else(|| {
                        Some(
                            "OTA state.json is missing on a previously initialized installation; anti-replay history cannot be trusted until explicitly recovered."
                                .to_string(),
                        )
                    }),
                    ..Default::default()
                };
                apply_trusted_floors(&mut state);
                let err = state.recovery_reason.clone();
                return (state, true, err);
            }
            return (PersistedUpdateState::default(), false, None);
        }

        let raw = match std::fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) => {
                let mut state = PersistedUpdateState {
                    state_corrupted: true,
                    recovery_required: true,
                    quarantined_state_files: existing_quarantined,
                    recovery_reason: Some(format!("Failed reading update state file: {e}")),
                    ..Default::default()
                };
                apply_trusted_floors(&mut state);
                let err = state.recovery_reason.clone();
                return (state, true, err);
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
                if !sentinel_exists
                    && (anchor_opt.is_some()
                        || !s.last_sequence_by_channel.is_empty()
                        || vault_floor.is_some())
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
                        || vault_floor.is_some())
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
                if let Some(vf) = vault_floor {
                    if let Some(reg) = Self::has_floor_regression(&s, vf) {
                        tamper_reasons.push(format!("Vault check failed: {reg}"));
                    }
                    if let Some(ref anchor) = anchor_opt {
                        let anchor_as_state = PersistedUpdateState {
                            last_sequence_by_channel: anchor.last_sequence_by_channel.clone(),
                            last_version_by_channel: anchor.last_version_by_channel.clone(),
                            last_build_by_channel: anchor.last_build_by_channel.clone(),
                            recovery_generation: anchor.recovery_generation,
                            consumed_recovery_count: anchor.consumed_recovery_count,
                            ..Default::default()
                        };
                        if let Some(reg) = Self::has_floor_regression(&anchor_as_state, vf) {
                            tamper_reasons.push(format!("Anchor rollback vs OS vault: {reg}"));
                        }
                    }
                }

                // Always merge highest trusted floors (never downgrade floor!).
                apply_trusted_floors(&mut s);

                // Verify durable recovery ledger integrity whenever recoveries have been recorded.
                let pinned_ledger_sha = vault_floor
                    .and_then(|vf| vf.consumed_recovery_ledger_sha256.as_deref())
                    .or(s.consumed_recovery_ledger_sha256.as_deref());
                let min_ledger_count = vault_floor
                    .map(|vf| vf.consumed_recovery_count)
                    .unwrap_or(0)
                    .max(s.consumed_recovery_count);
                if let Err(ledger_err) = Self::load_and_verify_recovery_ledger(
                    updates_dir,
                    vault_key,
                    pinned_ledger_sha,
                    min_ledger_count,
                ) {
                    tamper_reasons.push(ledger_err);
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
                let msg = if allow_quarantine {
                    let ts = chrono::Utc::now().timestamp_millis();
                    let qname = format!("state.json.corrupt-{ts}");
                    let qpath = updates_dir.join(&qname);
                    match std::fs::rename(&path, &qpath) {
                        Ok(()) => {
                            quarantined.push(qname.clone());
                            format!("Corrupt update state quarantined to {qname}: {e}")
                        }
                        Err(re) => {
                            format!("Corrupt update state detected (quarantine rename failed: {re}): {e}")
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
                    recovery_reason: Some(msg.clone()),
                    ..Default::default()
                };
                apply_trusted_floors(&mut state);
                (state, true, Some(msg))
            }
        }
    }

    /// Atomically persists `state.json`, `.initialized`, authenticated `.replay_anchor.json`,
    /// and the independent OS-vault replay floor snapshot (when vault backend is available).
    fn save_persisted(&self, persisted: &PersistedUpdateState) -> Result<(), String> {
        let json = serde_json::to_string_pretty(persisted)
            .map_err(|e| format!("Failed serializing update state: {e}"))?;
        Self::atomic_write_file(&self.updates_dir, STATE_FILE_NAME, json.as_bytes())?;

        if !Self::initialized_sentinel_path(&self.updates_dir).exists() {
            let sentinel = serde_json::json!({
                "initialized": true,
                "timestamp_ms": chrono::Utc::now().timestamp_millis(),
            })
            .to_string();
            Self::atomic_write_file(
                &self.updates_dir,
                INITIALIZED_SENTINEL_NAME,
                sentinel.as_bytes(),
            )?;
        }

        // Update replay anchor & OS-vault floor ONLY when state is trusted!
        if !persisted.state_corrupted && !persisted.recovery_required {
            let anchor = ReplayAnchor {
                last_sequence_by_channel: persisted.last_sequence_by_channel.clone(),
                last_version_by_channel: persisted.last_version_by_channel.clone(),
                last_build_by_channel: persisted.last_build_by_channel.clone(),
                recovery_generation: persisted.recovery_generation,
                consumed_recovery_count: persisted.consumed_recovery_count,
                consumed_recovery_ledger_sha256: persisted.consumed_recovery_ledger_sha256.clone(),
                consumed_recovery_ids: persisted.consumed_recovery_ids.clone(),
                updated_at_ms: chrono::Utc::now().timestamp_millis(),
            };
            let anchor_raw = serde_json::to_string(&anchor)
                .map_err(|e| format!("Failed serializing OTA replay anchor: {e}"))?;
            let payload_b64 = BASE64.encode(anchor_raw.as_bytes());
            let maybe_key = self.ensure_or_create_vault_key()?;
            if maybe_key.is_none() && Self::anchor_has_mac(&self.updates_dir) {
                return Err(
                    "Refusing to downgrade an OS-vault-authenticated replay anchor to unauthenticated format while the OS vault is unavailable."
                        .to_string(),
                );
            }
            let mac_hex = match maybe_key {
                Some(ref key) => Some(hmac_sha256_hex(key, payload_b64.as_bytes())?),
                None => None,
            };
            let envelope = AuthenticatedReplayAnchor {
                format: ANCHOR_ENVELOPE_FORMAT.to_string(),
                payload_b64,
                mac_hex,
            };
            let envelope_json = serde_json::to_string_pretty(&envelope)
                .map_err(|e| format!("Failed serializing authenticated replay anchor: {e}"))?;
            Self::atomic_write_file(
                &self.updates_dir,
                REPLAY_ANCHOR_NAME,
                envelope_json.as_bytes(),
            )?;

            if maybe_key.is_some() {
                let vault_snapshot = VaultFloorSnapshot::from_anchor(&anchor);
                let vault_raw = serde_json::to_string(&vault_snapshot)
                    .map_err(|e| format!("Failed serializing compact OS vault floor: {e}"))?;
                self.trust_store
                    .store_floor(&self.vault_namespace, &vault_raw)?;
            }
        }
        Ok(())
    }

    fn ensure_state_trusted(&self, g: &RuntimeState, action: &str) -> Result<(), String> {
        if let Some(ref p_err) = g.persistence_error {
            return Err(format!(
                "Cannot {action}: OTA persistence is unavailable ({p_err})."
            ));
        }
        if g.anchor_protection_mode == "vault_corrupted" {
            return Err(format!(
                "Cannot {action}: OS credential vault OTA entry is corrupted and locked fail-closed ({}).",
                g.trust_store_error.as_deref().unwrap_or("corrupted vault secret")
            ));
        }
        if self.config.require_authenticated_trust_store
            && g.anchor_protection_mode != "os_vault_hmac"
        {
            return Err(format!(
                "Cannot {action}: authenticated OS trust store is required on this platform but unavailable ({}).",
                g.trust_store_error.as_deref().unwrap_or(&g.anchor_protection_mode)
            ));
        }
        if g.state_corrupted || g.recovery_required {
            return Err(format!(
                "Cannot {action}: OTA anti-replay state is corrupted, tampered, or missing after initialization and locked fail-closed. Explicit recovery authorization is required."
            ));
        }
        Ok(())
    }

    fn record_persistence_failure(&self, g: &mut RuntimeState, err: &str) {
        let msg = format!("OTA persistence error: {err}");
        tracing::error!(target: "celestial_ota", "{msg}");
        g.persistence_error = Some(msg.clone());
        g.phase = "error".to_string();
        g.last_error = Some(msg.clone());
        g.message = msg;
    }

    /// Explicitly recovers from corrupted, tampered, or missing OTA state.
    ///
    /// Security invariants:
    /// - Cannot be triggered passively by downloading or checking a manifest.
    /// - Requires `explicit_acknowledge_quarantine == true`, non-empty `reason`, and a fresh
    ///   one-time `authorization_id` (consumed & stored in both `state.json` and OS vault).
    /// - Never deletes quarantined `*.corrupt-*` files.
    /// - Never lowers floors below surviving local, anchor, or OS-vault floors.
    /// - Rejects artificially huge manual floors (`> existing + 10_000`, or `> 1_000_000` with no floor).
    /// - Distinguishes `"signed_manifest"` recovery from `"external_trusted_floor"` recovery.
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
        if auth.reason.trim().is_empty() {
            return Err("A non-empty recovery authorization reason is required.".to_string());
        }
        let auth_id = auth
            .authorization_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                "A unique non-empty `authorization_id` nonce is required for recovery.".to_string()
            })?
            .to_string();
        if auth_id.len() > 128 || auth_id.chars().any(char::is_control) {
            return Err("Invalid recovery `authorization_id` format or length.".to_string());
        }

        // Re-read independent vault state & floor immediately so concurrent tampering/lock is caught.
        let probe = Self::probe_trust_store(self.trust_store.as_ref(), &self.vault_namespace);
        let vault_key = match probe.state {
            VaultProbeState::Corrupted(ref err) => {
                return Err(format!(
                    "Cannot recover OTA state while OS credential vault entry is corrupted: {err}"
                ));
            }
            VaultProbeState::Unavailable(ref err) => {
                if self.config.require_authenticated_trust_store
                    || Self::anchor_has_mac(&self.updates_dir)
                {
                    return Err(format!(
                        "Cannot recover OTA state while authenticated OS trust store is unavailable (fail-closed): {err}"
                    ));
                }
                None
            }
            VaultProbeState::Ready => match probe.key {
                Some(k) => Some(k),
                None => self.ensure_or_create_vault_key()?,
            },
        };
        let vault_floor = probe.floor;

        let mut g = self.runtime.lock().unwrap();
        g.anchor_protection_mode = probe.mode;
        g.trust_store_backend = probe.backend;
        g.trust_store_error = probe.error;
        let active_channel = g.persisted.channel;
        let ch_key = active_channel.as_str().to_string();
        let mut next = g.persisted.clone();
        if let Some(ref vf) = vault_floor {
            Self::merge_replay_floors(&mut next, vf);
        }

        if let Some(expected_gen) = auth.expected_recovery_generation {
            if expected_gen != next.recovery_generation {
                return Err(format!(
                    "Recovery authorization generation mismatch (expected {expected_gen}, current {}).",
                    next.recovery_generation
                ));
            }
        }

        // Load and strictly verify the durable recovery ledger pinned by the OS vault.
        let pinned_ledger_sha = vault_floor
            .as_ref()
            .and_then(|vf| vf.consumed_recovery_ledger_sha256.as_deref())
            .or(next.consumed_recovery_ledger_sha256.as_deref());
        let min_ledger_count = vault_floor
            .as_ref()
            .map(|vf| vf.consumed_recovery_count)
            .unwrap_or(0)
            .max(next.consumed_recovery_count);
        let mut ledger = Self::load_and_verify_recovery_ledger(
            &self.updates_dir,
            vault_key.as_ref(),
            pinned_ledger_sha,
            min_ledger_count,
        )?
        .unwrap_or_default();

        // Seed any legacy consumed IDs into the durable ledger before uniqueness checking.
        for legacy_id in &next.consumed_recovery_ids {
            let legacy_hash = compute_recovery_id_hash(legacy_id);
            if !ledger.entries.iter().any(|e| e.id_hash == legacy_hash) {
                ledger.entries.push(RecoveryLedgerEntry {
                    id_hash: legacy_hash,
                    generation: next.recovery_generation,
                    channel: ch_key.clone(),
                    mode: "legacy_migrated".to_string(),
                    binding_hash: String::new(),
                    committed_at_ms: next.recovered_at_ms,
                });
            }
        }

        let auth_id_hash = compute_recovery_id_hash(&auth_id);
        if ledger.entries.iter().any(|e| e.id_hash == auth_id_hash)
            || next.consumed_recovery_ids.iter().any(|id| id == &auth_id)
        {
            return Err(format!(
                "Recovery authorization '{auth_id}' has already been used (durable ledger replay rejected)."
            ));
        }

        // Merge caller-supplied floors with strict lower AND upper bounds (prevents rollback & DoS).
        for (ch, seq) in &auth.minimum_sequence_by_channel {
            let parsed_ch = UpdateChannel::parse_strict(ch)?;
            let k = parsed_ch.as_str().to_string();
            let existing = next.last_sequence_by_channel.get(&k).copied().unwrap_or(0);
            if *seq == 0 {
                return Err(format!("Recovery sequence floor for '{k}' must be >= 1."));
            }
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
            next.last_sequence_by_channel.insert(k, *seq);
        }

        let now_ms = chrono::Utc::now().timestamp_millis();
        let (recovery_mode, target_spec) = if let Some(ref b64_env) = auth.signed_manifest_b64 {
            let env_bytes = BASE64
                .decode(b64_env.trim().as_bytes())
                .map_err(|_| "Malformed base64 signed manifest for recovery.".to_string())?;
            let floor_seq = next
                .last_sequence_by_channel
                .get(&ch_key)
                .copied()
                .unwrap_or(0);
            let floor_ver = next
                .last_version_by_channel
                .get(&ch_key)
                .map(String::as_str);
            let floor_build = next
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
                now_ms,
                allow_insecure_loopback: self.config.allow_insecure_loopback,
                require_asset_signature: self.config.require_asset_signature,
            };
            let (manifest, _) = verify_and_decode_manifest_ctx(&env_bytes, &ctx)?;
            if manifest.sequence == floor_seq {
                if let (Some(fv_s), Ok(cand_v)) =
                    (floor_ver, parse_semver_strict(&manifest.version))
                {
                    if let Ok(fv) = parse_semver_strict(fv_s) {
                        if cmp_version_with_build(&cand_v, manifest.build_number, &fv, floor_build)
                            == Ordering::Less
                        {
                            return Err(format!(
                                "Recovery manifest substitution rejected at sequence {} ({} build {} < trusted {} build {}).",
                                manifest.sequence, manifest.version, manifest.build_number, fv_s, floor_build
                            ));
                        }
                    }
                }
            }
            next.last_sequence_by_channel
                .insert(ch_key.clone(), manifest.sequence);
            next.last_version_by_channel
                .insert(ch_key.clone(), manifest.version.clone());
            next.last_build_by_channel
                .insert(ch_key.clone(), manifest.build_number);
            (
                "signed_manifest",
                format!(
                    "manifest:{}:{}:{}:{}",
                    manifest.sequence,
                    manifest.version,
                    manifest.build_number,
                    hex::encode(sha256_bytes(&env_bytes))
                ),
            )
        } else {
            let ch_floor = next
                .last_sequence_by_channel
                .get(&ch_key)
                .copied()
                .unwrap_or(0);
            if ch_floor == 0 {
                return Err(format!(
                    "Recovery without a signed manifest requires an explicit minimum_sequence_by_channel['{ch_key}'] >= 1."
                ));
            }
            (
                "external_trusted_floor",
                format!("floor:{ch_key}:{ch_floor}"),
            )
        };

        let next_gen = next.recovery_generation.saturating_add(1);
        let binding_hash = compute_recovery_binding_hash(
            &auth_id,
            auth.expected_recovery_generation,
            next_gen,
            &ch_key,
            recovery_mode,
            &target_spec,
        );
        ledger.entries.push(RecoveryLedgerEntry {
            id_hash: auth_id_hash,
            generation: next_gen,
            channel: ch_key.clone(),
            mode: recovery_mode.to_string(),
            binding_hash,
            committed_at_ms: now_ms,
        });
        let ledger_payload = serde_json::to_string(&ledger)
            .map_err(|e| format!("Failed serializing recovery ledger: {e}"))?;
        let ledger_b64 = BASE64.encode(ledger_payload.as_bytes());
        let ledger_mac = match vault_key {
            Some(ref key) => Some(hmac_sha256_hex(key, ledger_b64.as_bytes())?),
            None => None,
        };
        let ledger_env = AuthenticatedRecoveryLedger {
            format: RECOVERY_LEDGER_FORMAT.to_string(),
            payload_b64: ledger_b64,
            mac_hex: ledger_mac,
        };
        let ledger_bytes = serde_json::to_vec_pretty(&ledger_env)
            .map_err(|e| format!("Failed serializing recovery ledger envelope: {e}"))?;
        if ledger_bytes.len() as u64 > MAX_RECOVERY_LEDGER_BYTES {
            return Err("Recovery ledger would exceed maximum allowed size.".to_string());
        }
        let ledger_sha256 = hex::encode(sha256_bytes(&ledger_bytes));
        let ledger_count = ledger.entries.len() as u64;

        let quarantined = Self::list_quarantined_state_files(&self.updates_dir);
        for q in quarantined {
            if !next.quarantined_state_files.contains(&q) {
                next.quarantined_state_files.push(q);
            }
        }
        next.quarantined_state_files.sort();
        next.consumed_recovery_ids.push(auth_id);
        while next.consumed_recovery_ids.len() > MAX_CONSUMED_RECOVERY_IDS {
            next.consumed_recovery_ids.remove(0);
        }
        next.recovery_generation = next_gen;
        next.consumed_recovery_count = ledger_count;
        next.consumed_recovery_ledger_sha256 = Some(ledger_sha256.clone());
        next.state_corrupted = false;
        next.recovery_required = false;
        next.last_recovery_mode = Some(recovery_mode.to_string());
        next.recovery_reason = Some(format!(
            "Authorized recovery ({recovery_mode}, gen={next_gen}): {}",
            auth.reason.trim()
        ));
        next.recovered_at_ms = now_ms;

        next.partial_etag = None;
        next.partial_file_name = None;
        next.partial_sha256 = None;
        next.staged_path = None;
        next.staged_version = None;
        next.staged_build = None;
        next.staged_sha256 = None;
        next.staged_package_kind = None;

        // Crash-safe commit order:
        // 1. Durably persist `.recovery_ledger.json` FIRST (so `auth_id` cannot be reused after a crash).
        if let Err(err) =
            Self::atomic_write_file(&self.updates_dir, RECOVERY_LEDGER_NAME, &ledger_bytes)
        {
            self.record_persistence_failure(&mut g, &err);
            return Err(err);
        }
        // 2. Commit compact monotonic floor + ledger SHA-256 pin to the independent OS vault SECOND
        //    (before clearing `state_corrupted` on disk).
        if vault_key.is_some() {
            let vault_snapshot = VaultFloorSnapshot {
                last_sequence_by_channel: next.last_sequence_by_channel.clone(),
                last_version_by_channel: next.last_version_by_channel.clone(),
                last_build_by_channel: next.last_build_by_channel.clone(),
                recovery_generation: next_gen,
                consumed_recovery_count: ledger_count,
                consumed_recovery_ledger_sha256: Some(ledger_sha256),
                updated_at_ms: now_ms,
            };
            let vault_raw = serde_json::to_string(&vault_snapshot)
                .map_err(|e| format!("Failed serializing compact OS vault floor: {e}"))?;
            if let Err(err) = self
                .trust_store
                .store_floor(&self.vault_namespace, &vault_raw)
            {
                self.record_persistence_failure(&mut g, &err);
                return Err(format!(
                    "Failed committing recovery floor to OS vault (authorization remains consumed in ledger; state stays locked fail-closed): {err}"
                ));
            }
        }
        // 3. Only now clear `state_corrupted` / `recovery_required` and update `.replay_anchor.json`.
        if let Err(err) = self.save_persisted(&next) {
            self.record_persistence_failure(&mut g, &err);
            return Err(err);
        }

        g.persisted = next;
        g.latest_manifest = None;
        g.latest_asset = None;
        g.state_corrupted = false;
        g.recovery_required = false;
        g.persistence_error = None;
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
        let mut g = self.runtime.lock().unwrap();
        Self::ensure_state_trusted(self, &g, "switch update channel")?;
        if g.persisted.channel != channel {
            let mut next = g.persisted.clone();
            next.channel = channel;
            if let Err(err) = self.save_persisted(&next) {
                self.record_persistence_failure(&mut g, &err);
                return Err(err);
            }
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
        let mut g = self.runtime.lock().unwrap();
        if enabled {
            Self::ensure_state_trusted(self, &g, "enable automatic update checks")?;
        } else if let Some(ref p_err) = g.persistence_error {
            return Err(format!(
                "Cannot update auto_check: OTA persistence is unavailable ({p_err})."
            ));
        }
        let mut next = g.persisted.clone();
        next.auto_check = enabled;
        if let Err(err) = self.save_persisted(&next) {
            self.record_persistence_failure(&mut g, &err);
            return Err(err);
        }
        g.persisted = next;
        Ok(self.build_snapshot(&g))
    }

    pub fn defer_update(&self) -> Result<UpdateStatusSnapshot, String> {
        let _guard = OperationGuard::try_acquire(&self.active_op, "defer_update")?;
        let mut g = self.runtime.lock().unwrap();
        Self::ensure_state_trusted(self, &g, "defer update")?;
        let ver = g
            .latest_manifest
            .as_ref()
            .map(|m| m.version.clone())
            .or_else(|| g.persisted.staged_version.clone());
        if let Some(v) = ver {
            let mut next = g.persisted.clone();
            next.deferred_version = Some(v.clone());
            if let Err(err) = self.save_persisted(&next) {
                self.record_persistence_failure(&mut g, &err);
                return Err(err);
            }
            g.persisted = next;
            g.phase = "deferred".to_string();
            g.message = format!("Update {v} deferred until next manual install or restart.");
        }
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
        }
    }

    pub async fn check_for_updates(&self) -> Result<UpdateStatusSnapshot, String> {
        let _guard = OperationGuard::try_acquire(&self.active_op, "check_for_updates")?;
        let channel = {
            let mut g = self.runtime.lock().unwrap();
            Self::ensure_state_trusted(self, &g, "check for updates")?;
            g.phase = "checking".to_string();
            g.last_error = None;
            g.message = format!(
                "Checking {} channel for updates...",
                g.persisted.channel.as_str()
            );
            g.persisted.channel
        };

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

        let (last_seq, last_ver, last_build) = {
            let g = self.runtime.lock().unwrap();
            (
                g.persisted
                    .last_sequence_by_channel
                    .get(channel.as_str())
                    .copied()
                    .unwrap_or(0),
                g.persisted
                    .last_version_by_channel
                    .get(channel.as_str())
                    .cloned(),
                g.persisted
                    .last_build_by_channel
                    .get(channel.as_str())
                    .copied()
                    .unwrap_or(0),
            )
        };
        let now_ms = chrono::Utc::now().timestamp_millis();

        let ctx = ManifestValidationContext {
            expected_channel: channel,
            trusted_keys: &self.config.trusted_public_keys,
            revoked_key_ids: &self.config.revoked_key_ids,
            installed_version: &self.config.installed_version,
            installed_build: self.config.installed_build,
            installed_engine_version: &self.config.installed_engine_version,
            last_seen_sequence: last_seq,
            last_seen_version: last_ver.as_deref(),
            now_ms,
            allow_insecure_loopback: self.config.allow_insecure_loopback,
            require_asset_signature: self.config.require_asset_signature,
        };

        let (manifest, cmp) = match verify_and_decode_manifest_ctx(&bytes, &ctx) {
            Ok(res) => res,
            Err(err) => {
                let mut g = self.runtime.lock().unwrap();
                g.phase = "error".to_string();
                g.last_error = Some(err.clone());
                g.message = err.clone();
                return Err(err);
            }
        };

        if manifest.sequence == last_seq {
            if let Some(ref prev_ver_str) = last_ver {
                if let (Ok(prev_v), Ok(cand_v)) = (
                    parse_semver_strict(prev_ver_str),
                    parse_semver_strict(&manifest.version),
                ) {
                    if cmp_version_with_build(&cand_v, manifest.build_number, &prev_v, last_build)
                        == Ordering::Less
                    {
                        let err = format!(
                            "Update manifest replay/substitution detected at sequence {} (version {} build {} < {} build {}).",
                            manifest.sequence, manifest.version, manifest.build_number, prev_ver_str, last_build
                        );
                        let mut g = self.runtime.lock().unwrap();
                        g.phase = "error".to_string();
                        g.last_error = Some(err.clone());
                        g.message = err.clone();
                        return Err(err);
                    }
                }
            }
        }

        let mut g = self.runtime.lock().unwrap();
        let mut next = g.persisted.clone();
        next.last_checked_at_ms = now_ms;
        next.last_sequence_by_channel
            .insert(channel.as_str().to_string(), manifest.sequence);
        next.last_version_by_channel
            .insert(channel.as_str().to_string(), manifest.version.clone());
        next.last_build_by_channel
            .insert(channel.as_str().to_string(), manifest.build_number);

        if cmp != Ordering::Greater {
            if let Err(err) = self.save_persisted(&next) {
                self.record_persistence_failure(&mut g, &err);
                return Err(err);
            }
            g.persisted = next;
            g.phase = "up_to_date".to_string();
            g.latest_manifest = None;
            g.latest_asset = None;
            g.last_error = None;
            g.message = format!(
                "CELESTIAL Mail {} is up to date on the {} channel.",
                self.config.installed_version,
                channel.as_str()
            );
            return Ok(self.build_snapshot(&g));
        }

        let Some(asset) = select_best_asset(
            &manifest,
            &self.config.target_os,
            &self.config.target_arch,
            self.config.running_as_appimage,
        )
        .cloned() else {
            let msg = format!(
                "Update {} is available, but no compatible package exists for {}/{}.",
                manifest.version, self.config.target_os, self.config.target_arch
            );
            if let Err(err) = self.save_persisted(&next) {
                self.record_persistence_failure(&mut g, &err);
                return Err(err);
            }
            g.persisted = next;
            g.phase = "error".to_string();
            g.last_error = Some(msg.clone());
            g.message = msg.clone();
            return Err(msg);
        };

        if let Err(err) = self.save_persisted(&next) {
            self.record_persistence_failure(&mut g, &err);
            return Err(err);
        }
        g.persisted = next;
        g.total_bytes = asset.size_bytes;
        g.latest_manifest = Some(manifest.clone());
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
        Ok(self.build_snapshot(&g))
    }

    fn promote_verified_package(
        &self,
        part_path: &Path,
        safe_name: &str,
    ) -> Result<PathBuf, String> {
        let staged_dir = self.updates_dir.join("staged");
        std::fs::create_dir_all(&staged_dir)
            .map_err(|e| format!("Failed creating staged directory: {e}"))?;
        let dest = staged_dir.join(safe_name);
        let temp_dest = staged_dir.join(format!(".{safe_name}.promoting"));
        let prev_backup = self
            .updates_dir
            .join("backups")
            .join(format!("{safe_name}.prev"));

        if temp_dest.exists() {
            let _ = std::fs::remove_file(&temp_dest);
        }
        std::fs::rename(part_path, &temp_dest)
            .map_err(|e| format!("Failed moving verified download into staged area: {e}"))?;

        let had_existing = dest.exists();
        if had_existing {
            if prev_backup.exists() {
                let _ = std::fs::remove_file(&prev_backup);
            }
            if let Err(e) = std::fs::rename(&dest, &prev_backup) {
                let _ = std::fs::rename(&temp_dest, part_path);
                return Err(format!(
                    "Failed backing up previous staged update (previous package preserved): {e}"
                ));
            }
        }

        if let Err(e) = std::fs::rename(&temp_dest, &dest) {
            if had_existing && prev_backup.exists() {
                let _ = std::fs::rename(&prev_backup, &dest);
            }
            let _ = std::fs::rename(&temp_dest, part_path);
            return Err(format!(
                "Failed promoting verified update package (previous package preserved): {e}"
            ));
        }

        if prev_backup.exists() {
            let _ = std::fs::remove_file(&prev_backup);
        }
        Ok(dest)
    }

    pub async fn download_and_verify(&self) -> Result<UpdateStatusSnapshot, String> {
        let _guard = OperationGuard::try_acquire(&self.active_op, "download_and_verify")?;

        let (manifest, asset, saved_etag, allow_resume) = {
            let mut g = self.runtime.lock().unwrap();
            Self::ensure_state_trusted(self, &g, "download updates")?;
            let Some(m) = g.latest_manifest.clone() else {
                return Err("No update available to download. Check for updates first.".to_string());
            };
            let Some(a) = g.latest_asset.clone() else {
                return Err("No matching update package for this platform.".to_string());
            };
            let expected_sha_lower = a.sha256.trim().to_ascii_lowercase();
            let same_partial = g.persisted.partial_file_name.as_deref()
                == Some(a.file_name.as_str())
                && g.persisted.partial_sha256.as_deref() == Some(expected_sha_lower.as_str());
            let etag = if same_partial {
                g.persisted.partial_etag.clone()
            } else {
                None
            };
            g.phase = "downloading".to_string();
            g.last_error = None;
            g.total_bytes = a.size_bytes;
            g.message = format!("Downloading {}...", a.file_name);
            (m, a, etag, same_partial)
        };

        self.cancel_flag.store(false, AtomicOrdering::SeqCst);
        let safe_name = validate_safe_filename(&asset.file_name)?;
        let expected_sha = asset.sha256.trim().to_ascii_lowercase();
        let part_path = self
            .updates_dir
            .join("downloads")
            .join(format!("{safe_name}.part"));

        if !allow_resume && part_path.exists() {
            let _ = std::fs::remove_file(&part_path);
        }

        let rt_prog = self.runtime.clone();
        let rt_etag = self.runtime.clone();
        let mgr_for_etag = self.clone();
        let asset_name_for_etag = asset.file_name.clone();
        let expected_sha_for_etag = expected_sha.clone();
        let dl_res = download_file_resumable_with_etag(
            &asset.url,
            &part_path,
            asset.size_bytes,
            saved_etag.as_deref(),
            allow_resume,
            self.config.allow_insecure_loopback,
            Some(&self.cancel_flag),
            |etag| {
                if let Ok(mut g) = rt_etag.lock() {
                    let mut next = g.persisted.clone();
                    next.partial_etag = Some(etag.to_string());
                    next.partial_file_name = Some(asset_name_for_etag.clone());
                    next.partial_sha256 = Some(expected_sha_for_etag.clone());
                    match mgr_for_etag.save_persisted(&next) {
                        Ok(()) => g.persisted = next,
                        Err(err) => mgr_for_etag.record_persistence_failure(&mut g, &err),
                    }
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

        let outcome = match dl_res {
            Ok(o) => o,
            Err(err) => {
                let mut g = self.runtime.lock().unwrap();
                let mut next = g.persisted.clone();
                next.partial_file_name = Some(asset.file_name.clone());
                next.partial_sha256 = Some(expected_sha.clone());
                if err == "OTA_CANCELLED" {
                    if let Err(pe) = self.save_persisted(&next) {
                        self.record_persistence_failure(&mut g, &pe);
                        return Err(pe);
                    }
                    g.persisted = next;
                    g.phase = "available".to_string();
                    g.message = "Download paused. You can resume anytime.".to_string();
                    return Ok(self.build_snapshot(&g));
                }
                if let Err(pe) = self.save_persisted(&next) {
                    self.record_persistence_failure(&mut g, &pe);
                    return Err(format!("{err} (additionally failed saving state: {pe})"));
                }
                g.persisted = next;
                g.phase = "error".to_string();
                g.last_error = Some(err.clone());
                g.message = format!("Download failed: {err}");
                return Err(err);
            }
        };

        {
            let mut g = self.runtime.lock().unwrap();
            let mut next = g.persisted.clone();
            next.partial_etag = outcome.etag;
            next.partial_file_name = Some(asset.file_name.clone());
            next.partial_sha256 = Some(expected_sha.clone());
            if let Err(err) = self.save_persisted(&next) {
                self.record_persistence_failure(&mut g, &err);
                return Err(err);
            }
            g.persisted = next;
            g.phase = "verifying".to_string();
            g.message = format!("Verifying SHA-256 and signature for {}...", asset.file_name);
        }

        let (actual_sha_hex, actual_size) = match sha256_file_hex(&part_path) {
            Ok(res) => res,
            Err(err) => {
                let _ = std::fs::remove_file(&part_path);
                let mut g = self.runtime.lock().unwrap();
                g.phase = "error".to_string();
                g.last_error = Some(err.clone());
                g.message = err.clone();
                return Err(err);
            }
        };

        if !constant_time_eq(actual_sha_hex.as_bytes(), expected_sha.as_bytes())
            || actual_size != asset.size_bytes
        {
            let _ = std::fs::remove_file(&part_path);
            let err = format!(
                "Update package verification failed for '{}' (expected SHA-256 {}, got {}). Package rejected and deleted.",
                asset.file_name, expected_sha, actual_sha_hex
            );
            let mut g = self.runtime.lock().unwrap();
            let mut next = g.persisted.clone();
            next.partial_etag = None;
            next.partial_file_name = None;
            next.partial_sha256 = None;
            if let Err(pe) = self.save_persisted(&next) {
                self.record_persistence_failure(&mut g, &pe);
                return Err(format!("{err} (additionally failed saving state: {pe})"));
            }
            g.persisted = next;
            g.downloaded_bytes = 0;
            g.phase = "error".to_string();
            g.last_error = Some(err.clone());
            g.message = err.clone();
            return Err(err);
        }

        if let Some(ref sig_hex) = asset.signature_hex {
            if !sig_hex.trim().is_empty() {
                let digest_bytes = hex::decode(&actual_sha_hex)
                    .map_err(|e| format!("Internal digest decode error: {e}"))?;
                let sig_bytes = match parse_ed25519_signature_hex(sig_hex) {
                    Ok(b) => b,
                    Err(e) => {
                        let _ = std::fs::remove_file(&part_path);
                        return Err(e);
                    }
                };
                let verified = self
                    .config
                    .trusted_public_keys
                    .iter()
                    .filter(|(kid, _)| {
                        !self
                            .config
                            .revoked_key_ids
                            .iter()
                            .any(|r| r.trim() == kid.trim())
                    })
                    .any(|(_, pk)| verify_ed25519(pk, &digest_bytes, &sig_bytes));
                if !verified {
                    let _ = std::fs::remove_file(&part_path);
                    let err = format!(
                        "Asset Ed25519 signature verification failed for '{}'. Package deleted.",
                        asset.file_name
                    );
                    let mut g = self.runtime.lock().unwrap();
                    g.phase = "error".to_string();
                    g.last_error = Some(err.clone());
                    g.message = err.clone();
                    return Err(err);
                }
            } else if self.config.require_asset_signature {
                let _ = std::fs::remove_file(&part_path);
                return Err(format!(
                    "Missing required detached Ed25519 signature for '{}'.",
                    asset.file_name
                ));
            }
        } else if self.config.require_asset_signature {
            let _ = std::fs::remove_file(&part_path);
            return Err(format!(
                "Missing required detached Ed25519 signature for '{}'.",
                asset.file_name
            ));
        }

        let staged_path = self.promote_verified_package(&part_path, &safe_name)?;

        let mut g = self.runtime.lock().unwrap();
        let mut next = g.persisted.clone();
        next.partial_etag = None;
        next.partial_file_name = None;
        next.partial_sha256 = None;
        next.staged_version = Some(manifest.version.clone());
        next.staged_build = Some(manifest.build_number);
        next.staged_path = Some(staged_path.to_string_lossy().to_string());
        next.staged_sha256 = Some(actual_sha_hex);
        next.staged_package_kind = Some(asset.package_kind.clone());
        if let Err(err) = self.save_persisted(&next) {
            self.record_persistence_failure(&mut g, &err);
            return Err(err);
        }
        g.persisted = next;
        g.downloaded_bytes = actual_size;
        g.total_bytes = actual_size;
        g.phase = "ready_to_install".to_string();
        g.last_error = None;
        g.message = format!(
            "Update {} verified and staged. Install and restart when convenient.",
            manifest.version
        );
        Ok(self.build_snapshot(&g))
    }

    pub fn install_staged_update(&self, restart_after: bool) -> Result<String, String> {
        let _guard = OperationGuard::try_acquire(&self.active_op, "install_staged_update")?;

        let plan = {
            let g = self.runtime.lock().unwrap();
            Self::ensure_state_trusted(self, &g, "install update")?;
            let (Some(ver), Some(path), Some(sha), Some(kind)) = (
                g.persisted.staged_version.clone(),
                g.persisted.staged_path.clone(),
                g.persisted.staged_sha256.clone(),
                g.persisted.staged_package_kind.clone(),
            ) else {
                return Err("No verified update package is staged for installation.".to_string());
            };
            let staged_path = PathBuf::from(&path);
            if !Self::is_contained_in_dir(&staged_path, &self.updates_dir.join("staged")) {
                return Err(
                    "Refusing to install package outside the verified Updates/staged directory."
                        .to_string(),
                );
            }
            validate_install_compatibility(&self.config.target_os, &kind)?;
            InstallPlan {
                staged_path,
                package_kind: kind,
                expected_sha256: sha,
                version: ver,
                build_number: g.persisted.staged_build.unwrap_or(0),
                restart_after,
            }
        };

        let result = launch_verified_install(&plan, &self.updates_dir);
        let mut g = self.runtime.lock().unwrap();
        match result {
            Ok(msg) => {
                let mut next = g.persisted.clone();
                if self.config.target_os == "windows" || plan.package_kind == "appimage" {
                    next.pending_install_version = Some(plan.version.clone());
                    next.pending_install_build = Some(plan.build_number);
                    next.pending_install_previous_version =
                        Some(self.config.installed_version.clone());
                    next.pending_install_started_at_ms = chrono::Utc::now().timestamp_millis();
                    next.rollback_available_version = Some(self.config.installed_version.clone());
                    next.install_outcome = Some("scheduled".to_string());
                    if let Err(err) = self.save_persisted(&next) {
                        self.record_persistence_failure(&mut g, &err);
                        return Err(err);
                    }
                    g.phase = "scheduled".to_string();
                } else {
                    if let Err(err) = self.save_persisted(&next) {
                        self.record_persistence_failure(&mut g, &err);
                        return Err(err);
                    }
                    g.phase = "ready_to_install".to_string();
                }
                g.persisted = next;
                g.message = msg.clone();
                g.last_error = None;
                Ok(msg)
            }
            Err(err) => {
                g.phase = "install_failed".to_string();
                g.last_error = Some(err.clone());
                g.message = format!("Install failed: {err}");
                let mut next = g.persisted.clone();
                next.install_outcome = Some("failed".to_string());
                if let Err(pe) = self.save_persisted(&next) {
                    self.record_persistence_failure(&mut g, &pe);
                    return Err(format!("{err} (additionally failed saving state: {pe})"));
                }
                g.persisted = next;
                Err(err)
            }
        }
    }
}
