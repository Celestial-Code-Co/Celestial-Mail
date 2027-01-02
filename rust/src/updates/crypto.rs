//! Audited cryptographic helpers for OTA update verification.
//! Uses maintained RustCrypto (`sha2`), `ed25519-dalek` (`verify_strict`), and `subtle` crates.
//! No custom cryptographic primitives and no private signing keys exist in this module.

use std::io::Read;
use std::path::Path;

use ed25519_dalek::{Signature, VerifyingKey};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

type HmacSha256 = Hmac<Sha256>;

/// Generates 32 cryptographically secure random bytes via OS entropy (`getrandom`).
pub fn random_bytes_32() -> Result<[u8; 32], String> {
    let mut out = [0u8; 32];
    getrandom::getrandom(&mut out)
        .map_err(|e| format!("Failed generating OS cryptographic random bytes: {e}"))?;
    Ok(out)
}

/// Computes RFC 2104 HMAC-SHA256 using `hmac::Hmac<sha2::Sha256>` and returns lowercase hex.
pub fn hmac_sha256_hex(key: &[u8; 32], message: &[u8]) -> Result<String, String> {
    let mut mac = HmacSha256::new_from_slice(key)
        .map_err(|e| format!("Failed initializing HMAC-SHA256: {e}"))?;
    mac.update(message);
    Ok(hex::encode(mac.finalize().into_bytes()))
}

/// Verifies a lowercase/uppercase hex-encoded HMAC-SHA256 tag in constant time.
pub fn verify_hmac_sha256_hex(key: &[u8; 32], message: &[u8], expected_hex: &str) -> bool {
    let trimmed = expected_hex.trim();
    if trimmed.len() != 64 {
        return false;
    }
    let Ok(tag) = hex::decode(trimmed) else {
        return false;
    };
    let Ok(mut mac) = HmacSha256::new_from_slice(key) else {
        return false;
    };
    mac.update(message);
    mac.verify_slice(&tag).is_ok()
}

/// Constant-memory streaming SHA-256 wrapper backed by `sha2::Sha256`.
pub struct Sha256Hasher {
    inner: Sha256,
}

impl Default for Sha256Hasher {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256Hasher {
    pub fn new() -> Self {
        Self {
            inner: Sha256::new(),
        }
    }

    pub fn update(&mut self, data: &[u8]) {
        self.inner.update(data);
    }

    pub fn finalize(self) -> [u8; 32] {
        self.inner.finalize().into()
    }
}

/// Computes SHA-256 digest of a byte slice.
pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut h = Sha256Hasher::new();
    h.update(data);
    h.finalize()
}

/// Constant-time equality comparison using `subtle::ConstantTimeEq`.
/// Note: returns `false` immediately on length mismatch; digests compared here are fixed-length.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.ct_eq(b).into()
}

/// Streams a regular non-symlink / non-reparse-redirection file through SHA-256 in 64 KiB chunks
/// and returns `(lowercase_hex, byte_len)`.
/// Uses `O_NOFOLLOW` on Unix and `FILE_FLAG_OPEN_REPARSE_POINT` + `FileAttributeTagInfo` handle
/// inspection on Windows to defeat symlink/junction/reparse-point races.
pub fn sha256_file_hex(path: &Path) -> Result<(String, u64), String> {
    let mut file = crate::updates::fs_safety::open_regular_file_read_no_reparse(path)
        .map_err(|e| format!("Refusing unsafe file for SHA-256: {e}"))?;
    let mut hasher = Sha256Hasher::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut total: u64 = 0;
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("Failed reading file for SHA-256: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total = total
            .checked_add(n as u64)
            .ok_or_else(|| "File size overflow while computing SHA-256".to_string())?;
    }
    Ok((hex::encode(hasher.finalize()), total))
}

/// Validates a raw 32-byte Ed25519 public key and rejects malformed or small-order weak keys.
pub fn parse_ed25519_verifying_key(pubkey: &[u8; 32]) -> Result<VerifyingKey, String> {
    let vk = VerifyingKey::from_bytes(pubkey)
        .map_err(|e| format!("Invalid Ed25519 public key encoding: {e}"))?;
    if vk.is_weak() {
        return Err("Rejected weak small-order Ed25519 public key.".to_string());
    }
    Ok(vk)
}

/// Strict RFC 8032 Ed25519 verification rejecting non-canonical `R`, `A`, `S >= L`, and weak keys.
pub fn verify_ed25519(pubkey: &[u8; 32], message: &[u8], signature: &[u8; 64]) -> bool {
    let Ok(vk) = parse_ed25519_verifying_key(pubkey) else {
        return false;
    };
    let sig = Signature::from_bytes(signature);
    vk.verify_strict(message, &sig).is_ok()
}

/// Parses and validates a 64-byte hex-encoded Ed25519 signature strictly.
pub fn parse_ed25519_signature_hex(raw_hex: &str) -> Result<[u8; 64], String> {
    let trimmed = raw_hex.trim();
    if trimmed.len() != 128 {
        return Err("Invalid Ed25519 signature length (expected 128 hex chars / 64 bytes).".into());
    }
    let decoded = hex::decode(trimmed)
        .map_err(|_| "Malformed Ed25519 signature hex encoding.".to_string())?;
    decoded
        .try_into()
        .map_err(|_| "Invalid Ed25519 signature byte length (expected 64 bytes).".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_streaming_matches_nist_abc() {
        let mut h = Sha256Hasher::new();
        h.update(b"a");
        h.update(b"bc");
        assert_eq!(
            hex::encode(h.finalize()),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(constant_time_eq(b"abcdef", b"abcdef"));
        assert!(!constant_time_eq(b"abcdef", b"abcdeg"));
        assert!(!constant_time_eq(b"abc", b"abcd"));
    }

    #[test]
    fn rfc8032_ed25519_test_vectors_1_2_3_and_strict_rejections() {
        // RFC 8032 Section 7.1 TEST 1 (empty message)
        let pk1: [u8; 32] =
            hex::decode("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")
                .unwrap()
                .try_into()
                .unwrap();
        let sig1: [u8; 64] = hex::decode(
            "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e06522490155\
             5fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b",
        )
        .unwrap()
        .try_into()
        .unwrap();
        assert!(verify_ed25519(&pk1, b"", &sig1));
        assert!(!verify_ed25519(&pk1, b"x", &sig1));

        // Non-canonical S >= L rejection (add curve order L to S bytes of sig1)
        let mut non_canonical = sig1;
        let order_l: [u8; 32] =
            hex::decode("edd3f55c1a631258d69cf7a2def9de1400000000000000000000000000000010")
                .unwrap()
                .try_into()
                .unwrap();
        let mut carry = 0u16;
        for i in 0..32 {
            let sum = non_canonical[32 + i] as u16 + order_l[i] as u16 + carry;
            non_canonical[32 + i] = sum as u8;
            carry = sum >> 8;
        }
        assert!(
            !verify_ed25519(&pk1, b"", &non_canonical),
            "Non-canonical S >= L signature must be rejected"
        );

        // RFC 8032 Section 7.1 TEST 2 (1 byte 0x72)
        let pk2: [u8; 32] =
            hex::decode("3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c")
                .unwrap()
                .try_into()
                .unwrap();
        let sig2: [u8; 64] = hex::decode(
            "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da\
             085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00",
        )
        .unwrap()
        .try_into()
        .unwrap();
        assert!(verify_ed25519(&pk2, &[0x72], &sig2));

        // RFC 8032 Section 7.1 TEST 3 (2 bytes 0xaf82)
        let pk3: [u8; 32] =
            hex::decode("fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025")
                .unwrap()
                .try_into()
                .unwrap();
        let sig3: [u8; 64] = hex::decode(
            "6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac\
             18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a",
        )
        .unwrap()
        .try_into()
        .unwrap();
        assert!(verify_ed25519(&pk3, &[0xaf, 0x82], &sig3));

        // Flipped bit in signature rejected
        let mut bad_sig = sig3;
        bad_sig[0] ^= 0x01;
        assert!(!verify_ed25519(&pk3, &[0xaf, 0x82], &bad_sig));

        // Weak / small-order identity public key rejected (compressed identity point: [1, 0, ..., 0])
        let mut identity_pk = [0u8; 32];
        identity_pk[0] = 1;
        assert!(parse_ed25519_verifying_key(&identity_pk).is_err());
        assert!(!verify_ed25519(&identity_pk, b"", &sig1));

        // Invalid signature hex / lengths rejected
        assert!(parse_ed25519_signature_hex("abcd").is_err());
        assert!(parse_ed25519_signature_hex(&"zz".repeat(64)).is_err());
        assert!(parse_ed25519_signature_hex(&hex::encode(sig1)).is_ok());
    }

    #[test]
    fn hmac_sha256_rfc4231_style_and_tamper_rejection() {
        let key = [0x42u8; 32];
        let tag = hmac_sha256_hex(&key, b"celestial-anchor-test").unwrap();
        assert_eq!(tag.len(), 64);
        assert!(verify_hmac_sha256_hex(&key, b"celestial-anchor-test", &tag));
        assert!(!verify_hmac_sha256_hex(
            &key,
            b"celestial-anchor-tampered",
            &tag
        ));
        let mut wrong_key = key;
        wrong_key[0] ^= 0x01;
        assert!(!verify_hmac_sha256_hex(
            &wrong_key,
            b"celestial-anchor-test",
            &tag
        ));
        assert!(!verify_hmac_sha256_hex(
            &key,
            b"celestial-anchor-test",
            "abcd"
        ));
        let r1 = random_bytes_32().unwrap();
        let r2 = random_bytes_32().unwrap();
        assert_ne!(r1, r2);
    }
}
