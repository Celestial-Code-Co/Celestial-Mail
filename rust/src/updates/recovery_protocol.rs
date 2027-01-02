//! Versioned, crash-safe OTA recovery protocol primitives (`VaultFloorV2`, `cvf2:` canonical
//! compact serialization, domain-separated vault key identity, v2 ledger and replay-anchor
//! envelopes, strict validation, and deterministic transaction reconstruction).
//!
//! Pure protocol layer with zero filesystem or OS keyring side effects so every invariant,
//! size bound, canonical encoding check, and state transition can be exhaustively verified.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};

use base64::engine::general_purpose::{STANDARD as BASE64_STD, URL_SAFE_NO_PAD as BASE64_URL};
use base64::Engine as _;
use serde::{Deserialize, Serialize};

use crate::updates::crypto::{
    constant_time_eq, hmac_sha256_hex, sha256_bytes, verify_hmac_sha256_hex, Sha256Hasher,
};
use crate::updates::manifest::{
    cmp_version_with_build, parse_semver_canonical, parse_semver_strict, UpdateChannel,
    MAX_SEMVER_BYTES,
};

pub const ANCHOR_ENVELOPE_FORMAT_V1: &str = "celestial-anchor-v1";
pub const ANCHOR_ENVELOPE_FORMAT_V2: &str = "celestial-anchor-v2";
pub const RECOVERY_LEDGER_FORMAT_V1: &str = "celestial-recovery-ledger-v1";
pub const RECOVERY_LEDGER_FORMAT_V2: &str = "celestial-recovery-ledger-v2";
pub const VAULT_FLOOR_V2_PREFIX: &str = "cvf2:";
pub const VAULT_FLOOR_V2_SCHEMA: u8 = 2;

/// Exact Windows Credential Manager `CRED_MAX_CREDENTIAL_BLOB_SIZE` in bytes (UTF-16LE).
pub const MAX_VAULT_FLOOR_UTF16_BYTES: usize = 2560;
/// Maximum ASCII/BMP characters that fit in 2560 UTF-16LE bytes.
pub const MAX_VAULT_FLOOR_ASCII_LEN: usize = MAX_VAULT_FLOOR_UTF16_BYTES / 2;
/// Maximum raw binary length before unpadded base64url + `cvf2:` prefix (`ceil(950/3)*4 + 5 = 1273 <= 1280`).
pub const MAX_VAULT_FLOOR_BINARY_BYTES: usize = 950;

pub const MAX_CHANNELS: usize = 3;
pub const MAX_CONSUMED_RECOVERY_IDS: usize = 64;
pub const MAX_RECOVERY_LEDGER_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_RECOVERY_LEDGER_ENTRIES: usize = 20_000;
pub const MAX_AUTH_ID_BYTES: usize = 128;
pub const MAX_REASON_BYTES: usize = 512;
pub const MAX_STATE_FILE_BYTES: u64 = 1024 * 1024;
pub const MAX_ANCHOR_FILE_BYTES: u64 = 256 * 1024;
pub const MAX_RECOVERY_MANIFEST_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_RECOVERY_CHANNEL_MAP_INPUT: usize = 16;
pub const MAX_MANUAL_SEQUENCE_STEP: u64 = 10_000;
pub const MAX_MANUAL_INITIAL_SEQUENCE: u64 = 1_000_000;

const KEY_ID_DOMAIN: &[u8] = b"celestial-vault-key-id-v1\0";
const RECOVERY_ID_DOMAIN: &[u8] = b"celestial-recovery-id-v1\0";
const RECOVERY_BIND_V2_DOMAIN: &str = "celestial-recovery-bind-v2";
const ANCHOR_V2_MAC_DOMAIN: &str = "celestial-anchor-v2";
const LEDGER_V2_MAC_DOMAIN: &str = "celestial-recovery-ledger-v2";

pub const ZERO_HASH_32: [u8; 32] = [0u8; 32];
pub const ZERO_HASH_HEX: &str = "0000000000000000000000000000000000000000000000000000000000000000";

const CHANNEL_BIT_STABLE: u8 = 1 << 0;
const CHANNEL_BIT_BETA: u8 = 1 << 1;
const CHANNEL_BIT_DEV: u8 = 1 << 2;
const CHANNEL_BITS_ALL: u8 = CHANNEL_BIT_STABLE | CHANNEL_BIT_BETA | CHANNEL_BIT_DEV;

const CH_FLAG_HAS_BUILD: u8 = 1 << 0;
const CH_FLAG_HAS_VERSION: u8 = 1 << 1;

const DIGEST_BIT_LEDGER_ENV: u8 = 1 << 0;
const DIGEST_BIT_LEDGER_PAYLOAD: u8 = 1 << 1;
const DIGEST_BIT_KEY_ID: u8 = 1 << 2;
const DIGEST_BIT_ANCHOR_ENV: u8 = 1 << 3;
const DIGEST_BITS_ALL: u8 =
    DIGEST_BIT_LEDGER_ENV | DIGEST_BIT_LEDGER_PAYLOAD | DIGEST_BIT_KEY_ID | DIGEST_BIT_ANCHOR_ENV;

const TX_FLAG_HAS_EXPECTED_GEN: u16 = 1 << 0;
const TX_FLAG_HAS_PREV_KEY_ID: u16 = 1 << 1;
const TX_FLAG_HAS_TARGET_KEY_ID: u16 = 1 << 2;
const TX_FLAG_HAS_TARGET_LEDGER_ENV: u16 = 1 << 3;
const TX_FLAG_HAS_TARGET_LEDGER_PAYLOAD: u16 = 1 << 4;
const TX_FLAG_HAS_TARGET_MANIFEST_SHA: u16 = 1 << 5;
const TX_FLAG_HAS_V1_LEDGER_SHA: u16 = 1 << 6;
const TX_FLAG_DELTA_ACTIVE_SEQ: u16 = 1 << 7;
const TX_FLAG_DELTA_ACTIVE_BUILD: u16 = 1 << 8;
const TX_FLAG_DELTA_ACTIVE_VERSION: u16 = 1 << 9;
const TX_FLAG_HAS_MIGRATION_ORIGIN: u16 = 1 << 10;
const TX_FLAGS_ALL: u16 = (1 << 11) - 1;

const ALL_CHANNELS_ORDERED: [(u8, &str, u8); 3] = [
    (0, "stable", CHANNEL_BIT_STABLE),
    (1, "beta", CHANNEL_BIT_BETA),
    (2, "dev", CHANNEL_BIT_DEV),
];

/// Explicit authentication provenance carried by v2 ledger entries, envelopes, and vault state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthState {
    HmacBound,
    VaultPinned,
    KeylessVaultPinned,
    LegacyUnauthenticated,
}

impl AuthState {
    pub fn as_str(self) -> &'static str {
        match self {
            AuthState::HmacBound => "hmac_bound",
            AuthState::VaultPinned => "vault_pinned",
            AuthState::KeylessVaultPinned => "keyless_vault_pinned",
            AuthState::LegacyUnauthenticated => "legacy_unauthenticated",
        }
    }

    fn to_u8(self) -> u8 {
        match self {
            AuthState::HmacBound => 1,
            AuthState::VaultPinned => 2,
            AuthState::KeylessVaultPinned => 3,
            AuthState::LegacyUnauthenticated => 4,
        }
    }

    fn from_u8(v: u8) -> Result<Self, String> {
        match v {
            1 => Ok(AuthState::HmacBound),
            2 => Ok(AuthState::VaultPinned),
            3 => Ok(AuthState::KeylessVaultPinned),
            4 => Ok(AuthState::LegacyUnauthenticated),
            other => Err(format!("Unknown auth_state tag {other} in VaultFloorV2.")),
        }
    }
}

/// Explicit vault key state stored in `VaultFloorV2`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VaultKeyState {
    None,
    Bound,
    KeylessVaultPinned,
    MissingConfirmed,
}

impl VaultKeyState {
    pub fn as_str(self) -> &'static str {
        match self {
            VaultKeyState::None => "none",
            VaultKeyState::Bound => "bound",
            VaultKeyState::KeylessVaultPinned => "keyless_vault_pinned",
            VaultKeyState::MissingConfirmed => "missing_confirmed",
        }
    }

    fn to_u8(self) -> u8 {
        match self {
            VaultKeyState::None => 0,
            VaultKeyState::Bound => 1,
            VaultKeyState::KeylessVaultPinned => 2,
            VaultKeyState::MissingConfirmed => 3,
        }
    }

    fn from_u8(v: u8) -> Result<Self, String> {
        match v {
            0 => Ok(VaultKeyState::None),
            1 => Ok(VaultKeyState::Bound),
            2 => Ok(VaultKeyState::KeylessVaultPinned),
            3 => Ok(VaultKeyState::MissingConfirmed),
            other => Err(format!("Unknown key_state tag {other} in VaultFloorV2.")),
        }
    }
}

/// Explicit crash-safe recovery transaction state persisted in `VaultFloorV2`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PendingTxState {
    Prepared,
    KeyStored,
    LedgerStaged,
    LedgerPromoted,
    FinalizingPinPromoted,
    VaultCommitted,
}

impl PendingTxState {
    pub fn as_str(self) -> &'static str {
        match self {
            PendingTxState::Prepared => "prepared",
            PendingTxState::KeyStored => "key_stored",
            PendingTxState::LedgerStaged => "ledger_staged",
            PendingTxState::LedgerPromoted => "ledger_promoted",
            PendingTxState::FinalizingPinPromoted => "finalizing_pin_promoted",
            PendingTxState::VaultCommitted => "vault_committed",
        }
    }

    fn to_u8(self) -> u8 {
        match self {
            PendingTxState::Prepared => 1,
            PendingTxState::KeyStored => 2,
            PendingTxState::LedgerStaged => 3,
            PendingTxState::LedgerPromoted => 4,
            PendingTxState::FinalizingPinPromoted => 5,
            PendingTxState::VaultCommitted => 6,
        }
    }

    fn from_u8(v: u8) -> Result<Self, String> {
        match v {
            1 => Ok(PendingTxState::Prepared),
            2 => Ok(PendingTxState::KeyStored),
            3 => Ok(PendingTxState::LedgerStaged),
            4 => Ok(PendingTxState::LedgerPromoted),
            5 => Ok(PendingTxState::FinalizingPinPromoted),
            6 => Ok(PendingTxState::VaultCommitted),
            other => Err(format!(
                "Unknown pending_tx state tag {other} in VaultFloorV2."
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PendingTxKind {
    NormalRecovery,
    RekeyRecovery,
    V1ToV2Migration,
}

impl PendingTxKind {
    fn to_u8(self) -> u8 {
        match self {
            PendingTxKind::NormalRecovery => 1,
            PendingTxKind::RekeyRecovery => 2,
            PendingTxKind::V1ToV2Migration => 3,
        }
    }

    fn from_u8(v: u8) -> Result<Self, String> {
        match v {
            1 => Ok(PendingTxKind::NormalRecovery),
            2 => Ok(PendingTxKind::RekeyRecovery),
            3 => Ok(PendingTxKind::V1ToV2Migration),
            other => Err(format!(
                "Unknown pending_tx kind tag {other} in VaultFloorV2."
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PendingMode {
    SignedManifest,
    ExternalTrustedFloor,
    V1ToV2Migration,
}

impl PendingMode {
    pub fn to_entry_mode(self) -> RecoveryEntryMode {
        match self {
            PendingMode::SignedManifest => RecoveryEntryMode::SignedManifest,
            PendingMode::ExternalTrustedFloor => RecoveryEntryMode::ExternalTrustedFloor,
            PendingMode::V1ToV2Migration => RecoveryEntryMode::V1ToV2Migration,
        }
    }

    fn to_u8(self) -> u8 {
        match self {
            PendingMode::SignedManifest => 1,
            PendingMode::ExternalTrustedFloor => 2,
            PendingMode::V1ToV2Migration => 3,
        }
    }

    fn from_u8(v: u8) -> Result<Self, String> {
        match v {
            1 => Ok(PendingMode::SignedManifest),
            2 => Ok(PendingMode::ExternalTrustedFloor),
            3 => Ok(PendingMode::V1ToV2Migration),
            other => Err(format!(
                "Unknown pending_tx mode tag {other} in VaultFloorV2."
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryEntryMode {
    SignedManifest,
    ExternalTrustedFloor,
    LegacyMigrated,
    V1ToV2Migration,
}

impl RecoveryEntryMode {
    pub fn as_str(self) -> &'static str {
        match self {
            RecoveryEntryMode::SignedManifest => "signed_manifest",
            RecoveryEntryMode::ExternalTrustedFloor => "external_trusted_floor",
            RecoveryEntryMode::LegacyMigrated => "legacy_migrated",
            RecoveryEntryMode::V1ToV2Migration => "v1_to_v2_migration",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MigrationOrigin {
    HmacV1,
    VaultPinnedV1,
    UnauthenticatedLegacyV1,
    UnauthenticatedLegacyV2,
}

impl MigrationOrigin {
    fn to_u8(self) -> u8 {
        match self {
            MigrationOrigin::HmacV1 => 1,
            MigrationOrigin::VaultPinnedV1 => 2,
            MigrationOrigin::UnauthenticatedLegacyV1 => 3,
            MigrationOrigin::UnauthenticatedLegacyV2 => 4,
        }
    }

    fn from_u8(v: u8) -> Result<Self, String> {
        match v {
            1 => Ok(MigrationOrigin::HmacV1),
            2 => Ok(MigrationOrigin::VaultPinnedV1),
            3 => Ok(MigrationOrigin::UnauthenticatedLegacyV1),
            4 => Ok(MigrationOrigin::UnauthenticatedLegacyV2),
            other => Err(format!(
                "Unknown migration_origin tag {other} in VaultFloorV2."
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelFloor {
    pub seq: u64,
    pub version: Option<String>,
    pub build: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelDelta {
    pub active_seq: Option<u64>,
    pub active_version: Option<String>,
    pub active_build: Option<u64>,
    pub other_seqs: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingRecoveryTx {
    pub state: PendingTxState,
    pub tx_kind: PendingTxKind,
    pub channel: UpdateChannel,
    pub mode: PendingMode,
    pub target_auth_state: AuthState,
    pub migration_origin: Option<MigrationOrigin>,
    pub target_gen: u64,
    pub target_count: u64,
    pub expected_gen: Option<u64>,
    pub started_at_ms: i64,
    pub auth_id_hash: [u8; 32],
    pub binding_hash: [u8; 32],
    pub target_prev_entry_hash: [u8; 32],
    pub prev_key_id: Option<[u8; 32]>,
    pub target_key_id: Option<[u8; 32]>,
    pub target_ledger_env_sha256: Option<[u8; 32]>,
    pub target_ledger_payload_sha256: Option<[u8; 32]>,
    pub target_manifest_sha256: Option<[u8; 32]>,
    pub v1_ledger_sha256: Option<[u8; 32]>,
    pub delta: ChannelDelta,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultFloorV2 {
    pub schema_version: u8,
    pub key_state: VaultKeyState,
    pub committed_recovery_generation: u64,
    pub committed_consumed_recovery_count: u64,
    pub committed_updated_at_ms: i64,
    pub committed_channels: BTreeMap<String, ChannelFloor>,
    pub committed_ledger_env_sha256: Option<[u8; 32]>,
    pub committed_ledger_payload_sha256: Option<[u8; 32]>,
    pub committed_key_id: Option<[u8; 32]>,
    pub committed_anchor_env_sha256: Option<[u8; 32]>,
    pub pending_tx: Option<PendingRecoveryTx>,
}

impl Default for VaultFloorV2 {
    fn default() -> Self {
        Self {
            schema_version: VAULT_FLOOR_V2_SCHEMA,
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
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LedgerMigrationMeta {
    pub from_format: String,
    pub origin: MigrationOrigin,
    #[serde(default)]
    pub v1_ledger_sha256: Option<String>,
    pub v1_entry_count: u64,
    pub v1_generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryLedgerEntryV2 {
    pub entry_version: u32,
    pub id_hash: String,
    pub generation: u64,
    pub channel: String,
    pub mode: RecoveryEntryMode,
    pub auth_state: AuthState,
    #[serde(default)]
    pub target_key_id: Option<String>,
    pub binding_hash: String,
    pub prev_entry_hash: String,
    #[serde(default)]
    pub prev_ledger_sha256: Option<String>,
    pub committed_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryLedgerV2 {
    pub schema_version: u32,
    #[serde(default)]
    pub migration: Option<LedgerMigrationMeta>,
    #[serde(default)]
    pub entries: Vec<RecoveryLedgerEntryV2>,
}

impl Default for RecoveryLedgerV2 {
    fn default() -> Self {
        Self {
            schema_version: 2,
            migration: None,
            entries: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthenticatedRecoveryLedgerV2 {
    pub format: String,
    pub auth_state: AuthState,
    #[serde(default)]
    pub key_id: Option<String>,
    pub payload_b64: String,
    #[serde(default)]
    pub mac_hex: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct ReplayAnchorV2 {
    pub schema_version: u32,
    #[serde(default)]
    pub last_sequence_by_channel: BTreeMap<String, u64>,
    #[serde(default)]
    pub last_version_by_channel: BTreeMap<String, String>,
    #[serde(default)]
    pub last_build_by_channel: BTreeMap<String, u64>,
    #[serde(default)]
    pub recovery_generation: u64,
    #[serde(default)]
    pub consumed_recovery_count: u64,
    #[serde(default)]
    pub consumed_recovery_ledger_sha256: Option<String>,
    #[serde(default)]
    pub consumed_recovery_ledger_payload_sha256: Option<String>,
    #[serde(default)]
    pub key_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub consumed_recovery_ids: Vec<String>,
    #[serde(default)]
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthenticatedReplayAnchorV2 {
    pub format: String,
    pub auth_state: AuthState,
    #[serde(default)]
    pub key_id: Option<String>,
    pub payload_b64: String,
    #[serde(default)]
    pub mac_hex: Option<String>,
}

// ---------------------------------------------------------------------------
// Domain-separated hashing, key identity, and canonical encoding helpers
// ---------------------------------------------------------------------------

pub fn compute_vault_key_id(key: &[u8; 32]) -> [u8; 32] {
    let mut h = Sha256Hasher::new();
    h.update(KEY_ID_DOMAIN);
    h.update(key);
    h.finalize()
}

pub fn compute_vault_key_id_hex(key: &[u8; 32]) -> String {
    hex::encode(compute_vault_key_id(key))
}

pub fn verify_key_id_matches(key: &[u8; 32], expected_id: &[u8; 32]) -> bool {
    let actual = compute_vault_key_id(key);
    constant_time_eq(&actual, expected_id)
}

pub fn verify_key_id_hex_matches(key: &[u8; 32], expected_hex: &str) -> bool {
    let Ok(expected) = parse_sha256_hex_lower(expected_hex) else {
        return false;
    };
    verify_key_id_matches(key, &expected)
}

pub fn is_valid_sha256_hex_anycase(raw: &str) -> bool {
    raw.len() == 64 && raw.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn is_valid_sha256_hex_lower(raw: &str) -> bool {
    raw.len() == 64 && raw.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub fn parse_sha256_hex_lower(raw: &str) -> Result<[u8; 32], String> {
    if !is_valid_sha256_hex_lower(raw) {
        return Err(
            "Malformed SHA-256 digest: expected exactly 64 lowercase hex characters.".into(),
        );
    }
    let bytes = hex::decode(raw).map_err(|_| "Malformed SHA-256 hex encoding.".to_string())?;
    bytes
        .try_into()
        .map_err(|_| "Invalid SHA-256 byte length.".to_string())
}

pub fn parse_sha256_hex_anycase(raw: &str) -> Result<[u8; 32], String> {
    let trimmed = raw.trim();
    if !is_valid_sha256_hex_anycase(trimmed) {
        return Err("Malformed SHA-256 digest: expected exactly 64 hex characters.".into());
    }
    let bytes = hex::decode(trimmed).map_err(|_| "Malformed SHA-256 hex encoding.".to_string())?;
    bytes
        .try_into()
        .map_err(|_| "Invalid SHA-256 byte length.".to_string())
}

pub fn decode_canonical_b64_std(raw: &str) -> Result<Vec<u8>, String> {
    if raw.is_empty()
        || !raw.is_ascii()
        || raw
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
    {
        return Err("Malformed base64 string (empty, non-ASCII, or whitespace).".into());
    }
    let decoded = BASE64_STD
        .decode(raw.as_bytes())
        .map_err(|_| "Malformed base64 encoding.".to_string())?;
    if BASE64_STD.encode(&decoded) != raw {
        return Err("Non-canonical base64 encoding rejected.".into());
    }
    Ok(decoded)
}

pub fn decode_canonical_b64_url_nopad(raw: &str) -> Result<Vec<u8>, String> {
    if raw.is_empty()
        || !raw.is_ascii()
        || raw
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control() || b == b'=')
    {
        return Err("Malformed unpadded base64url string.".into());
    }
    let decoded = BASE64_URL
        .decode(raw.as_bytes())
        .map_err(|_| "Malformed base64url encoding.".to_string())?;
    if BASE64_URL.encode(&decoded) != raw {
        return Err("Non-canonical base64url encoding rejected.".into());
    }
    Ok(decoded)
}

pub fn validate_auth_id(raw: &str) -> Result<String, String> {
    if raw.bytes().any(|b| b.is_ascii_control()) {
        return Err("Invalid recovery `authorization_id`: contains control characters.".into());
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("A unique non-empty `authorization_id` nonce is required for recovery.".into());
    }
    if trimmed.len() > MAX_AUTH_ID_BYTES {
        return Err(format!(
            "Invalid recovery `authorization_id`: exceeds {MAX_AUTH_ID_BYTES} bytes."
        ));
    }
    Ok(trimmed.to_string())
}

pub fn validate_reason(raw: &str) -> Result<String, String> {
    if raw.bytes().any(|b| b.is_ascii_control()) {
        return Err("Invalid recovery reason: contains control characters.".into());
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("A non-empty recovery authorization reason is required.".into());
    }
    if trimmed.len() > MAX_REASON_BYTES {
        return Err(format!(
            "Invalid recovery reason: exceeds {MAX_REASON_BYTES} bytes."
        ));
    }
    Ok(trimmed.to_string())
}

pub fn compute_recovery_id_hash_bytes(auth_id: &str) -> [u8; 32] {
    let mut h = Sha256Hasher::new();
    h.update(RECOVERY_ID_DOMAIN);
    h.update(auth_id.as_bytes());
    h.finalize()
}

pub fn compute_recovery_id_hash(auth_id: &str) -> String {
    hex::encode(compute_recovery_id_hash_bytes(auth_id))
}

#[allow(clippy::too_many_arguments)]
pub fn compute_recovery_binding_hash_v2_bytes(
    auth_id: &str,
    expected_gen: Option<u64>,
    target_gen: u64,
    target_count: u64,
    channel: UpdateChannel,
    mode: RecoveryEntryMode,
    target_spec: &str,
    target_key_id: Option<&[u8; 32]>,
    prev_entry_hash: &[u8; 32],
) -> [u8; 32] {
    let gen_s = expected_gen
        .map(|g| g.to_string())
        .unwrap_or_else(|| "any".to_string());
    let key_s = target_key_id
        .map(hex::encode)
        .unwrap_or_else(|| "none".to_string());
    let prev_s = hex::encode(prev_entry_hash);
    let payload = format!(
        "{RECOVERY_BIND_V2_DOMAIN}\0{auth_id}\0{gen_s}\0{target_gen}\0{target_count}\0{}\0{}\0{target_spec}\0{key_s}\0{prev_s}",
        channel.as_str(),
        mode.as_str()
    );
    sha256_bytes(payload.as_bytes())
}

pub fn compute_entry_hash_bytes(entry: &RecoveryLedgerEntryV2) -> Result<[u8; 32], String> {
    let bytes = serde_json::to_vec(entry)
        .map_err(|e| format!("Failed serializing recovery ledger entry for hash chain: {e}"))?;
    Ok(sha256_bytes(&bytes))
}

pub fn anchor_v2_mac_message(auth_state: AuthState, key_id_hex: &str, payload_b64: &str) -> String {
    format!(
        "{ANCHOR_V2_MAC_DOMAIN}\0{}\0{key_id_hex}\0{payload_b64}",
        auth_state.as_str()
    )
}

pub fn ledger_v2_mac_message(auth_state: AuthState, key_id_hex: &str, payload_b64: &str) -> String {
    format!(
        "{LEDGER_V2_MAC_DOMAIN}\0{}\0{key_id_hex}\0{payload_b64}",
        auth_state.as_str()
    )
}

fn channel_to_id(ch: UpdateChannel) -> u8 {
    match ch {
        UpdateChannel::Stable => 0,
        UpdateChannel::Beta => 1,
        UpdateChannel::Dev => 2,
    }
}

fn channel_from_id(id: u8) -> Result<UpdateChannel, String> {
    match id {
        0 => Ok(UpdateChannel::Stable),
        1 => Ok(UpdateChannel::Beta),
        2 => Ok(UpdateChannel::Dev),
        other => Err(format!("Unknown channel_id {other} in VaultFloorV2.")),
    }
}

fn channel_bit(name: &str) -> Result<u8, String> {
    match name {
        "stable" => Ok(CHANNEL_BIT_STABLE),
        "beta" => Ok(CHANNEL_BIT_BETA),
        "dev" => Ok(CHANNEL_BIT_DEV),
        other => Err(format!(
            "Non-canonical channel '{other}' in VaultFloorV2 (expected stable, beta, or dev)."
        )),
    }
}

// ---------------------------------------------------------------------------
// Channel floor helpers
// ---------------------------------------------------------------------------

pub fn validate_channel_floor_map(map: &BTreeMap<String, ChannelFloor>) -> Result<(), String> {
    if map.len() > MAX_CHANNELS {
        return Err(format!(
            "Too many channels in vault floor ({} > {MAX_CHANNELS}).",
            map.len()
        ));
    }
    for (ch, floor) in map {
        UpdateChannel::parse_canonical(ch)?;
        if let Some(ref ver) = floor.version {
            parse_semver_canonical(ver)?;
        }
        if floor.seq == 0 && (floor.version.is_some() || floor.build.is_some()) {
            return Err(format!(
                "Channel '{ch}' has version/build metadata with zero sequence."
            ));
        }
    }
    Ok(())
}

pub fn apply_channel_delta(
    base: &BTreeMap<String, ChannelFloor>,
    delta: &ChannelDelta,
    active_channel: UpdateChannel,
) -> Result<BTreeMap<String, ChannelFloor>, String> {
    let mut out = base.clone();
    let active_key = active_channel.as_str().to_string();

    if delta.active_version.is_some()
        && (delta.active_seq.is_none() || delta.active_build.is_none())
    {
        return Err(
            "Invalid pending channel delta: active_version requires active_seq and active_build."
                .into(),
        );
    }
    if delta.active_build.is_some() && delta.active_seq.is_none() {
        return Err("Invalid pending channel delta: active_build requires active_seq.".into());
    }
    if let Some(seq) = delta.active_seq {
        if seq == 0 {
            return Err("Invalid pending channel delta: active_seq must be >= 1.".into());
        }
        let existing = out.get(&active_key).cloned().unwrap_or(ChannelFloor {
            seq: 0,
            version: None,
            build: None,
        });
        if seq < existing.seq {
            return Err(format!(
                "Pending channel delta regresses sequence for '{active_key}' ({seq} < {}).",
                existing.seq
            ));
        }
        let (next_ver, next_build) = if let Some(ref ver_s) = delta.active_version {
            let cand_v = parse_semver_canonical(ver_s)?;
            let cand_b = delta.active_build.unwrap_or(0);
            if seq == existing.seq {
                if let Some(ref prev_ver_s) = existing.version {
                    let prev_v = parse_semver_canonical(prev_ver_s)?;
                    let prev_b = existing.build.unwrap_or(0);
                    if cmp_version_with_build(&cand_v, cand_b, &prev_v, prev_b) == Ordering::Less {
                        return Err(format!(
                            "Pending channel delta regresses version/build for '{active_key}' at seq {seq}."
                        ));
                    }
                } else if cand_b < existing.build.unwrap_or(0) {
                    return Err(format!(
                        "Pending channel delta regresses build for '{active_key}' at seq {seq}."
                    ));
                }
            }
            (Some(ver_s.clone()), Some(cand_b))
        } else if let Some(cand_b) = delta.active_build {
            if seq == existing.seq && cand_b < existing.build.unwrap_or(0) {
                return Err(format!(
                    "Pending channel delta regresses build for '{active_key}' at seq {seq}."
                ));
            }
            (existing.version, Some(cand_b))
        } else {
            (existing.version, existing.build)
        };
        out.insert(
            active_key.clone(),
            ChannelFloor {
                seq,
                version: next_ver,
                build: next_build,
            },
        );
    }

    for (ch, seq) in &delta.other_seqs {
        let parsed = UpdateChannel::parse_canonical(ch)?;
        if parsed == active_channel {
            return Err(
                "Invalid pending channel delta: active channel cannot also appear in other_seqs."
                    .into(),
            );
        }
        if *seq == 0 {
            return Err(format!(
                "Invalid pending channel delta: sequence for '{ch}' must be >= 1."
            ));
        }
        let existing = out.get(ch).cloned().unwrap_or(ChannelFloor {
            seq: 0,
            version: None,
            build: None,
        });
        if *seq < existing.seq {
            return Err(format!(
                "Pending channel delta regresses sequence for '{ch}' ({seq} < {}).",
                existing.seq
            ));
        }
        out.insert(
            ch.clone(),
            ChannelFloor {
                seq: *seq,
                version: existing.version,
                build: existing.build,
            },
        );
    }
    validate_channel_floor_map(&out)?;
    Ok(out)
}

pub fn build_channel_delta(
    base: &BTreeMap<String, ChannelFloor>,
    target: &BTreeMap<String, ChannelFloor>,
    active_channel: UpdateChannel,
) -> Result<ChannelDelta, String> {
    validate_channel_floor_map(base)?;
    validate_channel_floor_map(target)?;
    let mut delta = ChannelDelta::default();
    let active_key = active_channel.as_str();

    for (ch, tf) in target {
        let bf = base.get(ch);
        if bf == Some(tf) {
            continue;
        }
        if ch == active_key {
            delta.active_seq = Some(tf.seq);
            let ver_changed = bf.and_then(|b| b.version.as_ref()) != tf.version.as_ref();
            let build_changed = bf.and_then(|b| b.build) != tf.build;
            if ver_changed || build_changed {
                if let Some(ref ver) = tf.version {
                    delta.active_version = Some(ver.clone());
                    delta.active_build = Some(tf.build.unwrap_or(0));
                } else if let Some(b) = tf.build {
                    delta.active_build = Some(b);
                }
            }
        } else {
            if bf.and_then(|b| b.version.as_ref()) != tf.version.as_ref()
                || bf.and_then(|b| b.build) != tf.build
            {
                return Err(format!(
                    "Non-active channel '{ch}' cannot change version/build metadata in a single recovery delta."
                ));
            }
            delta.other_seqs.insert(ch.clone(), tf.seq);
        }
    }
    Ok(delta)
}

pub fn channel_maps_from_floors(
    floors: &BTreeMap<String, ChannelFloor>,
) -> (
    BTreeMap<String, u64>,
    BTreeMap<String, String>,
    BTreeMap<String, u64>,
) {
    let mut seqs = BTreeMap::new();
    let mut vers = BTreeMap::new();
    let mut builds = BTreeMap::new();
    for (ch, f) in floors {
        seqs.insert(ch.clone(), f.seq);
        if let Some(ref v) = f.version {
            vers.insert(ch.clone(), v.clone());
        }
        if let Some(b) = f.build {
            builds.insert(ch.clone(), b);
        }
    }
    (seqs, vers, builds)
}

// ---------------------------------------------------------------------------
// VaultFloorV2 validation + canonical compact binary/base64url codec
// ---------------------------------------------------------------------------

impl VaultFloorV2 {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != VAULT_FLOOR_V2_SCHEMA {
            return Err(format!(
                "Unsupported VaultFloorV2 schema version {}.",
                self.schema_version
            ));
        }
        validate_channel_floor_map(&self.committed_channels)?;

        if self.committed_consumed_recovery_count > MAX_RECOVERY_LEDGER_ENTRIES as u64 {
            return Err("VaultFloorV2 consumed recovery count exceeds maximum bound.".into());
        }
        if self.committed_consumed_recovery_count > 0 {
            if self.committed_ledger_env_sha256.is_none()
                || self.committed_ledger_payload_sha256.is_none()
            {
                return Err(
                    "VaultFloorV2 is missing committed ledger digests while count > 0.".into(),
                );
            }
        } else if self.committed_ledger_env_sha256.is_some()
            || self.committed_ledger_payload_sha256.is_some()
        {
            return Err("VaultFloorV2 carries committed ledger digests while count == 0.".into());
        }

        match self.key_state {
            VaultKeyState::None => {
                if self.committed_key_id.is_some() {
                    return Err("VaultFloorV2 key_state=none cannot carry committed_key_id.".into());
                }
                if self.committed_recovery_generation != 0
                    || self.committed_consumed_recovery_count != 0
                {
                    return Err(
                        "VaultFloorV2 key_state=none is invalid after recoveries have committed."
                            .into(),
                    );
                }
            }
            VaultKeyState::Bound => {
                if self.committed_key_id.is_none() {
                    return Err("VaultFloorV2 key_state=bound requires committed_key_id.".into());
                }
            }
            VaultKeyState::KeylessVaultPinned => {
                if self.committed_key_id.is_some() {
                    return Err(
                        "VaultFloorV2 key_state=keyless_vault_pinned cannot carry committed_key_id."
                            .into(),
                    );
                }
            }
            VaultKeyState::MissingConfirmed => {
                if self.committed_key_id.is_none() {
                    return Err(
                        "VaultFloorV2 key_state=missing_confirmed requires committed_key_id."
                            .into(),
                    );
                }
            }
        }

        if let Some(ref tx) = self.pending_tx {
            tx.validate_against(self)?;
        }
        Ok(())
    }

    pub fn encode_compact(&self) -> Result<String, String> {
        self.validate()?;
        let mut buf: Vec<u8> = Vec::with_capacity(256);
        buf.push(self.schema_version);
        buf.push(self.key_state.to_u8());
        buf.extend_from_slice(&self.committed_recovery_generation.to_be_bytes());
        buf.extend_from_slice(&self.committed_consumed_recovery_count.to_be_bytes());
        buf.extend_from_slice(&self.committed_updated_at_ms.to_be_bytes());

        let mut ch_bitmap: u8 = 0;
        for ch in self.committed_channels.keys() {
            ch_bitmap |= channel_bit(ch)?;
        }
        buf.push(ch_bitmap);
        for &(_, name, bit) in &ALL_CHANNELS_ORDERED {
            if (ch_bitmap & bit) != 0 {
                let floor = &self.committed_channels[name];
                let mut flags: u8 = 0;
                if floor.build.is_some() {
                    flags |= CH_FLAG_HAS_BUILD;
                }
                if floor.version.is_some() {
                    flags |= CH_FLAG_HAS_VERSION;
                }
                buf.push(flags);
                buf.extend_from_slice(&floor.seq.to_be_bytes());
                if let Some(b) = floor.build {
                    buf.extend_from_slice(&b.to_be_bytes());
                }
                if let Some(ref v) = floor.version {
                    if v.len() > MAX_SEMVER_BYTES {
                        return Err("Version string exceeds MAX_SEMVER_BYTES.".into());
                    }
                    buf.push(v.len() as u8);
                    buf.extend_from_slice(v.as_bytes());
                }
            }
        }

        let mut d_bitmap: u8 = 0;
        if self.committed_ledger_env_sha256.is_some() {
            d_bitmap |= DIGEST_BIT_LEDGER_ENV;
        }
        if self.committed_ledger_payload_sha256.is_some() {
            d_bitmap |= DIGEST_BIT_LEDGER_PAYLOAD;
        }
        if self.committed_key_id.is_some() {
            d_bitmap |= DIGEST_BIT_KEY_ID;
        }
        if self.committed_anchor_env_sha256.is_some() {
            d_bitmap |= DIGEST_BIT_ANCHOR_ENV;
        }
        buf.push(d_bitmap);
        if let Some(ref d) = self.committed_ledger_env_sha256 {
            buf.extend_from_slice(d);
        }
        if let Some(ref d) = self.committed_ledger_payload_sha256 {
            buf.extend_from_slice(d);
        }
        if let Some(ref d) = self.committed_key_id {
            buf.extend_from_slice(d);
        }
        if let Some(ref d) = self.committed_anchor_env_sha256 {
            buf.extend_from_slice(d);
        }

        match self.pending_tx {
            None => buf.push(0),
            Some(ref tx) => {
                buf.push(1);
                buf.push(tx.state.to_u8());
                buf.push(tx.tx_kind.to_u8());
                let mut tx_flags: u16 = 0;
                if tx.expected_gen.is_some() {
                    tx_flags |= TX_FLAG_HAS_EXPECTED_GEN;
                }
                if tx.prev_key_id.is_some() {
                    tx_flags |= TX_FLAG_HAS_PREV_KEY_ID;
                }
                if tx.target_key_id.is_some() {
                    tx_flags |= TX_FLAG_HAS_TARGET_KEY_ID;
                }
                if tx.target_ledger_env_sha256.is_some() {
                    tx_flags |= TX_FLAG_HAS_TARGET_LEDGER_ENV;
                }
                if tx.target_ledger_payload_sha256.is_some() {
                    tx_flags |= TX_FLAG_HAS_TARGET_LEDGER_PAYLOAD;
                }
                if tx.target_manifest_sha256.is_some() {
                    tx_flags |= TX_FLAG_HAS_TARGET_MANIFEST_SHA;
                }
                if tx.v1_ledger_sha256.is_some() {
                    tx_flags |= TX_FLAG_HAS_V1_LEDGER_SHA;
                }
                if tx.delta.active_seq.is_some() {
                    tx_flags |= TX_FLAG_DELTA_ACTIVE_SEQ;
                }
                if tx.delta.active_build.is_some() {
                    tx_flags |= TX_FLAG_DELTA_ACTIVE_BUILD;
                }
                if tx.delta.active_version.is_some() {
                    tx_flags |= TX_FLAG_DELTA_ACTIVE_VERSION;
                }
                if tx.migration_origin.is_some() {
                    tx_flags |= TX_FLAG_HAS_MIGRATION_ORIGIN;
                }
                buf.extend_from_slice(&tx_flags.to_be_bytes());
                buf.push(channel_to_id(tx.channel));
                buf.push(tx.mode.to_u8());
                buf.push(tx.target_auth_state.to_u8());
                buf.extend_from_slice(&tx.target_gen.to_be_bytes());
                buf.extend_from_slice(&tx.target_count.to_be_bytes());
                if let Some(eg) = tx.expected_gen {
                    buf.extend_from_slice(&eg.to_be_bytes());
                }
                buf.extend_from_slice(&tx.started_at_ms.to_be_bytes());
                buf.extend_from_slice(&tx.auth_id_hash);
                buf.extend_from_slice(&tx.binding_hash);
                buf.extend_from_slice(&tx.target_prev_entry_hash);
                if let Some(ref d) = tx.prev_key_id {
                    buf.extend_from_slice(d);
                }
                if let Some(ref d) = tx.target_key_id {
                    buf.extend_from_slice(d);
                }
                if let Some(ref d) = tx.target_ledger_env_sha256 {
                    buf.extend_from_slice(d);
                }
                if let Some(ref d) = tx.target_ledger_payload_sha256 {
                    buf.extend_from_slice(d);
                }
                if let Some(ref d) = tx.target_manifest_sha256 {
                    buf.extend_from_slice(d);
                }
                if let Some(ref d) = tx.v1_ledger_sha256 {
                    buf.extend_from_slice(d);
                }
                if let Some(mo) = tx.migration_origin {
                    buf.push(mo.to_u8());
                }
                if let Some(seq) = tx.delta.active_seq {
                    buf.extend_from_slice(&seq.to_be_bytes());
                }
                if let Some(b) = tx.delta.active_build {
                    buf.extend_from_slice(&b.to_be_bytes());
                }
                if let Some(ref v) = tx.delta.active_version {
                    if v.len() > MAX_SEMVER_BYTES {
                        return Err("Pending version string exceeds MAX_SEMVER_BYTES.".into());
                    }
                    buf.push(v.len() as u8);
                    buf.extend_from_slice(v.as_bytes());
                }
                let mut other_bitmap: u8 = 0;
                for ch in tx.delta.other_seqs.keys() {
                    other_bitmap |= channel_bit(ch)?;
                }
                buf.push(other_bitmap);
                for &(_, name, bit) in &ALL_CHANNELS_ORDERED {
                    if (other_bitmap & bit) != 0 {
                        buf.extend_from_slice(&tx.delta.other_seqs[name].to_be_bytes());
                    }
                }
            }
        }

        if buf.len() > MAX_VAULT_FLOOR_BINARY_BYTES {
            return Err(format!(
                "Encoded VaultFloorV2 binary size ({} bytes) exceeds safe OS vault limit ({MAX_VAULT_FLOOR_BINARY_BYTES} bytes).",
                buf.len()
            ));
        }
        let encoded = format!("{VAULT_FLOOR_V2_PREFIX}{}", BASE64_URL.encode(&buf));
        let utf16_bytes = encoded.encode_utf16().count() * 2;
        if encoded.len() > MAX_VAULT_FLOOR_ASCII_LEN || utf16_bytes > MAX_VAULT_FLOOR_UTF16_BYTES {
            return Err(format!(
                "Encoded VaultFloorV2 exceeds Windows Credential Manager limit ({utf16_bytes} > {MAX_VAULT_FLOOR_UTF16_BYTES} UTF-16 bytes)."
            ));
        }
        Ok(encoded)
    }

    pub fn decode_compact(raw: &str) -> Result<Self, String> {
        if raw.len() > MAX_VAULT_FLOOR_ASCII_LEN || !raw.is_ascii() {
            return Err(
                "VaultFloorV2 exceeds length bound or contains non-ASCII characters.".into(),
            );
        }
        let utf16_bytes = raw.encode_utf16().count() * 2;
        if utf16_bytes > MAX_VAULT_FLOOR_UTF16_BYTES {
            return Err("VaultFloorV2 exceeds maximum UTF-16 credential size.".into());
        }
        let body = raw
            .strip_prefix(VAULT_FLOOR_V2_PREFIX)
            .ok_or_else(|| "Missing cvf2: prefix in VaultFloorV2.".to_string())?;
        let bytes = decode_canonical_b64_url_nopad(body)?;
        if bytes.len() > MAX_VAULT_FLOOR_BINARY_BYTES {
            return Err("VaultFloorV2 binary payload exceeds safe limit.".into());
        }
        let mut r = ByteReader::new(&bytes);
        let schema_version = r.read_u8()?;
        if schema_version != VAULT_FLOOR_V2_SCHEMA {
            return Err(format!(
                "Unsupported VaultFloorV2 schema version {schema_version}."
            ));
        }
        let key_state = VaultKeyState::from_u8(r.read_u8()?)?;
        let committed_recovery_generation = r.read_u64()?;
        let committed_consumed_recovery_count = r.read_u64()?;
        let committed_updated_at_ms = r.read_i64()?;

        let ch_bitmap = r.read_u8()?;
        if (ch_bitmap & !CHANNEL_BITS_ALL) != 0 {
            return Err("VaultFloorV2 has reserved channel bitmap bits set.".into());
        }
        let mut committed_channels = BTreeMap::new();
        for &(_, name, bit) in &ALL_CHANNELS_ORDERED {
            if (ch_bitmap & bit) != 0 {
                let flags = r.read_u8()?;
                if (flags & !(CH_FLAG_HAS_BUILD | CH_FLAG_HAS_VERSION)) != 0 {
                    return Err("VaultFloorV2 has reserved channel flags set.".into());
                }
                let seq = r.read_u64()?;
                let build = if (flags & CH_FLAG_HAS_BUILD) != 0 {
                    Some(r.read_u64()?)
                } else {
                    None
                };
                let version = if (flags & CH_FLAG_HAS_VERSION) != 0 {
                    let vlen = r.read_u8()? as usize;
                    if vlen == 0 || vlen > MAX_SEMVER_BYTES {
                        return Err("VaultFloorV2 version string length out of bounds.".into());
                    }
                    let vbytes = r.read_exact(vlen)?;
                    let vstr = std::str::from_utf8(vbytes)
                        .map_err(|_| "VaultFloorV2 version string is invalid UTF-8.".to_string())?;
                    parse_semver_canonical(vstr)?;
                    Some(vstr.to_string())
                } else {
                    None
                };
                committed_channels.insert(
                    name.to_string(),
                    ChannelFloor {
                        seq,
                        version,
                        build,
                    },
                );
            }
        }

        let d_bitmap = r.read_u8()?;
        if (d_bitmap & !DIGEST_BITS_ALL) != 0 {
            return Err("VaultFloorV2 has reserved digest bitmap bits set.".into());
        }
        let committed_ledger_env_sha256 = if (d_bitmap & DIGEST_BIT_LEDGER_ENV) != 0 {
            Some(r.read_32()?)
        } else {
            None
        };
        let committed_ledger_payload_sha256 = if (d_bitmap & DIGEST_BIT_LEDGER_PAYLOAD) != 0 {
            Some(r.read_32()?)
        } else {
            None
        };
        let committed_key_id = if (d_bitmap & DIGEST_BIT_KEY_ID) != 0 {
            Some(r.read_32()?)
        } else {
            None
        };
        let committed_anchor_env_sha256 = if (d_bitmap & DIGEST_BIT_ANCHOR_ENV) != 0 {
            Some(r.read_32()?)
        } else {
            None
        };

        let pending_tag = r.read_u8()?;
        let pending_tx = match pending_tag {
            0 => None,
            1 => {
                let state = PendingTxState::from_u8(r.read_u8()?)?;
                let tx_kind = PendingTxKind::from_u8(r.read_u8()?)?;
                let tx_flags = r.read_u16()?;
                if (tx_flags & !TX_FLAGS_ALL) != 0 {
                    return Err("VaultFloorV2 has reserved pending_tx flags set.".into());
                }
                let channel = channel_from_id(r.read_u8()?)?;
                let mode = PendingMode::from_u8(r.read_u8()?)?;
                let target_auth_state = AuthState::from_u8(r.read_u8()?)?;
                let target_gen = r.read_u64()?;
                let target_count = r.read_u64()?;
                let expected_gen = if (tx_flags & TX_FLAG_HAS_EXPECTED_GEN) != 0 {
                    Some(r.read_u64()?)
                } else {
                    None
                };
                let started_at_ms = r.read_i64()?;
                let auth_id_hash = r.read_32()?;
                let binding_hash = r.read_32()?;
                let target_prev_entry_hash = r.read_32()?;
                let prev_key_id = if (tx_flags & TX_FLAG_HAS_PREV_KEY_ID) != 0 {
                    Some(r.read_32()?)
                } else {
                    None
                };
                let target_key_id = if (tx_flags & TX_FLAG_HAS_TARGET_KEY_ID) != 0 {
                    Some(r.read_32()?)
                } else {
                    None
                };
                let target_ledger_env_sha256 = if (tx_flags & TX_FLAG_HAS_TARGET_LEDGER_ENV) != 0 {
                    Some(r.read_32()?)
                } else {
                    None
                };
                let target_ledger_payload_sha256 =
                    if (tx_flags & TX_FLAG_HAS_TARGET_LEDGER_PAYLOAD) != 0 {
                        Some(r.read_32()?)
                    } else {
                        None
                    };
                let target_manifest_sha256 = if (tx_flags & TX_FLAG_HAS_TARGET_MANIFEST_SHA) != 0 {
                    Some(r.read_32()?)
                } else {
                    None
                };
                let v1_ledger_sha256 = if (tx_flags & TX_FLAG_HAS_V1_LEDGER_SHA) != 0 {
                    Some(r.read_32()?)
                } else {
                    None
                };
                let migration_origin = if (tx_flags & TX_FLAG_HAS_MIGRATION_ORIGIN) != 0 {
                    Some(MigrationOrigin::from_u8(r.read_u8()?)?)
                } else {
                    None
                };
                let active_seq = if (tx_flags & TX_FLAG_DELTA_ACTIVE_SEQ) != 0 {
                    Some(r.read_u64()?)
                } else {
                    None
                };
                let active_build = if (tx_flags & TX_FLAG_DELTA_ACTIVE_BUILD) != 0 {
                    Some(r.read_u64()?)
                } else {
                    None
                };
                let active_version = if (tx_flags & TX_FLAG_DELTA_ACTIVE_VERSION) != 0 {
                    let vlen = r.read_u8()? as usize;
                    if vlen == 0 || vlen > MAX_SEMVER_BYTES {
                        return Err("VaultFloorV2 pending version length out of bounds.".into());
                    }
                    let vbytes = r.read_exact(vlen)?;
                    let vstr = std::str::from_utf8(vbytes).map_err(|_| {
                        "VaultFloorV2 pending version string is invalid UTF-8.".to_string()
                    })?;
                    parse_semver_canonical(vstr)?;
                    Some(vstr.to_string())
                } else {
                    None
                };
                let other_bitmap = r.read_u8()?;
                if (other_bitmap & !CHANNEL_BITS_ALL) != 0 {
                    return Err("VaultFloorV2 has reserved delta channel bits set.".into());
                }
                let mut other_seqs = BTreeMap::new();
                for &(_, name, bit) in &ALL_CHANNELS_ORDERED {
                    if (other_bitmap & bit) != 0 {
                        other_seqs.insert(name.to_string(), r.read_u64()?);
                    }
                }
                Some(PendingRecoveryTx {
                    state,
                    tx_kind,
                    channel,
                    mode,
                    target_auth_state,
                    migration_origin,
                    target_gen,
                    target_count,
                    expected_gen,
                    started_at_ms,
                    auth_id_hash,
                    binding_hash,
                    target_prev_entry_hash,
                    prev_key_id,
                    target_key_id,
                    target_ledger_env_sha256,
                    target_ledger_payload_sha256,
                    target_manifest_sha256,
                    v1_ledger_sha256,
                    delta: ChannelDelta {
                        active_seq,
                        active_version,
                        active_build,
                        other_seqs,
                    },
                })
            }
            other => {
                return Err(format!(
                    "Invalid pending_tx presence flag {other} in VaultFloorV2."
                ))
            }
        };

        if r.remaining() != 0 {
            return Err("VaultFloorV2 binary payload contains trailing bytes.".into());
        }
        let decoded = Self {
            schema_version,
            key_state,
            committed_recovery_generation,
            committed_consumed_recovery_count,
            committed_updated_at_ms,
            committed_channels,
            committed_ledger_env_sha256,
            committed_ledger_payload_sha256,
            committed_key_id,
            committed_anchor_env_sha256,
            pending_tx,
        };
        decoded.validate()?;
        Ok(decoded)
    }

    pub fn is_v2_encoded(raw: &str) -> bool {
        raw.starts_with(VAULT_FLOOR_V2_PREFIX)
    }
}

impl PendingRecoveryTx {
    fn validate_against(&self, floor: &VaultFloorV2) -> Result<(), String> {
        // Validate generation and count invariants with checked arithmetic (never saturating_add).
        match self.tx_kind {
            PendingTxKind::NormalRecovery | PendingTxKind::RekeyRecovery => {
                if self.mode == PendingMode::V1ToV2Migration {
                    return Err("Recovery transaction cannot use v1_to_v2_migration mode.".into());
                }
                if self.migration_origin.is_some() || self.v1_ledger_sha256.is_some() {
                    return Err("Recovery transaction cannot carry migration metadata.".into());
                }
                if self.state == PendingTxState::VaultCommitted {
                    if self.target_gen != floor.committed_recovery_generation
                        || self.target_count != floor.committed_consumed_recovery_count
                    {
                        return Err(
                            "VaultCommitted transaction does not match committed generation/count."
                                .into(),
                        );
                    }
                } else {
                    let expected_target_gen = floor
                        .committed_recovery_generation
                        .checked_add(1)
                        .ok_or_else(|| {
                            "Recovery generation overflow (checked_add(1)).".to_string()
                        })?;
                    let expected_target_count = floor
                        .committed_consumed_recovery_count
                        .checked_add(1)
                        .ok_or_else(|| {
                            "Recovery ledger count overflow (checked_add(1)).".to_string()
                        })?;
                    if self.target_gen != expected_target_gen {
                        return Err(format!(
                            "Pending recovery target_generation ({}) != committed + 1 ({expected_target_gen}).",
                            self.target_gen
                        ));
                    }
                    if self.target_count != expected_target_count {
                        return Err(format!(
                            "Pending recovery target_count ({}) != committed + 1 ({expected_target_count}).",
                            self.target_count
                        ));
                    }
                }
                if self.target_count > MAX_RECOVERY_LEDGER_ENTRIES as u64 {
                    return Err(
                        "Pending recovery target_count exceeds maximum ledger bound.".into(),
                    );
                }
                if self.started_at_ms <= 0 {
                    return Err("Pending recovery started_at_ms must be positive.".into());
                }
                if self.mode == PendingMode::SignedManifest && self.target_manifest_sha256.is_none()
                {
                    return Err(
                        "Signed-manifest recovery transaction requires target_manifest_sha256."
                            .into(),
                    );
                }
                if self.mode != PendingMode::SignedManifest && self.target_manifest_sha256.is_some()
                {
                    return Err(
                        "Non-manifest recovery transaction cannot carry target_manifest_sha256."
                            .into(),
                    );
                }
                if self.target_ledger_payload_sha256.is_none() {
                    return Err(
                        "Pending recovery transaction requires target_ledger_payload_sha256."
                            .into(),
                    );
                }
            }
            PendingTxKind::V1ToV2Migration => {
                if self.mode != PendingMode::V1ToV2Migration {
                    return Err(
                        "V1ToV2Migration transaction must use v1_to_v2_migration mode.".into(),
                    );
                }
                if self.migration_origin.is_none() {
                    return Err("V1ToV2Migration transaction requires migration_origin.".into());
                }
                if self.target_manifest_sha256.is_some() {
                    return Err(
                        "V1ToV2Migration transaction cannot carry target_manifest_sha256.".into(),
                    );
                }
                if self.target_gen != floor.committed_recovery_generation
                    || self.target_count != floor.committed_consumed_recovery_count
                {
                    return Err(
                        "V1ToV2Migration transaction must preserve committed generation and count."
                            .into(),
                    );
                }
                if self.target_count > 0 && self.target_ledger_payload_sha256.is_none() {
                    return Err(
                        "V1ToV2Migration with entries requires target_ledger_payload_sha256."
                            .into(),
                    );
                }
            }
        }

        // Validate key state / target_auth_state / tx_state compatibility.
        match self.target_auth_state {
            AuthState::HmacBound => {
                if self.target_key_id.is_none() {
                    return Err("HmacBound pending transaction requires target_key_id.".into());
                }
            }
            AuthState::KeylessVaultPinned => {
                if self.target_key_id.is_some() {
                    return Err(
                        "KeylessVaultPinned pending transaction cannot carry target_key_id.".into(),
                    );
                }
                if self.tx_kind == PendingTxKind::NormalRecovery {
                    return Err(
                        "NormalRecovery cannot use KeylessVaultPinned target_auth_state.".into(),
                    );
                }
            }
            AuthState::VaultPinned | AuthState::LegacyUnauthenticated => {
                return Err(
                    "Pending transaction target_auth_state must be hmac_bound or keyless_vault_pinned."
                        .into(),
                );
            }
        }

        if self.tx_kind == PendingTxKind::NormalRecovery {
            if self.prev_key_id.is_none() || self.prev_key_id != self.target_key_id {
                return Err(
                    "NormalRecovery requires matching prev_key_id and target_key_id.".into(),
                );
            }
            if self.state == PendingTxState::KeyStored
                || self.state == PendingTxState::FinalizingPinPromoted
            {
                return Err(format!(
                    "Invalid state '{}' for NormalRecovery.",
                    self.state.as_str()
                ));
            }
        }
        if self.tx_kind == PendingTxKind::RekeyRecovery
            && self.prev_key_id.is_some()
            && self.prev_key_id == self.target_key_id
        {
            return Err("RekeyRecovery target_key_id must differ from prev_key_id.".into());
        }

        match self.state {
            PendingTxState::Prepared => {
                if self.target_ledger_env_sha256.is_some() {
                    return Err(
                        "Prepared transaction cannot already pin target_ledger_env_sha256.".into(),
                    );
                }
            }
            PendingTxState::KeyStored => {
                if self.tx_kind == PendingTxKind::NormalRecovery
                    || self.target_auth_state != AuthState::HmacBound
                    || self.target_key_id.is_none()
                {
                    return Err("Invalid KeyStored transaction configuration.".into());
                }
                if self.target_ledger_env_sha256.is_some() {
                    return Err(
                        "KeyStored transaction cannot already pin target_ledger_env_sha256.".into(),
                    );
                }
            }
            PendingTxState::LedgerStaged | PendingTxState::LedgerPromoted => {
                if self.target_count > 0 && self.target_ledger_env_sha256.is_none() {
                    return Err(format!(
                        "{} transaction with target_count > 0 requires target_ledger_env_sha256.",
                        self.state.as_str()
                    ));
                }
            }
            PendingTxState::FinalizingPinPromoted => {
                if self.target_auth_state != AuthState::KeylessVaultPinned
                    || self.target_key_id.is_some()
                    || self.target_ledger_env_sha256.is_none()
                    || self.target_ledger_payload_sha256.is_none()
                {
                    return Err(
                        "FinalizingPinPromoted requires keyless_vault_pinned with no target_key_id and both ledger digests."
                            .into(),
                    );
                }
            }
            PendingTxState::VaultCommitted => {
                if self.target_ledger_env_sha256 != floor.committed_ledger_env_sha256
                    || self.target_ledger_payload_sha256 != floor.committed_ledger_payload_sha256
                {
                    return Err(
                        "VaultCommitted ledger digests must match committed vault floor digests."
                            .into(),
                    );
                }
                match (floor.key_state, self.target_auth_state) {
                    (VaultKeyState::Bound, AuthState::HmacBound)
                        if floor.committed_key_id == self.target_key_id => {}
                    (VaultKeyState::KeylessVaultPinned, AuthState::KeylessVaultPinned)
                        if floor.committed_key_id.is_none() => {}
                    _ => {
                        return Err(
                            "VaultCommitted key_state contradicts pending transaction auth_state or key_id."
                                .into(),
                        );
                    }
                }
            }
        }

        // Validate delta against committed floor (skip when already VaultCommitted since delta is already merged).
        if self.state != PendingTxState::VaultCommitted {
            let _ = apply_channel_delta(&floor.committed_channels, &self.delta, self.channel)?;
        }
        Ok(())
    }
}

struct ByteReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> ByteReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    fn read_exact(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.remaining() < n {
            return Err("Truncated VaultFloorV2 binary payload.".into());
        }
        let s = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    fn read_u8(&mut self) -> Result<u8, String> {
        Ok(self.read_exact(1)?[0])
    }

    fn read_u16(&mut self) -> Result<u16, String> {
        let s = self.read_exact(2)?;
        Ok(u16::from_be_bytes([s[0], s[1]]))
    }

    fn read_u64(&mut self) -> Result<u64, String> {
        let s = self.read_exact(8)?;
        Ok(u64::from_be_bytes(s.try_into().unwrap()))
    }

    fn read_i64(&mut self) -> Result<i64, String> {
        let s = self.read_exact(8)?;
        Ok(i64::from_be_bytes(s.try_into().unwrap()))
    }

    fn read_32(&mut self) -> Result<[u8; 32], String> {
        let s = self.read_exact(32)?;
        Ok(s.try_into().unwrap())
    }
}

// ---------------------------------------------------------------------------
// V2 recovery ledger validation, sealing, and deterministic reconstruction
// ---------------------------------------------------------------------------

pub fn validate_recovery_ledger_v2(
    ledger: &RecoveryLedgerV2,
    expected_count: Option<u64>,
    expected_min_count: u64,
    expected_exact_gen: Option<u64>,
) -> Result<(), String> {
    if ledger.schema_version != 2 {
        return Err(format!(
            "Unsupported recovery ledger v2 schema_version {}.",
            ledger.schema_version
        ));
    }
    if ledger.entries.len() > MAX_RECOVERY_LEDGER_ENTRIES {
        return Err(format!(
            "Recovery ledger exceeds maximum entry count ({} > {MAX_RECOVERY_LEDGER_ENTRIES}).",
            ledger.entries.len()
        ));
    }
    let len_u64 = ledger.entries.len() as u64;
    if len_u64 < expected_min_count {
        return Err(format!(
            "Recovery ledger entry count ({len_u64}) is lower than trusted count ({expected_min_count})."
        ));
    }
    if let Some(exp) = expected_count {
        if len_u64 != exp {
            return Err(format!(
                "Recovery ledger entry count ({len_u64}) does not match expected count ({exp})."
            ));
        }
    }

    if let Some(ref mig) = ledger.migration {
        if mig.from_format != RECOVERY_LEDGER_FORMAT_V1 && mig.from_format != "legacy_state_ids" {
            return Err(format!(
                "Invalid recovery ledger migration.from_format '{}'.",
                mig.from_format
            ));
        }
        if mig.v1_entry_count > len_u64 {
            return Err(
                "Recovery ledger migration.v1_entry_count exceeds actual ledger entry count."
                    .into(),
            );
        }
        if let Some(ref sha) = mig.v1_ledger_sha256 {
            parse_sha256_hex_lower(sha)?;
        }
        if mig.from_format == RECOVERY_LEDGER_FORMAT_V1 && mig.v1_ledger_sha256.is_none() {
            return Err(
                "Recovery ledger migration from v1 format requires v1_ledger_sha256.".into(),
            );
        }
    }

    let mut seen_ids = HashSet::with_capacity(ledger.entries.len());
    let mut prev_gen: u64 = 0;
    let mut seen_v2 = false;
    let mut prev_entry_hash = ZERO_HASH_HEX.to_string();

    for (idx, entry) in ledger.entries.iter().enumerate() {
        parse_sha256_hex_lower(&entry.id_hash).map_err(|_| {
            format!("Recovery ledger entry #{idx} has malformed lowercase id_hash.")
        })?;
        if !seen_ids.insert(entry.id_hash.as_str()) {
            return Err(format!(
                "Recovery ledger contains duplicate id_hash at entry #{idx}."
            ));
        }
        UpdateChannel::parse_canonical(&entry.channel).map_err(|_| {
            format!(
                "Recovery ledger entry #{idx} has non-canonical channel '{}'.",
                entry.channel
            )
        })?;
        parse_sha256_hex_lower(&entry.prev_entry_hash)
            .map_err(|_| format!("Recovery ledger entry #{idx} has malformed prev_entry_hash."))?;
        if !constant_time_eq(entry.prev_entry_hash.as_bytes(), prev_entry_hash.as_bytes()) {
            return Err(format!(
                "Recovery ledger hash chain broken at entry #{idx}."
            ));
        }
        if let Some(ref pl) = entry.prev_ledger_sha256 {
            parse_sha256_hex_lower(pl).map_err(|_| {
                format!("Recovery ledger entry #{idx} has malformed prev_ledger_sha256.")
            })?;
        }

        match entry.entry_version {
            1 => {
                if seen_v2 {
                    return Err(format!(
                        "Recovery ledger entry #{idx} downgrades from v2 back to v1."
                    ));
                }
                let Some(ref mig) = ledger.migration else {
                    return Err(format!(
                        "Recovery ledger entry #{idx} has entry_version=1 without migration metadata."
                    ));
                };
                if (idx as u64) >= mig.v1_entry_count {
                    return Err(format!(
                        "Recovery ledger entry #{idx} exceeds migration.v1_entry_count ({}).",
                        mig.v1_entry_count
                    ));
                }
                if entry.generation < prev_gen || entry.generation > mig.v1_generation {
                    return Err(format!(
                        "Migrated v1 ledger entry #{idx} has invalid generation {} (prev={prev_gen}, max={}).",
                        entry.generation, mig.v1_generation
                    ));
                }
                if entry.mode == RecoveryEntryMode::V1ToV2Migration {
                    return Err(format!(
                        "Migrated v1 ledger entry #{idx} cannot use v1_to_v2_migration mode."
                    ));
                }
                if entry.mode != RecoveryEntryMode::LegacyMigrated {
                    if entry.generation == 0 {
                        return Err(format!(
                            "Migrated v1 ledger entry #{idx} has invalid zero generation."
                        ));
                    }
                    parse_sha256_hex_lower(&entry.binding_hash).map_err(|_| {
                        format!("Migrated v1 ledger entry #{idx} has malformed binding_hash.")
                    })?;
                } else if !entry.binding_hash.is_empty() {
                    parse_sha256_hex_lower(&entry.binding_hash).map_err(|_| {
                        format!("Legacy-migrated ledger entry #{idx} has malformed binding_hash.")
                    })?;
                }
                if entry.committed_at_ms < 0 {
                    return Err(format!(
                        "Migrated v1 ledger entry #{idx} has negative committed_at_ms."
                    ));
                }
                match entry.auth_state {
                    AuthState::HmacBound => {
                        let Some(ref kid) = entry.target_key_id else {
                            return Err(format!(
                                "Migrated v1 entry #{idx} with hmac_bound requires target_key_id."
                            ));
                        };
                        parse_sha256_hex_lower(kid)?;
                    }
                    AuthState::VaultPinned => {
                        if let Some(ref kid) = entry.target_key_id {
                            parse_sha256_hex_lower(kid)?;
                        }
                    }
                    AuthState::KeylessVaultPinned | AuthState::LegacyUnauthenticated => {
                        if entry.target_key_id.is_some() {
                            return Err(format!(
                                "Migrated v1 entry #{idx} with '{}' cannot carry target_key_id.",
                                entry.auth_state.as_str()
                            ));
                        }
                    }
                }
            }
            2 => {
                seen_v2 = true;
                if entry.generation == 0 || entry.generation <= prev_gen {
                    return Err(format!(
                        "Recovery ledger v2 entry #{idx} has non-monotonic or duplicate generation {} (prev={prev_gen}).",
                        entry.generation
                    ));
                }
                if entry.mode == RecoveryEntryMode::LegacyMigrated {
                    return Err(format!(
                        "Recovery ledger v2 entry #{idx} cannot use legacy_migrated mode."
                    ));
                }
                parse_sha256_hex_lower(&entry.binding_hash).map_err(|_| {
                    format!("Recovery ledger v2 entry #{idx} has malformed binding_hash.")
                })?;
                if entry.committed_at_ms <= 0 {
                    return Err(format!(
                        "Recovery ledger v2 entry #{idx} has non-positive committed_at_ms."
                    ));
                }
                if idx > 0 && entry.prev_ledger_sha256.is_none() {
                    return Err(format!(
                        "Recovery ledger v2 entry #{idx} is missing prev_ledger_sha256."
                    ));
                }
                match entry.auth_state {
                    AuthState::HmacBound => {
                        let Some(ref kid) = entry.target_key_id else {
                            return Err(format!(
                                "Recovery ledger v2 entry #{idx} with hmac_bound requires target_key_id."
                            ));
                        };
                        parse_sha256_hex_lower(kid).map_err(|_| {
                            format!("Recovery ledger v2 entry #{idx} has malformed target_key_id.")
                        })?;
                    }
                    AuthState::KeylessVaultPinned => {
                        if entry.target_key_id.is_some() {
                            return Err(format!(
                                "Recovery ledger v2 entry #{idx} with keyless_vault_pinned cannot carry target_key_id."
                            ));
                        }
                    }
                    AuthState::LegacyUnauthenticated => {
                        if entry.target_key_id.is_some() {
                            return Err(format!(
                                "Recovery ledger v2 entry #{idx} with legacy_unauthenticated cannot carry target_key_id."
                            ));
                        }
                    }
                    AuthState::VaultPinned => {
                        return Err(format!(
                            "Recovery ledger v2 entry #{idx} cannot use legacy vault_pinned auth_state."
                        ));
                    }
                }
            }
            other => {
                return Err(format!(
                    "Recovery ledger entry #{idx} has unsupported entry_version {other}."
                ));
            }
        }
        prev_gen = entry.generation;
        prev_entry_hash = hex::encode(compute_entry_hash_bytes(entry)?);
    }

    if let Some(ref mig) = ledger.migration {
        let actual_v1 = ledger
            .entries
            .iter()
            .filter(|e| e.entry_version == 1)
            .count() as u64;
        if actual_v1 != mig.v1_entry_count {
            return Err(format!(
                "Recovery ledger v1 entry count ({actual_v1}) disagrees with migration metadata ({}).",
                mig.v1_entry_count
            ));
        }
    }

    if let Some(exp_gen) = expected_exact_gen {
        if let Some(last) = ledger.entries.last() {
            if last.generation != exp_gen {
                return Err(format!(
                    "Recovery ledger last generation ({}) does not match expected generation ({exp_gen}).",
                    last.generation
                ));
            }
        } else if exp_gen != 0 {
            return Err(format!(
                "Empty recovery ledger conflicts with expected generation ({exp_gen})."
            ));
        }
    }

    Ok(())
}

pub fn last_entry_hash_or_zero(ledger: &RecoveryLedgerV2) -> Result<[u8; 32], String> {
    match ledger.entries.last() {
        Some(last) => compute_entry_hash_bytes(last),
        None => Ok(ZERO_HASH_32),
    }
}

pub struct SealedLedgerV2 {
    pub env_bytes: Vec<u8>,
    pub env_sha256: [u8; 32],
    pub payload_sha256: [u8; 32],
}

/// Deterministically serializes and seals a `RecoveryLedgerV2` into an authenticated envelope.
pub fn seal_recovery_ledger_v2(
    ledger: &RecoveryLedgerV2,
    auth_state: AuthState,
    key: Option<&[u8; 32]>,
) -> Result<SealedLedgerV2, String> {
    let payload_bytes = serde_json::to_vec(ledger)
        .map_err(|e| format!("Failed serializing recovery ledger v2 payload: {e}"))?;
    let payload_sha256 = sha256_bytes(&payload_bytes);
    let payload_b64 = BASE64_STD.encode(&payload_bytes);

    let (key_id, mac_hex) = match auth_state {
        AuthState::HmacBound => {
            let k = key.ok_or_else(|| "HmacBound ledger requires vault key.".to_string())?;
            let kid_hex = compute_vault_key_id_hex(k);
            let msg = ledger_v2_mac_message(auth_state, &kid_hex, &payload_b64);
            let mac = hmac_sha256_hex(k, msg.as_bytes())?;
            (Some(kid_hex), Some(mac))
        }
        AuthState::KeylessVaultPinned | AuthState::LegacyUnauthenticated => {
            if key.is_some() {
                return Err(format!(
                    "Cannot supply HMAC key when sealing ledger as '{}'.",
                    auth_state.as_str()
                ));
            }
            (None, None)
        }
        AuthState::VaultPinned => {
            return Err(
                "VaultPinned is reserved for migrated v1 entries, not v2 envelopes.".into(),
            );
        }
    };

    let env = AuthenticatedRecoveryLedgerV2 {
        format: RECOVERY_LEDGER_FORMAT_V2.to_string(),
        auth_state,
        key_id,
        payload_b64,
        mac_hex,
    };
    let env_bytes = serde_json::to_vec_pretty(&env)
        .map_err(|e| format!("Failed serializing recovery ledger v2 envelope: {e}"))?;
    if env_bytes.len() as u64 > MAX_RECOVERY_LEDGER_BYTES {
        return Err("Recovery ledger v2 would exceed maximum allowed size.".into());
    }
    let env_sha256 = sha256_bytes(&env_bytes);
    Ok(SealedLedgerV2 {
        env_bytes,
        env_sha256,
        payload_sha256,
    })
}

pub struct VerifiedLedgerV2 {
    pub ledger: RecoveryLedgerV2,
    pub auth_state: AuthState,
    pub key_id: Option<[u8; 32]>,
    pub env_sha256: [u8; 32],
    pub payload_sha256: [u8; 32],
}

#[allow(clippy::too_many_arguments)]
pub fn verify_recovery_ledger_v2_bytes(
    raw_bytes: &[u8],
    live_key: Option<&[u8; 32]>,
    expected_key_id: Option<&[u8; 32]>,
    expected_env_sha256: Option<&[u8; 32]>,
    expected_payload_sha256: Option<&[u8; 32]>,
    allow_unauthenticated_local: bool,
    expected_count: Option<u64>,
    expected_min_count: u64,
    expected_exact_gen: Option<u64>,
) -> Result<VerifiedLedgerV2, String> {
    if raw_bytes.len() as u64 > MAX_RECOVERY_LEDGER_BYTES {
        return Err(format!(
            "Recovery ledger exceeds maximum allowed size ({} > {MAX_RECOVERY_LEDGER_BYTES} bytes).",
            raw_bytes.len()
        ));
    }
    let env_sha256 = sha256_bytes(raw_bytes);
    if let Some(exp_env) = expected_env_sha256 {
        if !constant_time_eq(&env_sha256, exp_env) {
            return Err(
                "Recovery ledger SHA-256 does not match OS vault pin (possible tampering or mid-recovery crash)."
                    .into(),
            );
        }
    }
    let env: AuthenticatedRecoveryLedgerV2 = serde_json::from_slice(raw_bytes)
        .map_err(|e| format!("Recovery ledger v2 envelope is malformed JSON: {e}"))?;
    if env.format != RECOVERY_LEDGER_FORMAT_V2 {
        return Err(format!(
            "Unexpected recovery ledger v2 format '{}'.",
            env.format
        ));
    }
    let payload_bytes = decode_canonical_b64_std(&env.payload_b64)?;
    let payload_sha256 = sha256_bytes(&payload_bytes);
    if let Some(exp_pl) = expected_payload_sha256 {
        if !constant_time_eq(&payload_sha256, exp_pl) {
            return Err(
                "Recovery ledger canonical payload SHA-256 does not match OS vault pin.".into(),
            );
        }
    }

    let key_id = match env.auth_state {
        AuthState::HmacBound => {
            let Some(ref kid_hex) = env.key_id else {
                return Err("Recovery ledger v2 hmac_bound envelope is missing key_id.".into());
            };
            let kid = parse_sha256_hex_lower(kid_hex)?;
            let Some(ref mac_hex) = env.mac_hex else {
                return Err("Recovery ledger v2 hmac_bound envelope is missing mac_hex.".into());
            };
            if !is_valid_sha256_hex_lower(mac_hex) {
                return Err("Recovery ledger v2 mac_hex is not canonical lowercase hex.".into());
            }
            if let Some(exp_kid) = expected_key_id {
                if !constant_time_eq(&kid, exp_kid) {
                    return Err("Recovery ledger v2 key_id does not match vault key_id.".into());
                }
            }
            let Some(k) = live_key else {
                return Err(
                    "Recovery ledger v2 cannot be authenticated because the OS vault key is missing or unavailable (fail-closed)."
                        .into(),
                );
            };
            if !verify_key_id_matches(k, &kid) {
                return Err(
                    "Recovery ledger v2 key_id does not match live OS vault key identity.".into(),
                );
            }
            let msg = ledger_v2_mac_message(env.auth_state, kid_hex, &env.payload_b64);
            if !verify_hmac_sha256_hex(k, msg.as_bytes(), mac_hex) {
                return Err(
                    "Recovery ledger v2 HMAC-SHA256 verification failed (local tampering detected)."
                        .into(),
                );
            }
            Some(kid)
        }
        AuthState::KeylessVaultPinned => {
            if env.key_id.is_some() || env.mac_hex.is_some() {
                return Err(
                    "KeylessVaultPinned recovery ledger envelope cannot carry key_id or mac_hex."
                        .into(),
                );
            }
            if expected_env_sha256.is_none() || expected_payload_sha256.is_none() {
                return Err(
                    "KeylessVaultPinned recovery ledger requires both OS-vault envelope and payload SHA-256 pins."
                        .into(),
                );
            }
            if live_key.is_some() {
                return Err(
                    "Unexpected OS vault key present for a keyless_vault_pinned recovery ledger."
                        .into(),
                );
            }
            None
        }
        AuthState::LegacyUnauthenticated => {
            if !allow_unauthenticated_local {
                return Err(
                    "Unauthenticated recovery ledger v2 rejected while authentication is required."
                        .into(),
                );
            }
            if env.key_id.is_some() || env.mac_hex.is_some() {
                return Err(
                    "LegacyUnauthenticated recovery ledger envelope cannot carry key_id or mac_hex."
                        .into(),
                );
            }
            None
        }
        AuthState::VaultPinned => {
            return Err("Invalid envelope auth_state 'vault_pinned' in recovery ledger v2.".into());
        }
    };

    let ledger: RecoveryLedgerV2 = serde_json::from_slice(&payload_bytes)
        .map_err(|e| format!("Recovery ledger v2 payload JSON is invalid: {e}"))?;
    validate_recovery_ledger_v2(
        &ledger,
        expected_count,
        expected_min_count,
        expected_exact_gen,
    )?;
    Ok(VerifiedLedgerV2 {
        ledger,
        auth_state: env.auth_state,
        key_id,
        env_sha256,
        payload_sha256,
    })
}

/// Deterministically builds the target ledger from verified `base` and pending transaction `tx`.
pub fn reconstruct_pending_target_ledger(
    base: &RecoveryLedgerV2,
    base_env_sha256: Option<&[u8; 32]>,
    tx: &PendingRecoveryTx,
    auth_state_override: AuthState,
    key_id_override: Option<&[u8; 32]>,
) -> Result<RecoveryLedgerV2, String> {
    if tx.tx_kind == PendingTxKind::V1ToV2Migration {
        return Err("V1ToV2Migration reconstruction must use the v1 migration builder.".into());
    }
    let prev_hash = last_entry_hash_or_zero(base)?;
    if !constant_time_eq(&prev_hash, &tx.target_prev_entry_hash) {
        return Err(
            "Verified base ledger tip hash does not match pending transaction target_prev_entry_hash."
                .into(),
        );
    }
    let next_count = (base.entries.len() as u64)
        .checked_add(1)
        .ok_or_else(|| "Recovery ledger entry count overflow.".to_string())?;
    if next_count != tx.target_count {
        return Err(format!(
            "Verified base ledger count ({}) + 1 != pending target_count ({}).",
            base.entries.len(),
            tx.target_count
        ));
    }
    let id_hex = hex::encode(tx.auth_id_hash);
    if base.entries.iter().any(|e| e.id_hash == id_hex) {
        return Err(
            "Pending transaction auth_id_hash already exists in verified base ledger.".into(),
        );
    }
    let entry = RecoveryLedgerEntryV2 {
        entry_version: 2,
        id_hash: id_hex,
        generation: tx.target_gen,
        channel: tx.channel.as_str().to_string(),
        mode: tx.mode.to_entry_mode(),
        auth_state: auth_state_override,
        target_key_id: key_id_override.map(hex::encode),
        binding_hash: hex::encode(tx.binding_hash),
        prev_entry_hash: hex::encode(prev_hash),
        prev_ledger_sha256: base_env_sha256.map(hex::encode),
        committed_at_ms: tx.started_at_ms,
    };
    let mut out = base.clone();
    out.schema_version = 2;
    out.entries.push(entry);
    validate_recovery_ledger_v2(
        &out,
        Some(tx.target_count),
        tx.target_count,
        Some(tx.target_gen),
    )?;
    Ok(out)
}

// ---------------------------------------------------------------------------
// V2 replay-anchor sealing & verification
// ---------------------------------------------------------------------------

pub struct SealedAnchorV2 {
    pub env_bytes: Vec<u8>,
    pub env_sha256: [u8; 32],
}

pub fn seal_replay_anchor_v2(
    anchor: &ReplayAnchorV2,
    auth_state: AuthState,
    key: Option<&[u8; 32]>,
) -> Result<SealedAnchorV2, String> {
    validate_replay_anchor_v2_fields(anchor)?;
    let payload_bytes = serde_json::to_vec(anchor)
        .map_err(|e| format!("Failed serializing replay anchor v2 payload: {e}"))?;
    let payload_b64 = BASE64_STD.encode(&payload_bytes);

    let (key_id, mac_hex) = match auth_state {
        AuthState::HmacBound => {
            let k = key.ok_or_else(|| "HmacBound anchor requires vault key.".to_string())?;
            let kid_hex = compute_vault_key_id_hex(k);
            if anchor.key_id.as_deref() != Some(kid_hex.as_str()) {
                return Err("ReplayAnchorV2 payload key_id mismatch during sealing.".into());
            }
            let msg = anchor_v2_mac_message(auth_state, &kid_hex, &payload_b64);
            let mac = hmac_sha256_hex(k, msg.as_bytes())?;
            (Some(kid_hex), Some(mac))
        }
        AuthState::KeylessVaultPinned | AuthState::LegacyUnauthenticated => {
            if key.is_some() || anchor.key_id.is_some() {
                return Err(format!(
                    "Cannot attach key or key_id when sealing anchor as '{}'.",
                    auth_state.as_str()
                ));
            }
            (None, None)
        }
        AuthState::VaultPinned => {
            return Err("VaultPinned is not valid for replay anchor v2 envelopes.".into());
        }
    };

    let env = AuthenticatedReplayAnchorV2 {
        format: ANCHOR_ENVELOPE_FORMAT_V2.to_string(),
        auth_state,
        key_id,
        payload_b64,
        mac_hex,
    };
    let env_bytes = serde_json::to_vec_pretty(&env)
        .map_err(|e| format!("Failed serializing replay anchor v2 envelope: {e}"))?;
    if env_bytes.len() as u64 > MAX_ANCHOR_FILE_BYTES {
        return Err("Replay anchor v2 exceeds maximum allowed size.".into());
    }
    let env_sha256 = sha256_bytes(&env_bytes);
    Ok(SealedAnchorV2 {
        env_bytes,
        env_sha256,
    })
}

pub fn validate_replay_anchor_v2_fields(anchor: &ReplayAnchorV2) -> Result<(), String> {
    if anchor.schema_version != 2 {
        return Err(format!(
            "Unsupported replay anchor schema_version {}.",
            anchor.schema_version
        ));
    }
    if anchor.last_sequence_by_channel.len() > MAX_CHANNELS
        || anchor.last_version_by_channel.len() > MAX_CHANNELS
        || anchor.last_build_by_channel.len() > MAX_CHANNELS
    {
        return Err("Replay anchor exceeds maximum channel count.".into());
    }
    for ch in anchor.last_sequence_by_channel.keys() {
        UpdateChannel::parse_canonical(ch)?;
    }
    for (ch, ver) in &anchor.last_version_by_channel {
        UpdateChannel::parse_canonical(ch)?;
        parse_semver_canonical(ver).map_err(|e| {
            format!("Malformed version metadata for channel '{ch}' in replay anchor v2: {e}")
        })?;
    }
    for ch in anchor.last_build_by_channel.keys() {
        UpdateChannel::parse_canonical(ch)?;
    }
    if let Some(ref kid) = anchor.key_id {
        parse_sha256_hex_lower(kid)?;
    }
    if anchor.consumed_recovery_count > 0 {
        let Some(ref d) = anchor.consumed_recovery_ledger_sha256 else {
            return Err("Missing ledger env SHA-256 in replay anchor v2 while count > 0.".into());
        };
        parse_sha256_hex_lower(d)?;
        let Some(ref pd) = anchor.consumed_recovery_ledger_payload_sha256 else {
            return Err(
                "Missing ledger payload SHA-256 in replay anchor v2 while count > 0.".into(),
            );
        };
        parse_sha256_hex_lower(pd)?;
    } else if anchor.consumed_recovery_ledger_sha256.is_some()
        || anchor.consumed_recovery_ledger_payload_sha256.is_some()
    {
        return Err("Replay anchor v2 carries ledger digests while count == 0.".into());
    }
    if anchor.consumed_recovery_ids.len() > MAX_CONSUMED_RECOVERY_IDS {
        return Err("Replay anchor v2 consumed_recovery_ids exceeds bound.".into());
    }
    for id in &anchor.consumed_recovery_ids {
        let norm = validate_auth_id(id)?;
        if norm != *id {
            return Err("Replay anchor v2 contains non-canonical consumed_recovery_id.".into());
        }
    }
    Ok(())
}

#[derive(Debug)]
pub struct VerifiedAnchorV2 {
    pub anchor: ReplayAnchorV2,
    pub auth_state: AuthState,
    pub env_sha256: [u8; 32],
}

pub fn verify_replay_anchor_v2_bytes(
    raw_bytes: &[u8],
    live_key: Option<&[u8; 32]>,
    expected_key_id: Option<&[u8; 32]>,
    expected_env_sha256: Option<&[u8; 32]>,
    allow_unauthenticated_local: bool,
) -> Result<VerifiedAnchorV2, String> {
    if raw_bytes.len() as u64 > MAX_ANCHOR_FILE_BYTES {
        return Err("Replay anchor v2 exceeds maximum allowed size.".into());
    }
    let env_sha256 = sha256_bytes(raw_bytes);
    if let Some(exp_env) = expected_env_sha256 {
        if !constant_time_eq(&env_sha256, exp_env) {
            return Err(
                "Replay anchor v2 SHA-256 does not match OS vault pin (possible tampering).".into(),
            );
        }
    }
    let env: AuthenticatedReplayAnchorV2 = serde_json::from_slice(raw_bytes)
        .map_err(|e| format!("Replay anchor v2 envelope is malformed JSON: {e}"))?;
    if env.format != ANCHOR_ENVELOPE_FORMAT_V2 {
        return Err(format!(
            "Unexpected replay anchor v2 format '{}'.",
            env.format
        ));
    }
    let payload_bytes = decode_canonical_b64_std(&env.payload_b64)?;
    let anchor: ReplayAnchorV2 = serde_json::from_slice(&payload_bytes)
        .map_err(|e| format!("Replay anchor v2 payload JSON is invalid: {e}"))?;
    validate_replay_anchor_v2_fields(&anchor)?;

    match env.auth_state {
        AuthState::HmacBound => {
            let Some(ref kid_hex) = env.key_id else {
                return Err("Replay anchor v2 hmac_bound envelope is missing key_id.".into());
            };
            let kid = parse_sha256_hex_lower(kid_hex)?;
            let Some(ref payload_kid_hex) = anchor.key_id else {
                return Err("Replay anchor v2 payload is missing required key_id.".into());
            };
            let payload_kid = parse_sha256_hex_lower(payload_kid_hex)?;
            if !constant_time_eq(&kid, &payload_kid) {
                return Err("Replay anchor v2 envelope/payload key_id mismatch.".into());
            }
            if let Some(exp_kid) = expected_key_id {
                if !constant_time_eq(&kid, exp_kid) {
                    return Err("Replay anchor v2 key_id does not match vault key_id.".into());
                }
            }
            let Some(ref mac_hex) = env.mac_hex else {
                return Err("Replay anchor v2 hmac_bound envelope is missing mac_hex.".into());
            };
            if !is_valid_sha256_hex_lower(mac_hex) {
                return Err("Replay anchor v2 mac_hex is not canonical lowercase hex.".into());
            }
            let Some(k) = live_key else {
                return Err(
                    "Replay anchor v2 cannot be authenticated because the OS vault key is missing or unavailable (fail-closed)."
                        .into(),
                );
            };
            if !verify_key_id_matches(k, &kid) {
                return Err(
                    "Replay anchor v2 key_id does not match live OS vault key identity.".into(),
                );
            }
            let msg = anchor_v2_mac_message(env.auth_state, kid_hex, &env.payload_b64);
            if !verify_hmac_sha256_hex(k, msg.as_bytes(), mac_hex) {
                return Err(
                    "Replay anchor v2 HMAC-SHA256 verification failed (local tampering detected)."
                        .into(),
                );
            }
        }
        AuthState::KeylessVaultPinned => {
            if env.key_id.is_some() || env.mac_hex.is_some() || anchor.key_id.is_some() {
                return Err(
                    "KeylessVaultPinned replay anchor v2 cannot carry key_id or mac_hex.".into(),
                );
            }
            if expected_env_sha256.is_none() {
                return Err(
                    "KeylessVaultPinned replay anchor v2 requires OS vault SHA-256 pin.".into(),
                );
            }
            if live_key.is_some() {
                return Err(
                    "Unexpected OS vault key present for keyless_vault_pinned replay anchor."
                        .into(),
                );
            }
        }
        AuthState::LegacyUnauthenticated => {
            if !allow_unauthenticated_local {
                return Err(
                    "Unauthenticated replay anchor v2 rejected while authentication is required."
                        .into(),
                );
            }
            if env.key_id.is_some() || env.mac_hex.is_some() || anchor.key_id.is_some() {
                return Err(
                    "LegacyUnauthenticated replay anchor v2 cannot carry key_id or mac_hex.".into(),
                );
            }
        }
        AuthState::VaultPinned => {
            return Err("Invalid envelope auth_state 'vault_pinned' in replay anchor v2.".into());
        }
    }

    Ok(VerifiedAnchorV2 {
        anchor,
        auth_state: env.auth_state,
        env_sha256,
    })
}

/// Helper to build a deterministic `ReplayAnchorV2` from `VaultFloorV2` committed fields.
pub fn build_deterministic_anchor_from_vault_floor(
    floor: &VaultFloorV2,
    key_id_override: Option<[u8; 32]>,
    consumed_ids_tail: Vec<String>,
    updated_at_ms: i64,
) -> ReplayAnchorV2 {
    let (seqs, vers, builds) = channel_maps_from_floors(&floor.committed_channels);
    ReplayAnchorV2 {
        schema_version: 2,
        last_sequence_by_channel: seqs,
        last_version_by_channel: vers,
        last_build_by_channel: builds,
        recovery_generation: floor.committed_recovery_generation,
        consumed_recovery_count: floor.committed_consumed_recovery_count,
        consumed_recovery_ledger_sha256: floor.committed_ledger_env_sha256.map(hex::encode),
        consumed_recovery_ledger_payload_sha256: floor
            .committed_ledger_payload_sha256
            .map(hex::encode),
        key_id: key_id_override.map(hex::encode),
        consumed_recovery_ids: consumed_ids_tail,
        updated_at_ms,
    }
}

/// Normalizes a SemVer string into its canonical representation (no leading `v`/`V`, trimmed),
/// enforcing `MAX_SEMVER_BYTES` (64 ASCII bytes).
pub fn normalize_semver_canonical(raw: &str) -> Result<String, String> {
    let ver = parse_semver_strict(raw)?;
    let canon = ver.to_string();
    parse_semver_canonical(&canon)?;
    Ok(canon)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn max_semver_64() -> String {
        // Exact 64 ASCII byte valid SemVer 2.0.0 string: "999.999.999-alpha." (18) + 46 chars = 64!
        let s = format!("999.999.999-alpha.{}", "a".repeat(46));
        assert_eq!(s.len(), MAX_SEMVER_BYTES);
        assert!(parse_semver_canonical(&s).is_ok());
        s
    }

    #[test]
    fn vault_key_id_domain_separated_and_constant_time() {
        let k1 = [0x11u8; 32];
        let k2 = [0x22u8; 32];
        let id1 = compute_vault_key_id(&k1);
        let plain_sha = sha256_bytes(&k1);
        assert_ne!(id1, plain_sha, "key ID must be domain-separated");
        assert!(verify_key_id_matches(&k1, &id1));
        assert!(!verify_key_id_matches(&k2, &id1));
        assert!(verify_key_id_hex_matches(&k1, &hex::encode(id1)));
        assert!(!verify_key_id_hex_matches(
            &k1,
            &hex::encode(id1).to_ascii_uppercase()
        ));
    }

    #[test]
    fn vault_floor_v2_worst_case_fits_windows_credential_manager_limit() {
        let max_ver = max_semver_64();
        let mut channels = BTreeMap::new();
        for ch in ["stable", "beta", "dev"] {
            channels.insert(
                ch.to_string(),
                ChannelFloor {
                    seq: u64::MAX - 1,
                    version: Some(max_ver.clone()),
                    build: Some(u64::MAX),
                },
            );
        }
        let mut other_seqs = BTreeMap::new();
        other_seqs.insert("beta".to_string(), u64::MAX);
        other_seqs.insert("dev".to_string(), u64::MAX);

        let worst_case = VaultFloorV2 {
            schema_version: 2,
            key_state: VaultKeyState::MissingConfirmed,
            committed_recovery_generation: u64::MAX - 1,
            committed_consumed_recovery_count: (MAX_RECOVERY_LEDGER_ENTRIES - 1) as u64,
            committed_updated_at_ms: i64::MAX,
            committed_channels: channels,
            committed_ledger_env_sha256: Some([0xAA; 32]),
            committed_ledger_payload_sha256: Some([0xBB; 32]),
            committed_key_id: Some([0xCC; 32]),
            committed_anchor_env_sha256: Some([0xDD; 32]),
            pending_tx: Some(PendingRecoveryTx {
                state: PendingTxState::LedgerStaged,
                tx_kind: PendingTxKind::RekeyRecovery,
                channel: UpdateChannel::Stable,
                mode: PendingMode::SignedManifest,
                target_auth_state: AuthState::HmacBound,
                migration_origin: None,
                target_gen: u64::MAX,
                target_count: MAX_RECOVERY_LEDGER_ENTRIES as u64,
                expected_gen: Some(u64::MAX - 1),
                started_at_ms: i64::MAX,
                auth_id_hash: [0x11; 32],
                binding_hash: [0x22; 32],
                target_prev_entry_hash: [0x33; 32],
                prev_key_id: Some([0x44; 32]),
                target_key_id: Some([0x55; 32]),
                target_ledger_env_sha256: Some([0x66; 32]),
                target_ledger_payload_sha256: Some([0x77; 32]),
                target_manifest_sha256: Some([0x88; 32]),
                v1_ledger_sha256: None,
                delta: ChannelDelta {
                    active_seq: Some(u64::MAX),
                    active_version: Some(max_ver),
                    active_build: Some(u64::MAX),
                    other_seqs,
                },
            }),
        };

        let encoded = worst_case
            .encode_compact()
            .expect("worst-case VaultFloorV2 must fit Windows Credential Manager limit");
        let utf16_bytes = encoded.encode_utf16().count() * 2;
        println!(
            "Worst-case VaultFloorV2: binary={} chars={} utf16_bytes={}",
            decode_canonical_b64_url_nopad(encoded.strip_prefix("cvf2:").unwrap())
                .unwrap()
                .len(),
            encoded.len(),
            utf16_bytes
        );
        assert!(
            utf16_bytes <= MAX_VAULT_FLOOR_UTF16_BYTES,
            "worst-case UTF-16 size {utf16_bytes} exceeds {MAX_VAULT_FLOOR_UTF16_BYTES}"
        );
        let decoded = VaultFloorV2::decode_compact(&encoded)
            .expect("worst-case VaultFloorV2 round-trip must succeed");
        assert_eq!(decoded, worst_case);

        // Also verify migration fixture with v1_ledger_sha256 and migration_origin round-trips.
        let mut mig = worst_case.clone();
        if let Some(ref mut tx) = mig.pending_tx {
            tx.tx_kind = PendingTxKind::V1ToV2Migration;
            tx.mode = PendingMode::V1ToV2Migration;
            tx.migration_origin = Some(MigrationOrigin::VaultPinnedV1);
            tx.target_gen = mig.committed_recovery_generation;
            tx.target_count = mig.committed_consumed_recovery_count;
            tx.target_manifest_sha256 = None;
            tx.v1_ledger_sha256 = Some([0x99; 32]);
            tx.delta = ChannelDelta::default();
        }
        let mig_enc = mig.encode_compact().expect("migration fixture fits");
        assert!(mig_enc.encode_utf16().count() * 2 <= MAX_VAULT_FLOOR_UTF16_BYTES);
        assert_eq!(VaultFloorV2::decode_compact(&mig_enc).unwrap(), mig);
    }

    #[test]
    fn vault_floor_v2_rejects_noncanonical_encodings_overflow_and_ambiguous_states() {
        let valid = VaultFloorV2::default();
        let enc = valid.encode_compact().unwrap();
        // Reject padding, whitespace, wrong prefix, trailing byte, and non-canonical pad bits.
        assert!(VaultFloorV2::decode_compact(&format!("{enc}=")).is_err());
        assert!(VaultFloorV2::decode_compact(&format!(" {enc}")).is_err());
        assert!(VaultFloorV2::decode_compact(&enc.replace("cvf2:", "cvf1:")).is_err());
        let mut raw = decode_canonical_b64_url_nopad(enc.strip_prefix("cvf2:").unwrap()).unwrap();
        raw.push(0x00);
        assert!(
            VaultFloorV2::decode_compact(&format!("cvf2:{}", BASE64_URL.encode(&raw))).is_err()
        );
        // Non-canonical trailing base64url bits: flip lowest bit of last char on a 1-byte/2-byte remainder.
        let mut bad_b64 = enc.clone();
        if enc.len() % 4 != 0 {
            let last = bad_b64.pop().unwrap();
            let flipped = if last == 'A' { 'B' } else { 'A' };
            bad_b64.push(flipped);
            assert!(VaultFloorV2::decode_compact(&bad_b64).is_err());
        }

        // checked_add(1) overflow at u64::MAX must fail (never wrap or duplicate generation).
        let overflow = VaultFloorV2 {
            schema_version: 2,
            key_state: VaultKeyState::Bound,
            committed_recovery_generation: u64::MAX,
            committed_consumed_recovery_count: 1,
            committed_updated_at_ms: 100,
            committed_channels: BTreeMap::new(),
            committed_ledger_env_sha256: Some([0xAA; 32]),
            committed_ledger_payload_sha256: Some([0xBB; 32]),
            committed_key_id: Some([0xCC; 32]),
            committed_anchor_env_sha256: None,
            pending_tx: Some(PendingRecoveryTx {
                state: PendingTxState::Prepared,
                tx_kind: PendingTxKind::NormalRecovery,
                channel: UpdateChannel::Stable,
                mode: PendingMode::ExternalTrustedFloor,
                target_auth_state: AuthState::HmacBound,
                migration_origin: None,
                target_gen: u64::MAX,
                target_count: 2,
                expected_gen: None,
                started_at_ms: 101,
                auth_id_hash: [1; 32],
                binding_hash: [2; 32],
                target_prev_entry_hash: [3; 32],
                prev_key_id: Some([0xCC; 32]),
                target_key_id: Some([0xCC; 32]),
                target_ledger_env_sha256: None,
                target_ledger_payload_sha256: Some([4; 32]),
                target_manifest_sha256: None,
                v1_ledger_sha256: None,
                delta: ChannelDelta::default(),
            }),
        };
        assert!(overflow.validate().is_err());

        // Ambiguous combinations rejected.
        let bad_bound = VaultFloorV2 {
            key_state: VaultKeyState::Bound,
            committed_key_id: None,
            ..Default::default()
        };
        assert!(bad_bound.validate().is_err());
        let bad_keyless = VaultFloorV2 {
            key_state: VaultKeyState::KeylessVaultPinned,
            committed_key_id: Some([1; 32]),
            ..Default::default()
        };
        assert!(bad_keyless.validate().is_err());
        let bad_ch = {
            let mut m = BTreeMap::new();
            m.insert(
                "nightly".to_string(),
                ChannelFloor {
                    seq: 1,
                    version: None,
                    build: None,
                },
            );
            VaultFloorV2 {
                committed_channels: m,
                ..Default::default()
            }
        };
        assert!(bad_ch.validate().is_err());
        let bad_ver = {
            let mut m = BTreeMap::new();
            m.insert(
                "stable".to_string(),
                ChannelFloor {
                    seq: 1,
                    version: Some(format!("1.0.0-{}", "a".repeat(60))),
                    build: Some(1),
                },
            );
            VaultFloorV2 {
                committed_channels: m,
                ..Default::default()
            }
        };
        assert!(bad_ver.validate().is_err());
    }

    #[test]
    fn ledger_and_anchor_v2_domain_separation_and_strict_validation() {
        let key = [0x77u8; 32];
        let kid_hex = compute_vault_key_id_hex(&key);
        let e1 = RecoveryLedgerEntryV2 {
            entry_version: 2,
            id_hash: compute_recovery_id_hash("auth-1"),
            generation: 1,
            channel: "stable".to_string(),
            mode: RecoveryEntryMode::ExternalTrustedFloor,
            auth_state: AuthState::HmacBound,
            target_key_id: Some(kid_hex.clone()),
            binding_hash: hex::encode([0x12u8; 32]),
            prev_entry_hash: ZERO_HASH_HEX.to_string(),
            prev_ledger_sha256: None,
            committed_at_ms: 1000,
        };
        let l1 = RecoveryLedgerV2 {
            schema_version: 2,
            migration: None,
            entries: vec![e1.clone()],
        };
        let s1 = seal_recovery_ledger_v2(&l1, AuthState::HmacBound, Some(&key)).unwrap();
        assert!(verify_recovery_ledger_v2_bytes(
            &s1.env_bytes,
            Some(&key),
            Some(&compute_vault_key_id(&key)),
            Some(&s1.env_sha256),
            Some(&s1.payload_sha256),
            false,
            Some(1),
            1,
            Some(1),
        )
        .is_ok());

        // Wrong key rejected even with matching pin disabled.
        let wrong_key = [0x88u8; 32];
        assert!(verify_recovery_ledger_v2_bytes(
            &s1.env_bytes,
            Some(&wrong_key),
            None,
            None,
            None,
            false,
            None,
            1,
            None,
        )
        .is_err());

        // Duplicate v2 generation rejected.
        let h1 = hex::encode(compute_entry_hash_bytes(&e1).unwrap());
        let e2_dup_gen = RecoveryLedgerEntryV2 {
            entry_version: 2,
            id_hash: compute_recovery_id_hash("auth-2"),
            generation: 1, // duplicate!
            channel: "stable".to_string(),
            mode: RecoveryEntryMode::ExternalTrustedFloor,
            auth_state: AuthState::HmacBound,
            target_key_id: Some(kid_hex.clone()),
            binding_hash: hex::encode([0x34u8; 32]),
            prev_entry_hash: h1.clone(),
            prev_ledger_sha256: Some(hex::encode(s1.env_sha256)),
            committed_at_ms: 2000,
        };
        let dup_gen_l = RecoveryLedgerV2 {
            schema_version: 2,
            migration: None,
            entries: vec![e1.clone(), e2_dup_gen],
        };
        assert!(validate_recovery_ledger_v2(&dup_gen_l, None, 0, None)
            .unwrap_err()
            .contains("duplicate generation"));

        // Broken hash chain rejected.
        let e2_bad_chain = RecoveryLedgerEntryV2 {
            entry_version: 2,
            id_hash: compute_recovery_id_hash("auth-2"),
            generation: 2,
            channel: "stable".to_string(),
            mode: RecoveryEntryMode::ExternalTrustedFloor,
            auth_state: AuthState::HmacBound,
            target_key_id: Some(kid_hex.clone()),
            binding_hash: hex::encode([0x34u8; 32]),
            prev_entry_hash: hex::encode([0xFFu8; 32]),
            prev_ledger_sha256: Some(hex::encode(s1.env_sha256)),
            committed_at_ms: 2000,
        };
        assert!(validate_recovery_ledger_v2(
            &RecoveryLedgerV2 {
                schema_version: 2,
                migration: None,
                entries: vec![e1.clone(), e2_bad_chain],
            },
            None,
            0,
            None,
        )
        .unwrap_err()
        .contains("hash chain"));

        // v1 entry after v2 entry rejected.
        let e2_downgrade = RecoveryLedgerEntryV2 {
            entry_version: 1,
            id_hash: compute_recovery_id_hash("auth-2"),
            generation: 2,
            channel: "stable".to_string(),
            mode: RecoveryEntryMode::ExternalTrustedFloor,
            auth_state: AuthState::HmacBound,
            target_key_id: Some(kid_hex.clone()),
            binding_hash: hex::encode([0x34u8; 32]),
            prev_entry_hash: h1,
            prev_ledger_sha256: Some(hex::encode(s1.env_sha256)),
            committed_at_ms: 2000,
        };
        assert!(validate_recovery_ledger_v2(
            &RecoveryLedgerV2 {
                schema_version: 2,
                migration: None,
                entries: vec![e1, e2_downgrade],
            },
            None,
            0,
            None,
        )
        .unwrap_err()
        .contains("downgrades"));

        // Anchor v2 rejects missing key_id, payload/envelope mismatch, and cross-domain MAC reuse.
        let mut anchor = ReplayAnchorV2 {
            schema_version: 2,
            last_sequence_by_channel: BTreeMap::from([("stable".to_string(), 10)]),
            last_version_by_channel: BTreeMap::from([("stable".to_string(), "2.1.0".to_string())]),
            last_build_by_channel: BTreeMap::from([("stable".to_string(), 2)]),
            recovery_generation: 0,
            consumed_recovery_count: 0,
            consumed_recovery_ledger_sha256: None,
            consumed_recovery_ledger_payload_sha256: None,
            key_id: Some(kid_hex.clone()),
            consumed_recovery_ids: Vec::new(),
            updated_at_ms: 1000,
        };
        let sealed_a = seal_replay_anchor_v2(&anchor, AuthState::HmacBound, Some(&key)).unwrap();
        assert!(verify_replay_anchor_v2_bytes(
            &sealed_a.env_bytes,
            Some(&key),
            Some(&compute_vault_key_id(&key)),
            Some(&sealed_a.env_sha256),
            false,
        )
        .is_ok());

        // Cross-domain check: ledger MAC != anchor MAC for identical inputs.
        assert_ne!(
            anchor_v2_mac_message(AuthState::HmacBound, &kid_hex, "e30="),
            ledger_v2_mac_message(AuthState::HmacBound, &kid_hex, "e30=")
        );

        // Missing key_id in payload rejected.
        anchor.key_id = None;
        let bad_payload_b64 = BASE64_STD.encode(serde_json::to_vec(&anchor).unwrap());
        let bad_mac = hmac_sha256_hex(
            &key,
            anchor_v2_mac_message(AuthState::HmacBound, &kid_hex, &bad_payload_b64).as_bytes(),
        )
        .unwrap();
        let bad_env = serde_json::to_vec(&AuthenticatedReplayAnchorV2 {
            format: ANCHOR_ENVELOPE_FORMAT_V2.to_string(),
            auth_state: AuthState::HmacBound,
            key_id: Some(kid_hex),
            payload_b64: bad_payload_b64,
            mac_hex: Some(bad_mac),
        })
        .unwrap();
        assert!(
            verify_replay_anchor_v2_bytes(&bad_env, Some(&key), None, None, false)
                .unwrap_err()
                .contains("missing required key_id")
        );
    }
}
