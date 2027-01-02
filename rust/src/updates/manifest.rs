//! Signed OTA update manifest models, `semver`-backed comparison, strict validation,
//! key-rotation support, anti-downgrade, and anti-replay checks.

use std::cmp::Ordering;
use std::collections::HashSet;

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use semver::Version;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::protocols::is_loopback_host;
use crate::updates::crypto::{
    constant_time_eq, parse_ed25519_signature_hex, parse_ed25519_verifying_key, verify_ed25519,
};

/// Maximum allowed OTA signing key identifier length in ASCII bytes.
pub const MAX_KEY_ID_BYTES: usize = 128;

pub const OTA_ENVELOPE_FORMAT: &str = "celestial-ota-v1";
pub const OTA_SCHEMA_VERSION: u32 = 1;
pub const APP_VERSION: &str = "2.0.0";
pub const APP_BUILD_NUMBER: u64 = 1;
pub const RUST_ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Maximum allowed size of a serialized manifest envelope (2 MiB).
pub const MAX_MANIFEST_ENVELOPE_BYTES: usize = 2 * 1024 * 1024;
/// Strict upper bound for a single update package download (512 MiB).
pub const MAX_PACKAGE_BYTES: u64 = 512 * 1024 * 1024;
/// Maximum allowed SemVer string length in ASCII bytes across manifests, anchors, state, and vault.
pub const MAX_SEMVER_BYTES: usize = 64;
/// Maximum allowed channel identifier length in ASCII bytes.
pub const MAX_CHANNEL_BYTES: usize = 32;
/// Maximum allowed clock skew for future-dated `released_at_ms` timestamps (24 hours).
const MAX_FUTURE_RELEASE_SKEW_MS: i64 = 24 * 60 * 60 * 1000;
const MAX_FILENAME_BYTES: usize = 180;
/// Maximum allowed asset entries in a single manifest.
const MAX_MANIFEST_ASSETS: usize = 32;

/// Default GitHub Pages endpoint hosting signed per-channel update manifests.
pub const DEFAULT_MANIFEST_BASE_URL: &str =
    "https://celestial-code-co.github.io/Celestial-Mail/updates";

/// Trusted Ed25519 public key registry (hex-encoded 32-byte public keys).
/// Private keys are NEVER embedded in client binaries or committed to the repository.
/// Release builds inject the publisher public key(s) via `CELESTIAL_UPDATE_PUBKEY_HEX`
/// (and optional `CELESTIAL_UPDATE_ROTATION_PUBKEY_HEX` for safe key rotation).
/// Parsed `(trusted_public_keys, revoked_key_ids)` tuple produced by [`parse_trusted_key_config`].
pub type TrustedKeyConfig = (Vec<(String, [u8; 32])>, Vec<String>);

/// Validates an OTA signing `key_id` consistently between Rust and `scripts/ota/sign_manifest.mjs`.
pub fn validate_key_id(raw: &str, label: &str) -> Result<String, String> {
    if raw.bytes().any(|b| b.is_ascii_control()) {
        return Err(format!("Invalid {label}: contains control characters."));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("Invalid {label}: missing or empty key_id."));
    }
    if trimmed.len() > MAX_KEY_ID_BYTES || !trimmed.is_ascii() {
        return Err(format!(
            "Invalid {label}: key_id must be ASCII and at most {MAX_KEY_ID_BYTES} bytes."
        ));
    }
    if trimmed.bytes().any(|b| b.is_ascii_whitespace()) {
        return Err(format!(
            "Invalid {label}: key_id must not contain internal whitespace."
        ));
    }
    Ok(trimmed.to_string())
}

fn parse_revoked_key_ids_strict(raw: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for part in raw.split(',') {
        if part.bytes().any(|b| b.is_ascii_control()) {
            return Err(
                "Invalid CELESTIAL_UPDATE_REVOKED_KEY_IDS: entry contains control characters."
                    .to_string(),
            );
        }
        let id = part.trim();
        if id.is_empty() {
            continue;
        }
        let validated = validate_key_id(id, "CELESTIAL_UPDATE_REVOKED_KEY_IDS")?;
        if !out.iter().any(|existing: &String| existing == &validated) {
            out.push(validated);
        }
    }
    Ok(out)
}

/// Validates and parses compile-time OTA Ed25519 key configuration strictly instead of
/// silently dropping malformed hex, empty key IDs, duplicate keys/IDs, or revoked keys.
pub fn parse_trusted_key_config(
    primary_hex: Option<&str>,
    primary_id: Option<&str>,
    rotation_hex: Option<&str>,
    rotation_id: Option<&str>,
    revoked_raw: Option<&str>,
) -> Result<TrustedKeyConfig, String> {
    let mut keys: Vec<(String, [u8; 32])> = Vec::new();
    let revoked = match revoked_raw {
        Some(raw) => parse_revoked_key_ids_strict(raw)?,
        None => Vec::new(),
    };

    if let Some(raw_hex) = primary_hex.map(str::trim).filter(|s| !s.is_empty()) {
        let key = parse_ed25519_pubkey_hex(raw_hex)
            .ok_or_else(|| "Malformed or weak CELESTIAL_UPDATE_PUBKEY_HEX.".to_string())?;
        let key_id_raw = match primary_id {
            Some(s) if s.bytes().any(|b| b.is_ascii_control()) => {
                return Err(
                    "Invalid CELESTIAL_UPDATE_KEY_ID: contains control characters.".to_string(),
                );
            }
            Some(s) if !s.trim().is_empty() => s,
            _ => "primary",
        };
        let key_id = validate_key_id(key_id_raw, "CELESTIAL_UPDATE_KEY_ID")?;
        if revoked.iter().any(|r| r == &key_id) {
            return Err(format!(
                "Active primary OTA key_id '{key_id}' is listed in CELESTIAL_UPDATE_REVOKED_KEY_IDS."
            ));
        }
        keys.push((key_id, key));
    } else if primary_id.is_some_and(|s| !s.trim().is_empty()) {
        return Err(
            "CELESTIAL_UPDATE_KEY_ID is set but CELESTIAL_UPDATE_PUBKEY_HEX is missing/empty."
                .to_string(),
        );
    }

    if let Some(rot_hex) = rotation_hex.map(str::trim).filter(|s| !s.is_empty()) {
        if keys.is_empty() {
            return Err(
                "CELESTIAL_UPDATE_ROTATION_PUBKEY_HEX is set without a primary CELESTIAL_UPDATE_PUBKEY_HEX."
                    .to_string(),
            );
        }
        let key = parse_ed25519_pubkey_hex(rot_hex)
            .ok_or_else(|| "Malformed or weak CELESTIAL_UPDATE_ROTATION_PUBKEY_HEX.".to_string())?;
        let key_id_raw = match rotation_id {
            Some(s) if s.bytes().any(|b| b.is_ascii_control()) => {
                return Err(
                    "Invalid CELESTIAL_UPDATE_ROTATION_KEY_ID: contains control characters."
                        .to_string(),
                );
            }
            Some(s) if !s.trim().is_empty() => s,
            _ => "secondary",
        };
        let key_id = validate_key_id(key_id_raw, "CELESTIAL_UPDATE_ROTATION_KEY_ID")?;
        if revoked.iter().any(|r| r == &key_id) {
            return Err(format!(
                "Rotation OTA key_id '{key_id}' is listed in CELESTIAL_UPDATE_REVOKED_KEY_IDS."
            ));
        }
        if keys.iter().any(|(id, _)| id == &key_id) {
            return Err(format!(
                "Duplicate OTA key_id '{key_id}' between primary and rotation keys."
            ));
        }
        if keys
            .iter()
            .any(|(_, existing)| constant_time_eq(existing, &key))
        {
            return Err(
                "CELESTIAL_UPDATE_ROTATION_PUBKEY_HEX must differ from CELESTIAL_UPDATE_PUBKEY_HEX."
                    .to_string(),
            );
        }
        keys.push((key_id, key));
    }

    Ok((keys, revoked))
}

/// Returns any configuration error in compile-time OTA trust variables.
pub fn default_trusted_key_config_error() -> Option<String> {
    parse_trusted_key_config(
        option_env!("CELESTIAL_UPDATE_PUBKEY_HEX"),
        option_env!("CELESTIAL_UPDATE_KEY_ID"),
        option_env!("CELESTIAL_UPDATE_ROTATION_PUBKEY_HEX"),
        option_env!("CELESTIAL_UPDATE_ROTATION_KEY_ID"),
        option_env!("CELESTIAL_UPDATE_REVOKED_KEY_IDS"),
    )
    .err()
}

pub fn default_trusted_public_keys() -> Vec<(String, [u8; 32])> {
    match parse_trusted_key_config(
        option_env!("CELESTIAL_UPDATE_PUBKEY_HEX"),
        option_env!("CELESTIAL_UPDATE_KEY_ID"),
        option_env!("CELESTIAL_UPDATE_ROTATION_PUBKEY_HEX"),
        option_env!("CELESTIAL_UPDATE_ROTATION_KEY_ID"),
        option_env!("CELESTIAL_UPDATE_REVOKED_KEY_IDS"),
    ) {
        Ok((keys, _)) => keys,
        Err(_) => Vec::new(),
    }
}

/// Parses comma-separated revoked key IDs injected at compile time via
/// `CELESTIAL_UPDATE_REVOKED_KEY_IDS` (e.g. `old-2025,compromised-key`).
pub fn parse_revoked_key_ids(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in raw.split(',') {
        let id = part.trim();
        if !id.is_empty() && !out.iter().any(|existing: &String| existing == id) {
            out.push(id.to_string());
        }
    }
    out
}

pub fn default_revoked_key_ids() -> Vec<String> {
    option_env!("CELESTIAL_UPDATE_REVOKED_KEY_IDS")
        .map(parse_revoked_key_ids)
        .unwrap_or_default()
}

pub fn parse_ed25519_pubkey_hex(raw: &str) -> Option<[u8; 32]> {
    let trimmed = raw.trim();
    if trimmed.len() != 64 {
        return None;
    }
    let bytes = hex::decode(trimmed).ok()?;
    let arr: [u8; 32] = bytes.try_into().ok()?;
    parse_ed25519_verifying_key(&arr).ok()?;
    Some(arr)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    #[default]
    Stable,
    Beta,
    Dev,
}

impl UpdateChannel {
    pub fn as_str(&self) -> &'static str {
        match self {
            UpdateChannel::Stable => "stable",
            UpdateChannel::Beta => "beta",
            UpdateChannel::Dev => "dev",
        }
    }

    pub fn parse_strict(raw: &str) -> Result<Self, String> {
        if raw.len() > MAX_CHANNEL_BYTES || !raw.is_ascii() {
            return Err("Unsupported update channel: exceeds length bound or contains non-ASCII characters.".to_string());
        }
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.bytes().any(|b| b.is_ascii_control()) {
            return Err(
                "Unsupported update channel: empty or contains control characters.".to_string(),
            );
        }
        match trimmed.to_ascii_lowercase().as_str() {
            "stable" => Ok(UpdateChannel::Stable),
            "beta" => Ok(UpdateChannel::Beta),
            "dev" | "developer" | "nightly" => Ok(UpdateChannel::Dev),
            other => Err(format!(
                "Unsupported update channel '{other}'. Expected stable, beta, or dev."
            )),
        }
    }

    /// Parses only canonical lowercase channel names (`stable`, `beta`, `dev`) with no aliases.
    pub fn parse_canonical(raw: &str) -> Result<Self, String> {
        if raw.len() > MAX_CHANNEL_BYTES || !raw.is_ascii() {
            return Err("Invalid canonical update channel identifier.".to_string());
        }
        match raw {
            "stable" => Ok(UpdateChannel::Stable),
            "beta" => Ok(UpdateChannel::Beta),
            "dev" => Ok(UpdateChannel::Dev),
            other => Err(format!(
                "Non-canonical or unsupported update channel '{other}'. Expected stable, beta, or dev."
            )),
        }
    }

    pub fn manifest_url(&self, base_url: &str) -> String {
        let base = base_url.trim_end_matches('/');
        format!("{}/{}.json", base, self.as_str())
    }
}

/// Parses strict SemVer 2.0.0 (stripping an optional single leading `v`/`V` tag prefix).
/// Enforces a hard upper bound of [`MAX_SEMVER_BYTES`] (64 ASCII bytes) and rejects control
/// characters or non-ASCII input so every parser, anchor, state, and vault record stays bounded.
pub fn parse_semver_strict(raw: &str) -> Result<Version, String> {
    if raw.len() > MAX_SEMVER_BYTES || !raw.is_ascii() {
        return Err(format!(
            "Invalid SemVer version: must be ASCII and at most {MAX_SEMVER_BYTES} bytes."
        ));
    }
    if raw.bytes().any(|b| b.is_ascii_control()) {
        return Err("Invalid SemVer version: contains control characters.".to_string());
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_SEMVER_BYTES {
        return Err(format!(
            "Invalid SemVer version: empty or exceeds {MAX_SEMVER_BYTES} ASCII bytes."
        ));
    }
    let stripped = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    Version::parse(stripped).map_err(|e| format!("Invalid SemVer version '{trimmed}': {e}"))
}

/// Validates a canonical persisted SemVer string (no surrounding whitespace, no `v`/`V` prefix,
/// ASCII-only, `<= MAX_SEMVER_BYTES`).
pub fn parse_semver_canonical(raw: &str) -> Result<Version, String> {
    if raw.is_empty() || raw.len() > MAX_SEMVER_BYTES || !raw.is_ascii() {
        return Err(format!(
            "Invalid canonical SemVer version: must be 1..={MAX_SEMVER_BYTES} ASCII bytes."
        ));
    }
    if raw
        .bytes()
        .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return Err(
            "Invalid canonical SemVer version: contains whitespace or control characters."
                .to_string(),
        );
    }
    Version::parse(raw).map_err(|e| format!("Invalid canonical SemVer version '{raw}': {e}"))
}

/// Compares `(version, build_number)` pairs using `semver::Version` precedence rules.
pub fn cmp_version_with_build(
    candidate: &Version,
    candidate_build: u64,
    reference: &Version,
    reference_build: u64,
) -> Ordering {
    candidate
        .cmp(reference)
        .then_with(|| candidate_build.cmp(&reference_build))
}

/// Validates that a package filename is strictly safe for storage on Windows and Linux.
pub fn validate_safe_filename(raw: &str) -> Result<String, String> {
    if raw.is_empty() || raw.len() > MAX_FILENAME_BYTES {
        return Err(format!("Invalid update asset filename length for '{raw}'"));
    }
    if raw == "." || raw == ".." {
        return Err(format!("Unsafe update asset filename '{raw}'"));
    }
    if raw.starts_with('.') || raw.starts_with(' ') || raw.ends_with('.') || raw.ends_with(' ') {
        return Err(format!(
            "Update asset filename '{raw}' cannot start/end with dots or spaces"
        ));
    }
    if raw.chars().any(|c| {
        c.is_control()
            || matches!(
                c,
                '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0'
            )
    }) {
        return Err(format!(
            "Update asset filename '{raw}' contains forbidden path or control characters"
        ));
    }
    let stem = raw
        .split('.')
        .next()
        .unwrap_or(raw)
        .trim()
        .to_ascii_uppercase();
    let is_reserved = matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if is_reserved {
        return Err(format!(
            "Update asset filename '{raw}' uses a reserved Windows device name"
        ));
    }
    Ok(raw.to_string())
}

/// Validates that `(os, arch, package_kind, file_name)` represents a known, compatible package.
pub fn validate_package_target(
    os: &str,
    arch: &str,
    package_kind: &str,
    file_name: &str,
) -> Result<(), String> {
    let os_l = os.trim().to_ascii_lowercase();
    let arch_l = arch.trim().to_ascii_lowercase();
    let kind_l = package_kind.trim().to_ascii_lowercase();
    let file_l = file_name.trim().to_ascii_lowercase();

    if !matches!(os_l.as_str(), "windows" | "linux") {
        return Err(format!("Unsupported target OS '{os}' in update manifest"));
    }
    if !matches!(arch_l.as_str(), "x64" | "arm64") {
        return Err(format!(
            "Unsupported target architecture '{arch}' in update manifest"
        ));
    }

    let valid = match (os_l.as_str(), kind_l.as_str()) {
        ("windows", "inno_installer") => file_l.ends_with(".exe"),
        ("linux", "appimage") => file_l.ends_with(".appimage"),
        ("linux", "deb") => file_l.ends_with(".deb"),
        ("linux", "rpm") => file_l.ends_with(".rpm"),
        _ => false,
    };
    if !valid {
        return Err(format!(
            "Unsupported or mismatched package kind '{package_kind}' for {os}/{arch} asset '{file_name}'"
        ));
    }
    Ok(())
}

/// Cryptographic envelope published at `updates/{channel}.json`.
/// Signing the exact UTF-8 bytes encoded in `manifest_canonical_b64` eliminates
/// JSON canonicalization ambiguity across Node.js (CI) and Rust (client).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignedUpdateEnvelope {
    pub format: String,
    pub key_id: String,
    pub manifest_canonical_b64: String,
    pub signature_hex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateManifest {
    pub schema_version: u32,
    pub channel: UpdateChannel,
    /// Monotonic sequence counter for anti-replay protection per channel.
    pub sequence: u64,
    pub version: String,
    pub build_number: u64,
    /// Coordinated Rust engine crate version packaged with this release.
    pub rust_engine_version: String,
    pub released_at_ms: i64,
    /// Expiry timestamp (epoch ms) to block frozen/stale manifest replay attacks.
    pub expires_at_ms: i64,
    #[serde(default)]
    pub minimum_supported_version: Option<String>,
    #[serde(default)]
    pub release_notes: String,
    #[serde(default)]
    pub critical: bool,
    pub assets: Vec<UpdateAsset>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateAsset {
    /// "windows" | "linux"
    pub os: String,
    /// "x64" | "arm64"
    pub arch: String,
    /// "inno_installer" | "appimage" | "deb" | "rpm"
    pub package_kind: String,
    pub file_name: String,
    pub url: String,
    pub size_bytes: u64,
    /// Lowercase 64-hex SHA-256 checksum of the raw package file.
    pub sha256: String,
    /// Optional detached Ed25519 signature over the 32-byte raw SHA-256 digest.
    #[serde(default)]
    pub signature_hex: Option<String>,
}

pub fn current_os() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        "unsupported"
    }
}

pub fn current_arch() -> &'static str {
    if cfg!(target_arch = "x86_64") {
        "x64"
    } else if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "unknown"
    }
}

/// Validates URL syntax, scheme, absence of userinfo/fragments/control chars, and loopback rules.
/// Never performs DNS resolution to grant plaintext HTTP permission.
pub fn validate_update_url(raw: &str, allow_insecure_loopback: bool) -> Result<Url, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return Err("Update URL is empty or contains control characters".to_string());
    }
    let parsed = Url::parse(trimmed).map_err(|e| format!("Invalid update URL '{trimmed}': {e}"))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("Update URL must not contain embedded credentials".to_string());
    }
    if parsed.fragment().is_some() {
        return Err("Update URL must not contain URL fragments".to_string());
    }
    let Some(host) = parsed.host_str() else {
        return Err("Update URL is missing a valid host".to_string());
    };
    match parsed.scheme() {
        "https" => Ok(parsed),
        "http" if allow_insecure_loopback && is_loopback_host(host) => Ok(parsed),
        "http" => Err(format!(
            "Insecure non-HTTPS update URL rejected for host '{host}'"
        )),
        other => Err(format!("Unsupported update URL scheme '{other}'")),
    }
}

pub fn is_allowed_update_url(url: &str, allow_insecure_loopback: bool) -> bool {
    validate_update_url(url, allow_insecure_loopback).is_ok()
}

pub struct ManifestValidationContext<'a> {
    pub expected_channel: UpdateChannel,
    pub trusted_keys: &'a [(String, [u8; 32])],
    pub revoked_key_ids: &'a [String],
    pub installed_version: &'a str,
    pub installed_build: u64,
    pub installed_engine_version: &'a str,
    pub last_seen_sequence: u64,
    pub last_seen_version: Option<&'a str>,
    pub last_seen_build: Option<u64>,
    pub now_ms: i64,
    pub allow_insecure_loopback: bool,
    pub require_asset_signature: bool,
}

/// Validates trusted key registry for uniqueness, non-empty IDs, and strong Ed25519 keys.
fn resolve_trusted_key<'a>(
    trusted_keys: &'a [(String, [u8; 32])],
    revoked_key_ids: &[String],
    key_id: &str,
) -> Result<&'a [u8; 32], String> {
    if trusted_keys.is_empty() {
        return Err(
            "No trusted Ed25519 update public key is configured in this build. Refusing to trust any manifest."
                .to_string(),
        );
    }
    let mut seen = HashSet::new();
    for (kid, pk) in trusted_keys {
        let trimmed = validate_key_id(kid, "trusted key registry")?;
        if !seen.insert(trimmed) {
            return Err(format!(
                "Trusted key registry contains duplicate key_id '{}'.",
                kid.trim()
            ));
        }
        parse_ed25519_verifying_key(pk)?;
    }

    let wanted = validate_key_id(key_id, "update envelope")?;
    if revoked_key_ids.iter().any(|r| r.trim() == wanted) {
        return Err(format!(
            "Update signing key '{wanted}' has been revoked and is rejected."
        ));
    }
    trusted_keys
        .iter()
        .find(|(kid, _)| kid.trim() == wanted)
        .map(|(_, pk)| pk)
        .ok_or_else(|| format!("Untrusted update signing key id '{wanted}'"))
}

/// Verifies envelope format, strict canonical Ed25519 signature, channel binding, expiry,
/// replay sequence, minimum supported version, engine compatibility, assets, and anti-downgrade
/// rules BEFORE trusting any manifest contents.
pub fn verify_and_decode_manifest_ctx(
    envelope_bytes: &[u8],
    ctx: &ManifestValidationContext<'_>,
) -> Result<(UpdateManifest, Ordering), String> {
    if envelope_bytes.len() > MAX_MANIFEST_ENVELOPE_BYTES {
        return Err(format!(
            "Update manifest envelope exceeds maximum allowed size ({} > {MAX_MANIFEST_ENVELOPE_BYTES} bytes).",
            envelope_bytes.len()
        ));
    }
    let env: SignedUpdateEnvelope = serde_json::from_slice(envelope_bytes)
        .map_err(|e| format!("Invalid update envelope JSON: {e}"))?;
    if env.format != OTA_ENVELOPE_FORMAT {
        return Err(format!("Unsupported OTA envelope format '{}'", env.format));
    }

    let pubkey = resolve_trusted_key(ctx.trusted_keys, ctx.revoked_key_ids, &env.key_id)?;
    let sig = parse_ed25519_signature_hex(&env.signature_hex)?;

    let canonical_bytes = BASE64
        .decode(env.manifest_canonical_b64.trim().as_bytes())
        .map_err(|_| "Malformed base64 payload in update envelope".to_string())?;
    if canonical_bytes.is_empty() {
        return Err("Signed update manifest payload is empty".to_string());
    }

    if !verify_ed25519(pubkey, &canonical_bytes, &sig) {
        return Err(
            "Update manifest Ed25519 signature verification failed (tampered or non-canonical manifest rejected)."
                .to_string(),
        );
    }

    let manifest: UpdateManifest = serde_json::from_slice(&canonical_bytes)
        .map_err(|e| format!("Invalid signed update manifest JSON: {e}"))?;

    if manifest.schema_version != OTA_SCHEMA_VERSION {
        return Err(format!(
            "Unsupported update manifest schema version {}",
            manifest.schema_version
        ));
    }
    if manifest.channel != ctx.expected_channel {
        return Err(format!(
            "Update manifest channel mismatch (expected '{}', got '{}')",
            ctx.expected_channel.as_str(),
            manifest.channel.as_str()
        ));
    }
    if manifest.sequence == 0 {
        return Err("Update manifest sequence must be >= 1".to_string());
    }
    if manifest.released_at_ms <= 0 {
        return Err("Update manifest released_at_ms must be positive".to_string());
    }
    if manifest.released_at_ms > ctx.now_ms.saturating_add(MAX_FUTURE_RELEASE_SKEW_MS) {
        return Err("Update manifest released_at_ms is too far in the future".to_string());
    }
    if manifest.expires_at_ms <= manifest.released_at_ms {
        return Err("Update manifest expires_at_ms must be after released_at_ms".to_string());
    }
    if manifest.expires_at_ms <= ctx.now_ms {
        return Err("Update manifest has expired (possible replay attack rejected).".to_string());
    }
    if manifest.sequence < ctx.last_seen_sequence {
        return Err(format!(
            "Update manifest replay detected (sequence {} < last accepted {}).",
            manifest.sequence, ctx.last_seen_sequence
        ));
    }

    let installed = parse_semver_strict(ctx.installed_version)?;
    let candidate = parse_semver_strict(&manifest.version)?;
    let cmp = cmp_version_with_build(
        &candidate,
        manifest.build_number,
        &installed,
        ctx.installed_build,
    );
    if cmp == Ordering::Less {
        return Err(format!(
            "Downgrade rejected: manifest version {} ({}) is older than installed {} ({}).",
            manifest.version, manifest.build_number, ctx.installed_version, ctx.installed_build
        ));
    }

    // Always fail closed if the caller supplied a malformed persisted anti-replay version,
    // regardless of whether the incoming manifest sequence is equal to or higher than last_seen_sequence.
    let parsed_last_seen_version = if let Some(prev_ver_str) = ctx.last_seen_version {
        Some(parse_semver_strict(prev_ver_str).map_err(|e| {
            format!(
                "Malformed stored anti-replay version '{prev_ver_str}' at sequence {}: {e}",
                ctx.last_seen_sequence
            )
        })?)
    } else {
        None
    };

    // Prevent same-sequence version or build substitution (while permitting retries of the exact same update).
    if manifest.sequence == ctx.last_seen_sequence {
        let prev_build = ctx.last_seen_build.unwrap_or(0);
        if let Some(ref prev_ver) = parsed_last_seen_version {
            let prev_ver_str = ctx.last_seen_version.unwrap_or("");
            if cmp_version_with_build(&candidate, manifest.build_number, prev_ver, prev_build)
                == Ordering::Less
            {
                return Err(format!(
                    "Update manifest replay/substitution detected at sequence {} (version {} build {} < {} build {}).",
                    manifest.sequence, manifest.version, manifest.build_number, prev_ver_str, prev_build
                ));
            }
        } else if let Some(pb) = ctx.last_seen_build {
            if manifest.build_number < pb {
                return Err(format!(
                    "Update manifest build replay/substitution detected at sequence {} (build {} < {}).",
                    manifest.sequence, manifest.build_number, pb
                ));
            }
        }
    }

    // Minimum supported version gate (prevents unsupported jump upgrades).
    if let Some(ref min_str) = manifest.minimum_supported_version {
        if !min_str.trim().is_empty() {
            let min_ver = parse_semver_strict(min_str)?;
            if installed < min_ver {
                return Err(format!(
                    "Installed version {} is older than minimum supported version {} for this update. Manual upgrade required.",
                    ctx.installed_version, min_str
                ));
            }
        }
    }

    // Rust engine compatibility & anti-downgrade check.
    let installed_engine = parse_semver_strict(ctx.installed_engine_version)?;
    let candidate_engine = parse_semver_strict(&manifest.rust_engine_version)?;
    if candidate_engine < installed_engine {
        return Err(format!(
            "Incompatible Rust engine downgrade rejected ({} < {}).",
            candidate_engine, installed_engine
        ));
    }

    // Validate all assets and reject excessive lists or duplicates/conflicts.
    if manifest.assets.len() > MAX_MANIFEST_ASSETS {
        return Err(format!(
            "Update manifest contains too many assets ({} > {MAX_MANIFEST_ASSETS}).",
            manifest.assets.len()
        ));
    }
    let mut seen_targets = HashSet::new();
    let mut seen_filenames = HashSet::new();
    for asset in &manifest.assets {
        let safe_name = validate_safe_filename(&asset.file_name)?;
        validate_package_target(&asset.os, &asset.arch, &asset.package_kind, &safe_name)?;

        let target_key = (
            asset.os.trim().to_ascii_lowercase(),
            asset.arch.trim().to_ascii_lowercase(),
            asset.package_kind.trim().to_ascii_lowercase(),
        );
        if !seen_targets.insert(target_key) {
            return Err(format!(
                "Duplicate/conflicting asset entry for {}/{} ({}) in update manifest",
                asset.os, asset.arch, asset.package_kind
            ));
        }
        if !seen_filenames.insert(safe_name.to_ascii_lowercase()) {
            return Err(format!(
                "Duplicate asset filename '{safe_name}' in update manifest"
            ));
        }

        if asset.size_bytes == 0 || asset.size_bytes > MAX_PACKAGE_BYTES {
            return Err(format!(
                "Invalid asset size ({} bytes) for '{safe_name}' (allowed 1..={MAX_PACKAGE_BYTES})",
                asset.size_bytes
            ));
        }
        let sha_trimmed = asset.sha256.trim();
        if sha_trimmed.len() != 64 || hex::decode(sha_trimmed).is_err() {
            return Err(format!("Invalid SHA-256 checksum for asset '{safe_name}'"));
        }

        validate_update_url(&asset.url, ctx.allow_insecure_loopback)?;

        match asset.signature_hex.as_deref().map(str::trim) {
            Some(sig_hex) if !sig_hex.is_empty() => {
                let sig64 = parse_ed25519_signature_hex(sig_hex)?;
                let digest = hex::decode(sha_trimmed).unwrap();
                if !verify_ed25519(pubkey, &digest, &sig64) {
                    return Err(format!(
                        "Asset Ed25519 signature verification failed for '{safe_name}'"
                    ));
                }
            }
            _ if ctx.require_asset_signature => {
                return Err(format!(
                    "Missing required detached Ed25519 signature for asset '{safe_name}'"
                ));
            }
            _ => {}
        }
    }

    Ok((manifest, cmp))
}

/// Convenience wrapper preserving the previous positional signature.
#[allow(clippy::too_many_arguments)]
pub fn verify_and_decode_manifest(
    envelope_bytes: &[u8],
    expected_channel: UpdateChannel,
    trusted_keys: &[(String, [u8; 32])],
    installed_version: &str,
    installed_build: u64,
    last_seen_sequence: u64,
    now_ms: i64,
    allow_insecure_loopback: bool,
) -> Result<(UpdateManifest, Ordering), String> {
    verify_and_decode_manifest_ctx(
        envelope_bytes,
        &ManifestValidationContext {
            expected_channel,
            trusted_keys,
            revoked_key_ids: &[],
            installed_version,
            installed_build,
            installed_engine_version: RUST_ENGINE_VERSION,
            last_seen_sequence,
            last_seen_version: None,
            last_seen_build: None,
            now_ms,
            allow_insecure_loopback,
            require_asset_signature: false,
        },
    )
}

/// Selects the best update asset matching the current OS and architecture.
/// On Linux, prefers `appimage` when running from an AppImage, else `deb` / `rpm` / `appimage`.
pub fn select_best_asset<'a>(
    manifest: &'a UpdateManifest,
    target_os: &str,
    target_arch: &str,
    running_as_appimage: bool,
) -> Option<&'a UpdateAsset> {
    let matches: Vec<&UpdateAsset> = manifest
        .assets
        .iter()
        .filter(|a| {
            a.os.eq_ignore_ascii_case(target_os) && a.arch.eq_ignore_ascii_case(target_arch)
        })
        .collect();
    if matches.is_empty() {
        return None;
    }
    if target_os.eq_ignore_ascii_case("windows") {
        return matches
            .iter()
            .copied()
            .find(|a| a.package_kind.eq_ignore_ascii_case("inno_installer"));
    }
    if target_os.eq_ignore_ascii_case("linux") {
        if running_as_appimage {
            return matches
                .iter()
                .copied()
                .find(|a| a.package_kind.eq_ignore_ascii_case("appimage"))
                .or_else(|| matches.first().copied());
        }
        return matches
            .iter()
            .copied()
            .find(|a| a.package_kind.eq_ignore_ascii_case("deb"))
            .or_else(|| {
                matches
                    .iter()
                    .copied()
                    .find(|a| a.package_kind.eq_ignore_ascii_case("rpm"))
            })
            .or_else(|| {
                matches
                    .iter()
                    .copied()
                    .find(|a| a.package_kind.eq_ignore_ascii_case("appimage"))
            });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_PK1_HEX: &str = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
    const TEST_PK2_HEX: &str = "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c";

    #[test]
    fn parse_trusted_key_config_rejects_revoked_primary_rotation_and_duplicates() {
        // Revoked primary key ID rejected.
        let err = parse_trusted_key_config(
            Some(TEST_PK1_HEX),
            Some("primary-2026"),
            None,
            None,
            Some("old-2025, primary-2026"),
        )
        .unwrap_err();
        assert!(
            err.contains("revoked") || err.contains("REVOKED"),
            "got: {err}"
        );

        // Revoked rotation key ID rejected.
        let err = parse_trusted_key_config(
            Some(TEST_PK1_HEX),
            Some("primary-2026"),
            Some(TEST_PK2_HEX),
            Some("rot-2026"),
            Some("rot-2026"),
        )
        .unwrap_err();
        assert!(
            err.contains("Rotation") && err.contains("REVOKED"),
            "got: {err}"
        );

        // Duplicate key material under different IDs rejected.
        let err = parse_trusted_key_config(
            Some(TEST_PK1_HEX),
            Some("primary-2026"),
            Some(TEST_PK1_HEX),
            Some("secondary-2026"),
            None,
        )
        .unwrap_err();
        assert!(err.contains("must differ"), "got: {err}");

        // Rotation without primary rejected.
        let err = parse_trusted_key_config(None, None, Some(TEST_PK2_HEX), Some("rot-1"), None)
            .unwrap_err();
        assert!(err.contains("without a primary"), "got: {err}");

        // Invalid key IDs (internal whitespace, control chars, too long) rejected.
        assert!(validate_key_id("bad id", "test").is_err());
        assert!(validate_key_id("bad\nid", "test").is_err());
        assert!(validate_key_id(&"a".repeat(MAX_KEY_ID_BYTES + 1), "test").is_err());
        assert!(parse_trusted_key_config(
            Some(TEST_PK1_HEX),
            Some("primary-1"),
            None,
            None,
            Some("ok-id, bad\x07id"),
        )
        .is_err());

        // Valid primary + distinct rotation + unrelated revoked ID succeeds.
        let (keys, revoked) = parse_trusted_key_config(
            Some(TEST_PK1_HEX),
            Some("primary-2026"),
            Some(TEST_PK2_HEX),
            Some("secondary-2026"),
            Some("retired-2025"),
        )
        .expect("valid dual-key config must succeed");
        assert_eq!(keys.len(), 2);
        assert_eq!(revoked, vec!["retired-2025"]);
    }

    #[test]
    fn app_version_and_build_match_pubspec_yaml() {
        let pubspec_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("celestial_mail")
            .join("pubspec.yaml");
        let content = std::fs::read_to_string(&pubspec_path)
            .expect("celestial_mail/pubspec.yaml must exist alongside rust/");
        let ver_line = content
            .lines()
            .find(|l| l.starts_with("version:"))
            .expect("pubspec.yaml must declare version:");
        let raw = ver_line.trim_start_matches("version:").trim();
        let (ver, build_str) = raw
            .split_once('+')
            .expect("pubspec.yaml version must include +<build_number>");
        assert_eq!(
            ver, APP_VERSION,
            "APP_VERSION in manifest.rs must match pubspec.yaml"
        );
        let build: u64 = build_str
            .parse()
            .expect("pubspec.yaml build number must be an integer");
        assert_eq!(
            build, APP_BUILD_NUMBER,
            "APP_BUILD_NUMBER in manifest.rs must match pubspec.yaml"
        );
    }

    #[test]
    fn version_and_build_comparison_rules() {
        let v200 = parse_semver_strict("2.0.0").unwrap();
        let v201 = parse_semver_strict("2.0.1").unwrap();
        let v210_beta = parse_semver_strict("2.1.0-beta.1").unwrap();
        let v210 = parse_semver_strict("2.1.0").unwrap();
        assert_eq!(
            cmp_version_with_build(&v200, 2, &v200, 1),
            Ordering::Greater
        );
        assert_eq!(cmp_version_with_build(&v200, 1, &v200, 2), Ordering::Less);
        assert_eq!(
            cmp_version_with_build(&v201, 1, &v200, 99),
            Ordering::Greater
        );
        assert_eq!(
            cmp_version_with_build(&v210_beta, 1, &v210, 1),
            Ordering::Less
        );
        assert_eq!(cmp_version_with_build(&v200, 1, &v200, 1), Ordering::Equal);
    }
}
