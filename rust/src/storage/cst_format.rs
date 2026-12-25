//! Celestial Storage Technology (`.cst`) — Version 2
//!
//! A native, documented, versioned, authenticated-encrypted container format for
//! Celestial Mail. Combines email content, extended metadata, inline CID image references,
//! deduplicated content-addressed attachment blobs, search index, outbox, sync state,
//! rules, workflows, contacts, calendars, tasks, templates, signatures, and settings
//! into an atomic, crash-recoverable `.cst` file.
//!
//! Cryptography:
//! - SHA-256 (FIPS 180-4)
//! - HMAC-SHA256 (RFC 2104) & HKDF-SHA256 (RFC 5869)
//! - ChaCha20-Poly1305 AEAD (RFC 8439)
//! - Master key stored in Windows Credential Manager (`CredentialVault`)

use crate::authentication::credentials::CredentialVault;
use crate::storage::db::{
    CstMessageExtendedRow, CstRuleExecutionRef, ImportedContactRecord, MailDatabase,
};
use crate::storage::models::*;
use crate::storage::rules::{MailRuleRecord, RuleExecutionLogRecord};
use crate::storage::workflows::{WorkflowExecutionRecord, WorkflowRecord};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use uuid::Uuid;

static CST_FILE_LOCKS: OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = OnceLock::new();

fn acquire_cst_file_lock(path: &Path) -> Arc<Mutex<()>> {
    let key = path.to_string_lossy().to_ascii_lowercase();
    let registry = CST_FILE_LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = registry.lock().unwrap();
    map.entry(key)
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

pub fn is_cst_path(path: &Path) -> bool {
    path.extension()
        .and_then(|v| v.to_str())
        .is_some_and(|v| v.eq_ignore_ascii_case("cst"))
}

pub fn cst_backup_path(destination: &Path) -> PathBuf {
    let mut os = destination.as_os_str().to_os_string();
    os.push(".bak");
    PathBuf::from(os)
}

pub const CST_MAGIC: &[u8; 8] = b"CST1\x00\x00\x00\x01";
pub const CST_FRAME_MAGIC: &[u8; 4] = b"CSTF";
pub const CST_FRAME_TRAILER: &[u8; 4] = b"ENDF";
pub const CST_FORMAT_VERSION: u32 = 2;
pub const CST_FRAME_VERSION: u32 = 3;
pub const CST_SUPPORTED_VERSIONS: &[u32] = &[1, 2, 3];
pub const CST_FLAG_ENCRYPTED: u32 = 1;
pub const CST_MASTER_KEY_VAULT_ID: &str = "celestial_mail.cst_master_key_v1";
const MAX_HEADER_BYTES: usize = 4 * 1024 * 1024;
const MAX_FRAME_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CstFlagDelta {
    pub message_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_read: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_starred: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_important: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_id: Option<String>,
}

/// Encrypted append-only incremental frame appended directly to the single `.cst` file.
/// Avoids rewriting the entire `.cst` snapshot on flag toggles, setting changes, or deletions.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CstDeltaFrame {
    #[serde(default)]
    pub flag_updates: Vec<CstFlagDelta>,
    #[serde(default)]
    pub deleted_message_ids: Vec<String>,
    #[serde(default)]
    pub settings_set: HashMap<String, String>,
}

impl CstDeltaFrame {
    pub fn is_empty(&self) -> bool {
        self.flag_updates.is_empty()
            && self.deleted_message_ids.is_empty()
            && self.settings_set.is_empty()
    }

    pub fn merge_from(&mut self, other: CstDeltaFrame) {
        self.flag_updates.extend(other.flag_updates);
        self.deleted_message_ids.extend(other.deleted_message_ids);
        self.settings_set.extend(other.settings_set);
    }
}

// ============================================================================
// Pure-Rust RFC Cryptography: SHA-256, HMAC-SHA256, HKDF-SHA256, ChaCha20-Poly1305
// ============================================================================

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(sha256(data))
}

pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let hashed = sha256(key);
        k_block[..32].copy_from_slice(&hashed);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }
    let mut i_pad = [0x36u8; 64];
    let mut o_pad = [0x5cu8; 64];
    for i in 0..64 {
        i_pad[i] ^= k_block[i];
        o_pad[i] ^= k_block[i];
    }

    let mut inner = Vec::with_capacity(64 + data.len());
    inner.extend_from_slice(&i_pad);
    inner.extend_from_slice(data);
    let inner_hash = sha256(&inner);

    let mut outer = Vec::with_capacity(64 + 32);
    outer.extend_from_slice(&o_pad);
    outer.extend_from_slice(&inner_hash);
    sha256(&outer)
}

pub fn hkdf_sha256_32(salt: &[u8], ikm: &[u8], info: &[u8]) -> [u8; 32] {
    let prk = hmac_sha256(salt, ikm);
    let mut msg = Vec::with_capacity(info.len() + 1);
    msg.extend_from_slice(info);
    msg.push(0x01);
    hmac_sha256(&prk, &msg)
}

#[inline]
fn quarter_round(state: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    state[a] = state[a].wrapping_add(state[b]);
    state[d] ^= state[a];
    state[d] = state[d].rotate_left(16);

    state[c] = state[c].wrapping_add(state[d]);
    state[b] ^= state[c];
    state[b] = state[b].rotate_left(12);

    state[a] = state[a].wrapping_add(state[b]);
    state[d] ^= state[a];
    state[d] = state[d].rotate_left(8);

    state[c] = state[c].wrapping_add(state[d]);
    state[b] ^= state[c];
    state[b] = state[b].rotate_left(7);
}

fn chacha20_block(key: &[u8; 32], counter: u32, nonce: &[u8; 12]) -> [u8; 64] {
    let mut initial = [0u32; 16];
    initial[0] = 0x61707865;
    initial[1] = 0x3320646e;
    initial[2] = 0x79622d32;
    initial[3] = 0x6b206574;
    for i in 0..8 {
        initial[4 + i] =
            u32::from_le_bytes([key[i * 4], key[i * 4 + 1], key[i * 4 + 2], key[i * 4 + 3]]);
    }
    initial[12] = counter;
    for i in 0..3 {
        initial[13 + i] = u32::from_le_bytes([
            nonce[i * 4],
            nonce[i * 4 + 1],
            nonce[i * 4 + 2],
            nonce[i * 4 + 3],
        ]);
    }

    let mut working = initial;
    for _ in 0..10 {
        quarter_round(&mut working, 0, 4, 8, 12);
        quarter_round(&mut working, 1, 5, 9, 13);
        quarter_round(&mut working, 2, 6, 10, 14);
        quarter_round(&mut working, 3, 7, 11, 15);
        quarter_round(&mut working, 0, 5, 10, 15);
        quarter_round(&mut working, 1, 6, 11, 12);
        quarter_round(&mut working, 2, 7, 8, 13);
        quarter_round(&mut working, 3, 4, 9, 14);
    }

    let mut out = [0u8; 64];
    for i in 0..16 {
        let word = working[i].wrapping_add(initial[i]);
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    out
}

fn chacha20_xor(key: &[u8; 32], counter: u32, nonce: &[u8; 12], data: &mut [u8]) {
    let mut blk_counter = counter;
    for chunk in data.chunks_mut(64) {
        let keystream = chacha20_block(key, blk_counter, nonce);
        for (dst, ks) in chunk.iter_mut().zip(keystream.iter()) {
            *dst ^= *ks;
        }
        blk_counter = blk_counter.wrapping_add(1);
    }
}

fn poly1305_mac(key: &[u8; 32], msg: &[u8]) -> [u8; 16] {
    let mut r_bytes = [0u8; 16];
    r_bytes.copy_from_slice(&key[0..16]);
    r_bytes[3] &= 15;
    r_bytes[7] &= 15;
    r_bytes[11] &= 15;
    r_bytes[15] &= 15;
    r_bytes[4] &= 252;
    r_bytes[8] &= 252;
    r_bytes[12] &= 252;

    let t0 = u32::from_le_bytes([r_bytes[0], r_bytes[1], r_bytes[2], r_bytes[3]]) as u64;
    let t1 = u32::from_le_bytes([r_bytes[4], r_bytes[5], r_bytes[6], r_bytes[7]]) as u64;
    let t2 = u32::from_le_bytes([r_bytes[8], r_bytes[9], r_bytes[10], r_bytes[11]]) as u64;
    let t3 = u32::from_le_bytes([r_bytes[12], r_bytes[13], r_bytes[14], r_bytes[15]]) as u64;

    let r0 = t0 & 0x3ff_ffff;
    let r1 = ((t0 >> 26) | (t1 << 6)) & 0x3ff_ffff;
    let r2 = ((t1 >> 20) | (t2 << 12)) & 0x3ff_ffff;
    let r3 = ((t2 >> 14) | (t3 << 18)) & 0x3ff_ffff;
    let r4 = t3 >> 8;

    let s1 = r1 * 5;
    let s2 = r2 * 5;
    let s3 = r3 * 5;
    let s4 = r4 * 5;

    let mut h0: u64 = 0;
    let mut h1: u64 = 0;
    let mut h2: u64 = 0;
    let mut h3: u64 = 0;
    let mut h4: u64 = 0;

    for chunk in msg.chunks(16) {
        let mut block = [0u8; 17];
        block[..chunk.len()].copy_from_slice(chunk);
        block[chunk.len()] = 1;

        let b0 = u32::from_le_bytes([block[0], block[1], block[2], block[3]]) as u64;
        let b1 = u32::from_le_bytes([block[4], block[5], block[6], block[7]]) as u64;
        let b2 = u32::from_le_bytes([block[8], block[9], block[10], block[11]]) as u64;
        let b3 = u32::from_le_bytes([block[12], block[13], block[14], block[15]]) as u64;

        h0 += b0 & 0x3ff_ffff;
        h1 += ((b0 >> 26) | (b1 << 6)) & 0x3ff_ffff;
        h2 += ((b1 >> 20) | (b2 << 12)) & 0x3ff_ffff;
        h3 += ((b2 >> 14) | (b3 << 18)) & 0x3ff_ffff;
        h4 += (b3 >> 8) | ((block[16] as u64) << 24);

        let d0 = (h0 as u128) * (r0 as u128)
            + (h1 as u128) * (s4 as u128)
            + (h2 as u128) * (s3 as u128)
            + (h3 as u128) * (s2 as u128)
            + (h4 as u128) * (s1 as u128);
        let d1 = (h0 as u128) * (r1 as u128)
            + (h1 as u128) * (r0 as u128)
            + (h2 as u128) * (s4 as u128)
            + (h3 as u128) * (s3 as u128)
            + (h4 as u128) * (s2 as u128);
        let d2 = (h0 as u128) * (r2 as u128)
            + (h1 as u128) * (r1 as u128)
            + (h2 as u128) * (r0 as u128)
            + (h3 as u128) * (s4 as u128)
            + (h4 as u128) * (s3 as u128);
        let d3 = (h0 as u128) * (r3 as u128)
            + (h1 as u128) * (r2 as u128)
            + (h2 as u128) * (r1 as u128)
            + (h3 as u128) * (r0 as u128)
            + (h4 as u128) * (s4 as u128);
        let d4 = (h0 as u128) * (r4 as u128)
            + (h1 as u128) * (r3 as u128)
            + (h2 as u128) * (r2 as u128)
            + (h3 as u128) * (r1 as u128)
            + (h4 as u128) * (r0 as u128);

        let mut c = (d0 >> 26) as u64;
        h0 = (d0 as u64) & 0x3ff_ffff;
        let d1 = d1 + (c as u128);
        c = (d1 >> 26) as u64;
        h1 = (d1 as u64) & 0x3ff_ffff;
        let d2 = d2 + (c as u128);
        c = (d2 >> 26) as u64;
        h2 = (d2 as u64) & 0x3ff_ffff;
        let d3 = d3 + (c as u128);
        c = (d3 >> 26) as u64;
        h3 = (d3 as u64) & 0x3ff_ffff;
        let d4 = d4 + (c as u128);
        c = (d4 >> 26) as u64;
        h4 = (d4 as u64) & 0x3ff_ffff;
        h0 += c * 5;
        c = h0 >> 26;
        h0 &= 0x3ff_ffff;
        h1 += c;
    }

    let mut c = h1 >> 26;
    h1 &= 0x3ff_ffff;
    h2 += c;
    c = h2 >> 26;
    h2 &= 0x3ff_ffff;
    h3 += c;
    c = h3 >> 26;
    h3 &= 0x3ff_ffff;
    h4 += c;
    c = h4 >> 26;
    h4 &= 0x3ff_ffff;
    h0 += c * 5;
    c = h0 >> 26;
    h0 &= 0x3ff_ffff;
    h1 += c;

    let mut g0 = h0 + 5;
    c = g0 >> 26;
    g0 &= 0x3ff_ffff;
    let mut g1 = h1 + c;
    c = g1 >> 26;
    g1 &= 0x3ff_ffff;
    let mut g2 = h2 + c;
    c = g2 >> 26;
    g2 &= 0x3ff_ffff;
    let mut g3 = h3 + c;
    c = g3 >> 26;
    g3 &= 0x3ff_ffff;
    let g4 = (h4 + c).wrapping_sub(1 << 26);

    let mask = (g4 >> 63).wrapping_sub(1);
    g0 &= mask;
    g1 &= mask;
    g2 &= mask;
    g3 &= mask;
    let g4 = g4 & mask;
    let nmask = !mask;
    h0 = (h0 & nmask) | g0;
    h1 = (h1 & nmask) | g1;
    h2 = (h2 & nmask) | g2;
    h3 = (h3 & nmask) | g3;
    h4 = (h4 & nmask) | g4;

    let f0 = ((h0) | (h1 << 26)) as u32 as u64;
    let f1 = ((h1 >> 6) | (h2 << 20)) as u32 as u64;
    let f2 = ((h2 >> 12) | (h3 << 14)) as u32 as u64;
    let f3 = ((h3 >> 18) | (h4 << 8)) as u32 as u64;

    let p0 = u32::from_le_bytes([key[16], key[17], key[18], key[19]]) as u64;
    let p1 = u32::from_le_bytes([key[20], key[21], key[22], key[23]]) as u64;
    let p2 = u32::from_le_bytes([key[24], key[25], key[26], key[27]]) as u64;
    let p3 = u32::from_le_bytes([key[28], key[29], key[30], key[31]]) as u64;

    let mut acc = f0 + p0;
    let w0 = acc as u32;
    acc = (acc >> 32) + f1 + p1;
    let w1 = acc as u32;
    acc = (acc >> 32) + f2 + p2;
    let w2 = acc as u32;
    acc = (acc >> 32) + f3 + p3;
    let w3 = acc as u32;

    let mut tag = [0u8; 16];
    tag[0..4].copy_from_slice(&w0.to_le_bytes());
    tag[4..8].copy_from_slice(&w1.to_le_bytes());
    tag[8..12].copy_from_slice(&w2.to_le_bytes());
    tag[12..16].copy_from_slice(&w3.to_le_bytes());
    tag
}

fn poly1305_aead_input(aad: &[u8], ciphertext: &[u8]) -> Vec<u8> {
    let aad_pad = (16 - (aad.len() % 16)) % 16;
    let ct_pad = (16 - (ciphertext.len() % 16)) % 16;
    let mut mac_data = Vec::with_capacity(aad.len() + aad_pad + ciphertext.len() + ct_pad + 16);
    mac_data.extend_from_slice(aad);
    mac_data.resize(mac_data.len() + aad_pad, 0);
    mac_data.extend_from_slice(ciphertext);
    mac_data.resize(mac_data.len() + ct_pad, 0);
    mac_data.extend_from_slice(&(aad.len() as u64).to_le_bytes());
    mac_data.extend_from_slice(&(ciphertext.len() as u64).to_le_bytes());
    mac_data
}

pub fn chacha20_poly1305_encrypt(
    key: &[u8; 32],
    nonce: &[u8; 12],
    aad: &[u8],
    plaintext: &[u8],
) -> (Vec<u8>, [u8; 16]) {
    let otk_block = chacha20_block(key, 0, nonce);
    let mut otk = [0u8; 32];
    otk.copy_from_slice(&otk_block[..32]);

    let mut ciphertext = plaintext.to_vec();
    chacha20_xor(key, 1, nonce, &mut ciphertext);

    let mac_input = poly1305_aead_input(aad, &ciphertext);
    let tag = poly1305_mac(&otk, &mac_input);
    (ciphertext, tag)
}

pub fn chacha20_poly1305_decrypt(
    key: &[u8; 32],
    nonce: &[u8; 12],
    aad: &[u8],
    ciphertext: &[u8],
    tag: &[u8; 16],
) -> Result<Vec<u8>, String> {
    let otk_block = chacha20_block(key, 0, nonce);
    let mut otk = [0u8; 32];
    otk.copy_from_slice(&otk_block[..32]);

    let mac_input = poly1305_aead_input(aad, ciphertext);
    let expected = poly1305_mac(&otk, &mac_input);

    let mut diff: u8 = 0;
    for (a, b) in expected.iter().zip(tag.iter()) {
        diff |= a ^ b;
    }
    if diff != 0 {
        return Err("Authenticated decryption failed: .cst integrity tag mismatch".to_string());
    }

    let mut plaintext = ciphertext.to_vec();
    chacha20_xor(key, 1, nonce, &mut plaintext);
    Ok(plaintext)
}

fn csprng_bytes<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    let mut filled = 0;
    while filled < N {
        let u = Uuid::new_v4();
        let bytes = u.as_bytes();
        let take = (N - filled).min(16);
        out[filled..filled + take].copy_from_slice(&bytes[..take]);
        filled += take;
    }
    out
}

// ============================================================================
// .cst Key Management & Container Data Structures
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CstHeader {
    pub format: String,
    pub format_version: u32,
    pub cipher: String,
    pub key_id: String,
    pub created_at_utc: String,
    pub message_count: usize,
    pub attachment_count: usize,
    pub unique_blob_count: usize,
    pub deduplicated_bytes_saved: u64,
    pub payload_sha256: String,
    pub account_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CstBlobRecord {
    pub sha256: String,
    pub size_bytes: u64,
    pub content_type: String,
    pub data_base64: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CstAttachmentMeta {
    pub id: String,
    pub message_id: String,
    pub filename: String,
    pub content_type: String,
    pub size_bytes: u64,
    pub content_id: Option<String>,
    pub is_inline: bool,
    pub blob_sha256: Option<String>,
    pub original_local_path: Option<String>,
    pub is_downloaded: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CstMessageEntry {
    pub message: MessageRecord,
    pub inline_cids: HashMap<String, String>, // cid -> blob_sha256
    pub attachment_refs: Vec<CstAttachmentMeta>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CstSearchTermEntry {
    pub message_id: String,
    pub subject: String,
    pub sender: String,
    pub snippet: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CstStorePayload {
    pub format_version: u32,
    pub exported_at_utc: String,
    pub accounts: Vec<AccountRecord>,
    pub folders: Vec<FolderRecord>,
    pub messages: Vec<CstMessageEntry>,
    pub blobs: HashMap<String, CstBlobRecord>,
    pub tags: Vec<TagRecord>,
    pub rules: Vec<MailRuleRecord>,
    pub contacts: Vec<ImportedContactRecord>,
    pub calendars: Vec<CalendarRecord>,
    pub events: Vec<CalendarEventRecord>,
    pub tasks: Vec<TaskRecord>,
    pub settings: HashMap<String, String>,
    pub search_index: Vec<CstSearchTermEntry>,
    #[serde(default)]
    pub message_meta: Vec<CstMessageExtendedRow>,
    #[serde(default)]
    pub account_sync_status: Vec<AccountSyncStatusRecord>,
    #[serde(default)]
    pub sync_state: Vec<SyncStateRecord>,
    #[serde(default)]
    pub outbox: Vec<OutboxMessageRecord>,
    #[serde(default)]
    pub account_identities: Vec<AccountIdentityRecord>,
    #[serde(default)]
    pub saved_searches: Vec<SavedSearchRecord>,
    #[serde(default)]
    pub rule_execution_logs: Vec<RuleExecutionLogRecord>,
    #[serde(default)]
    pub rule_executions: Vec<CstRuleExecutionRef>,
    #[serde(default)]
    pub workflows: Vec<WorkflowRecord>,
    #[serde(default)]
    pub workflow_executions: Vec<WorkflowExecutionRecord>,
    #[serde(default)]
    pub email_templates: Vec<EmailTemplateRecord>,
    #[serde(default)]
    pub email_signatures: Vec<EmailSignatureRecord>,
    #[serde(default)]
    pub contact_groups: Vec<ContactGroupRecord>,
    #[serde(default)]
    pub sync_diagnostics: Vec<SyncDiagnosticRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CstRuntimeInfo {
    pub cst_active: bool,
    pub active_cst_path: Option<String>,
    pub storage_dir: String,
    pub format_version: u32,
    pub cipher: String,
    pub key_id: String,
    pub verified: bool,
    pub last_commit_utc: Option<String>,
    pub last_payload_sha256: Option<String>,
    pub file_size_bytes: u64,
    pub message_count: usize,
    #[serde(default)]
    pub stored_messages: usize,
    #[serde(default)]
    pub all_mail_messages: usize,
    #[serde(default)]
    pub fts_indexed_messages: usize,
    #[serde(default)]
    pub pending_index_messages: usize,
    #[serde(default)]
    pub index_in_sync: bool,
    pub attachment_count: usize,
    #[serde(default)]
    pub downloaded_attachment_count: usize,
    pub inline_cid_count: usize,
    pub unique_blob_count: usize,
    #[serde(default)]
    pub attachment_storage_bytes: u64,
    pub deduplicated_bytes_saved: u64,
    #[serde(default)]
    pub delta_frame_count: usize,
    #[serde(default)]
    pub delta_bytes: u64,
    pub legacy_sqlite_preserved: bool,
    pub legacy_sqlite_path: Option<String>,
    pub pre_migration_backup_path: Option<String>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CstMigrationManifest {
    pub format_version: u32,
    pub migrated_at_utc: String,
    pub legacy_sqlite_path: String,
    pub backup_sqlite_path: String,
    pub cst_path: String,
    pub source_preserved: bool,
    pub verified: bool,
    pub messages_migrated: usize,
    pub unique_blobs_written: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CstExportSummary {
    pub path: String,
    pub format_version: u32,
    pub encrypted: bool,
    pub created_at_utc: String,
    pub message_count: usize,
    pub attachment_count: usize,
    pub unique_blob_count: usize,
    pub deduplicated_bytes_saved: u64,
    pub file_size_bytes: u64,
    pub payload_sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CstValidationReport {
    pub valid: bool,
    pub format_version: u32,
    pub encrypted: bool,
    pub key_id: String,
    pub message_count: usize,
    pub attachment_count: usize,
    pub unique_blob_count: usize,
    pub corrupted_blobs: Vec<String>,
    pub missing_blobs: Vec<String>,
    pub payload_sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CstMigrationReport {
    pub status: String,
    pub cst_path: String,
    pub backup_sqlite_path: String,
    pub source_preserved: bool,
    pub verified: bool,
    pub messages_migrated: usize,
    pub attachments_migrated: usize,
    pub unique_blobs_written: usize,
    pub deduplicated_bytes_saved: u64,
    pub rollback_available: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageDiagnosticsReport {
    pub storage_dir: String,
    pub database_bytes: u64,
    pub attachments_bytes: u64,
    pub cst_archives_bytes: u64,
    pub total_messages: u64,
    pub total_attachments: u64,
    pub duplicate_attachment_groups: usize,
    pub duplicate_reclaimable_bytes: u64,
    pub large_attachments: Vec<LargeAttachmentInfo>,
    pub orphaned_files: Vec<String>,
    pub orphaned_bytes: u64,
    pub missing_attachment_ids: Vec<String>,
    pub corrupted_files: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LargeAttachmentInfo {
    pub id: String,
    pub message_id: String,
    pub filename: String,
    pub size_bytes: u64,
    pub local_path: Option<String>,
}

fn decode_master_key_b64(encoded: &str) -> Result<[u8; 32], String> {
    let raw = BASE64
        .decode(encoded.trim())
        .map_err(|e| format!("Stored CST master key is not valid base64: {e}"))?;
    if raw.len() != 32 {
        return Err(format!(
            "Stored CST master key has invalid length ({} bytes, expected 32).",
            raw.len()
        ));
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(&raw);
    Ok(key)
}

/// Safely retrieves the CST master key from Windows Credential Manager, or creates a new one
/// ONLY when no entry exists (`Ok(None)`). Never overwrites a corrupt entry or ignores vault errors.
pub fn get_or_create_cst_master_key() -> Result<[u8; 32], String> {
    match CredentialVault::get_secret_opt(CST_MASTER_KEY_VAULT_ID)? {
        Some(encoded) => decode_master_key_b64(&encoded),
        None => {
            let key = csprng_bytes::<32>();
            let encoded = BASE64.encode(key);
            CredentialVault::store_secret(CST_MASTER_KEY_VAULT_ID, &encoded)?;
            Ok(key)
        }
    }
}

/// Loads the CST master key for `cst_path`, refusing to silently generate a fresh random key
/// if an existing `.cst` file (or `.cst.bak`) already exists on disk.
pub fn get_or_create_cst_master_key_for_store(cst_path: &Path) -> Result<[u8; 32], String> {
    let has_existing_store = cst_path.is_file() || cst_backup_path(cst_path).is_file();
    match CredentialVault::get_secret_opt(CST_MASTER_KEY_VAULT_ID)? {
        Some(encoded) => decode_master_key_b64(&encoded),
        None if has_existing_store => Err(format!(
            "The encryption master key ({CST_MASTER_KEY_VAULT_ID}) is missing from Windows Credential Manager, \
             but an existing encrypted store was found at {}. Refusing to overwrite or generate a new key so existing mail data stays safe.",
            cst_path.display()
        )),
        None => {
            let key = csprng_bytes::<32>();
            let encoded = BASE64.encode(key);
            CredentialVault::store_secret(CST_MASTER_KEY_VAULT_ID, &encoded)?;
            Ok(key)
        }
    }
}

pub fn list_cst_backups(storage_dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    collect_cst_files(&storage_dir.join("Backups"), &mut files);
    files.sort_by(|a, b| b.0.cmp(&a.0));
    files.into_iter().map(|(p, _)| p).collect()
}

pub fn create_empty_cst_payload() -> CstStorePayload {
    CstStorePayload {
        format_version: CST_FORMAT_VERSION,
        exported_at_utc: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
        accounts: Vec::new(),
        folders: Vec::new(),
        messages: Vec::new(),
        blobs: HashMap::new(),
        tags: Vec::new(),
        rules: Vec::new(),
        contacts: Vec::new(),
        calendars: vec![CalendarRecord {
            id: "cal_default_personal".to_string(),
            account_id: None,
            name: "Personal".to_string(),
            color: "#38BDF8".to_string(),
            is_visible: true,
        }],
        events: Vec::new(),
        tasks: Vec::new(),
        settings: HashMap::new(),
        search_index: Vec::new(),
        message_meta: Vec::new(),
        account_sync_status: Vec::new(),
        sync_state: Vec::new(),
        outbox: Vec::new(),
        account_identities: Vec::new(),
        saved_searches: Vec::new(),
        rule_execution_logs: Vec::new(),
        rule_executions: Vec::new(),
        workflows: Vec::new(),
        workflow_executions: Vec::new(),
        email_templates: Vec::new(),
        email_signatures: Vec::new(),
        contact_groups: Vec::new(),
        sync_diagnostics: Vec::new(),
    }
}

pub fn build_cst_payload_from_db(db: &MailDatabase) -> Result<(CstStorePayload, u64), String> {
    let accounts = db.get_accounts().map_err(|e| e.to_string())?;
    let mut folders = Vec::new();
    for acc in &accounts {
        let mut acc_folders = db.get_folders(&acc.id).map_err(|e| e.to_string())?;
        folders.append(&mut acc_folders);
    }

    let messages = db
        .get_messages_for_rules_scope("all", None, None, &[])
        .map_err(|e| e.to_string())?;
    let tags = db.get_tags().map_err(|e| e.to_string())?;
    let rules = db.get_mail_rules().map_err(|e| e.to_string())?;
    let contacts = db.get_contacts().map_err(|e| e.to_string())?;
    let calendars = db.get_calendars().map_err(|e| e.to_string())?;
    let events = db
        .get_events(i64::MIN / 2, i64::MAX / 2)
        .map_err(|e| e.to_string())?;
    let tasks = db.get_tasks().map_err(|e| e.to_string())?;
    let settings = db.get_all_settings().map_err(|e| e.to_string())?;
    let message_meta = db
        .get_all_message_extended_rows()
        .map_err(|e| e.to_string())?;
    let account_sync_status = db
        .get_all_account_sync_statuses()
        .map_err(|e| e.to_string())?;
    let sync_state = db.get_all_sync_states().map_err(|e| e.to_string())?;
    let outbox = db.get_all_outbox().map_err(|e| e.to_string())?;
    let account_identities = db.get_all_account_identities().map_err(|e| e.to_string())?;
    let saved_searches = db.get_saved_searches().map_err(|e| e.to_string())?;
    let rule_execution_logs = db.get_rule_execution_logs(500).map_err(|e| e.to_string())?;
    let rule_executions = db.get_all_rule_executions().map_err(|e| e.to_string())?;
    let workflows = db.get_workflows().map_err(|e| e.to_string())?;
    let workflow_executions = db.get_workflow_executions(500).map_err(|e| e.to_string())?;
    let email_templates = db.get_email_templates().map_err(|e| e.to_string())?;
    let email_signatures = db.get_email_signatures().map_err(|e| e.to_string())?;
    let contact_groups = db.get_contact_groups().map_err(|e| e.to_string())?;
    let sync_diagnostics = db
        .get_all_sync_diagnostics(500)
        .map_err(|e| e.to_string())?;

    let cached_blobs = db.cached_blobs_snapshot();
    let att_extras: HashMap<String, (Option<String>, bool, Option<String>)> = db
        .get_all_attachment_extended_rows()
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|row| {
            (
                row.attachment_id,
                (row.content_id, row.is_inline, row.sha256),
            )
        })
        .collect();

    let mut blobs: HashMap<String, CstBlobRecord> = HashMap::new();
    let mut sha_backfills: Vec<(String, String)> = Vec::new();
    let mut dedup_saved: u64 = 0;
    let mut cst_messages = Vec::with_capacity(messages.len());
    let mut search_index = Vec::with_capacity(messages.len());

    for msg in messages {
        search_index.push(CstSearchTermEntry {
            message_id: msg.id.clone(),
            subject: msg.subject.clone(),
            sender: format!("{} <{}>", msg.sender_name, msg.sender_address),
            snippet: msg.snippet.clone(),
        });

        let mut inline_cids = HashMap::new();
        let mut attachment_refs = Vec::with_capacity(msg.attachments.len());

        for att in &msg.attachments {
            let (cid_opt, extra_inline, known_sha) = att_extras
                .get(&att.id)
                .cloned()
                .unwrap_or((None, false, None));
            let mut blob_sha = known_sha.clone().filter(|s| cached_blobs.contains_key(s));

            if let Some(ref sha) = blob_sha {
                if let Some(cached) = cached_blobs.get(sha) {
                    if blobs.contains_key(sha) {
                        dedup_saved = dedup_saved.saturating_add(cached.size_bytes);
                    } else {
                        blobs.insert(sha.clone(), cached.clone());
                    }
                }
            } else if att.is_downloaded || att.local_path.is_some() {
                if let Some(ref local_path) = att.local_path {
                    let p = Path::new(local_path);
                    if p.is_file() {
                        let bytes = fs::read(p).map_err(|e| {
                            format!(
                                "Failed reading attachment '{}' for .cst store: {e}",
                                local_path
                            )
                        })?;
                        let hash = sha256_hex(&bytes);
                        if blobs.contains_key(&hash) {
                            dedup_saved = dedup_saved.saturating_add(bytes.len() as u64);
                        } else {
                            blobs.insert(
                                hash.clone(),
                                CstBlobRecord {
                                    sha256: hash.clone(),
                                    size_bytes: bytes.len() as u64,
                                    content_type: att.content_type.clone(),
                                    data_base64: BASE64.encode(&bytes),
                                },
                            );
                        }
                        if known_sha.as_deref() != Some(hash.as_str()) {
                            sha_backfills.push((att.id.clone(), hash.clone()));
                        }
                        blob_sha = Some(hash);
                    }
                }
            }

            let is_inline = extra_inline
                || cid_opt.is_some()
                || att.filename.starts_with("cid:")
                || att.content_type.starts_with("image/");
            if is_inline {
                if let Some(ref sha) = blob_sha {
                    if let Some(ref cid) = cid_opt {
                        inline_cids.insert(cid.clone(), sha.clone());
                    }
                    inline_cids.insert(att.filename.clone(), sha.clone());
                }
            }
            attachment_refs.push(CstAttachmentMeta {
                id: att.id.clone(),
                message_id: att.message_id.clone(),
                filename: att.filename.clone(),
                content_type: att.content_type.clone(),
                size_bytes: att.size_bytes,
                content_id: cid_opt,
                is_inline,
                blob_sha256: blob_sha,
                original_local_path: att.local_path.clone(),
                is_downloaded: att.is_downloaded,
            });
        }

        cst_messages.push(CstMessageEntry {
            message: msg,
            inline_cids,
            attachment_refs,
        });
    }

    if !sha_backfills.is_empty() {
        let _ = db.backfill_attachment_sha256(&sha_backfills);
    }

    let payload = CstStorePayload {
        format_version: CST_FORMAT_VERSION,
        exported_at_utc: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
        accounts,
        folders,
        messages: cst_messages,
        blobs,
        tags,
        rules,
        contacts,
        calendars,
        events,
        tasks,
        settings,
        search_index,
        message_meta,
        account_sync_status,
        sync_state,
        outbox,
        account_identities,
        saved_searches,
        rule_execution_logs,
        rule_executions,
        workflows,
        workflow_executions,
        email_templates,
        email_signatures,
        contact_groups,
        sync_diagnostics,
    };

    Ok((payload, dedup_saved))
}

pub fn commit_runtime_cst(
    db: &MailDatabase,
    destination: &Path,
    master_key: &[u8; 32],
    key_id: &str,
) -> Result<CstExportSummary, String> {
    let (mut payload, dedup_saved) = build_cst_payload_from_db(db)?;
    let inline_cid_count: usize = payload.messages.iter().map(|m| m.inline_cids.len()).sum();
    // Runtime commits verify payload SHA-256 + AEAD encryption in memory plus exact disk byte length,
    // avoiding a redundant full-file decrypt, JSON parse, and base64 decode on every mutation.
    let summary = write_cst_file_inner(
        destination,
        &payload,
        dedup_saved,
        master_key,
        key_id,
        false,
    )?;
    // Move blobs directly into the runtime cache instead of cloning the entire attachment map.
    let blobs_snapshot = std::mem::take(&mut payload.blobs);
    db.update_cst_commit_metadata(blobs_snapshot, &summary, inline_cid_count);
    Ok(summary)
}

/// Cleans interrupted `.cst.tmp-*` staging files and recovers missing primary `.cst`
/// files from `.cst.bak` if that backup validates cleanly. Never hides existing corrupt `.cst`.
pub fn recover_interrupted_cst_writes(
    destination: &Path,
    master_key: &[u8; 32],
) -> Result<bool, String> {
    if let Some(parent) = destination.parent().filter(|p| !p.as_os_str().is_empty()) {
        if parent.is_dir() {
            cleanup_stale_tmp_files(parent);
        }
    }
    let bak_path = cst_backup_path(destination);
    if !destination.exists() && bak_path.is_file() {
        let rep = validate_cst_file(&bak_path, master_key)?;
        if !rep.valid {
            return Err(
                "Backup .cst.bak archive failed validation during crash recovery.".to_string(),
            );
        }
        let parent = destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let tmp_recovery = parent.join(format!(
            ".{}.cst.tmp-recovery-{}",
            destination
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("store"),
            Uuid::new_v4().simple()
        ));
        fs::copy(&bak_path, &tmp_recovery)
            .map_err(|e| format!("Could not stage crash-recovery copy from .cst.bak: {e}"))?;
        let staged_rep = validate_cst_file(&tmp_recovery, master_key).map_err(|e| {
            let _ = fs::remove_file(&tmp_recovery);
            format!("Staged recovery .cst failed verification: {e}")
        })?;
        if !staged_rep.valid {
            let _ = fs::remove_file(&tmp_recovery);
            return Err("Staged recovery .cst contained corrupt or missing blobs.".to_string());
        }
        fs::rename(&tmp_recovery, destination).map_err(|e| {
            let _ = fs::remove_file(&tmp_recovery);
            format!("Could not finalize crash-recovery .cst swap: {e}")
        })?;
        return Ok(true);
    }
    Ok(false)
}

/// Safely recovers a corrupted primary `.cst` from a verified `.cst.bak`, preserving
/// the corrupted file as `<name>.cst.corrupt-<timestamp>` so nothing is silently discarded.
pub fn recover_cst_from_backup(
    destination: &Path,
    master_key: &[u8; 32],
) -> Result<PathBuf, String> {
    let bak_path = cst_backup_path(destination);
    if !bak_path.is_file() {
        return Err(format!(
            "No backup archive found at {} for safe recovery.",
            bak_path.display()
        ));
    }
    let bak_report = validate_cst_file(&bak_path, master_key)?;
    if !bak_report.valid {
        return Err("Backup .cst.bak archive also failed integrity validation.".to_string());
    }
    let _file_lock = acquire_cst_file_lock(destination);
    let _guard = _file_lock.lock().unwrap();
    let quarantine_name = format!(
        "{}.corrupt-{}",
        destination.to_string_lossy(),
        Utc::now().format("%Y%m%d-%H%M%S-%3f")
    );
    let quarantine_path = PathBuf::from(quarantine_name);
    if destination.exists() {
        fs::rename(destination, &quarantine_path).map_err(|e| {
            format!(
                "Could not preserve corrupted .cst at {}: {e}",
                quarantine_path.display()
            )
        })?;
    }
    let tmp_recovery = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .join(format!(".cst.recover-{}", Uuid::new_v4().simple()));
    if let Err(e) = fs::copy(&bak_path, &tmp_recovery) {
        let _ = fs::remove_file(&tmp_recovery);
        return Err(format!("Could not copy backup .cst.bak: {e}"));
    }
    if let Err(e) = fs::rename(&tmp_recovery, destination) {
        let _ = fs::remove_file(&tmp_recovery);
        return Err(format!("Could not restore .cst from backup: {e}"));
    }
    Ok(quarantine_path)
}

#[cfg(windows)]
fn replace_file_atomically(
    tmp_path: &Path,
    destination: &Path,
    bak_path: &Path,
) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    extern "system" {
        fn ReplaceFileW(
            lpReplacedFileName: *const u16,
            lpReplacementFileName: *const u16,
            lpBackupFileName: *const u16,
            dwReplaceFlags: u32,
            lpExclude: *mut std::ffi::c_void,
            lpReserved: *mut std::ffi::c_void,
        ) -> i32;
    }
    let replaced: Vec<u16> = destination
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let replacement: Vec<u16> = tmp_path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let backup: Vec<u16> = bak_path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    const REPLACEFILE_IGNORE_MERGE_ERRORS: u32 = 0x0000_0002;
    let ok = unsafe {
        ReplaceFileW(
            replaced.as_ptr(),
            replacement.as_ptr(),
            backup.as_ptr(),
            REPLACEFILE_IGNORE_MERGE_ERRORS,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if ok != 0 {
        return Ok(());
    }
    let os_err = std::io::Error::last_os_error();
    // Safe fallback: verify backup copy BEFORE touching primary, restore on rename failure.
    let src_len = fs::metadata(destination).map(|m| m.len()).map_err(|e| {
        format!("ReplaceFileW failed ({os_err}) and source metadata unreadable: {e}")
    })?;
    let copied_len = fs::copy(destination, bak_path).map_err(|e| {
        format!("ReplaceFileW failed ({os_err}) and verified backup copy failed: {e}")
    })?;
    if copied_len != src_len {
        return Err(format!(
            "ReplaceFileW failed ({os_err}) and backup size mismatch ({copied_len} != {src_len})"
        ));
    }
    fs::remove_file(destination)
        .map_err(|e| format!("Could not replace existing .cst file (backup kept): {e}"))?;
    if let Err(e) = fs::rename(tmp_path, destination) {
        let _ = fs::copy(bak_path, destination);
        return Err(format!(
            "Could not finalize atomic .cst rename (restored prior .cst from backup): {e}"
        ));
    }
    Ok(())
}

#[cfg(not(windows))]
fn replace_file_atomically(
    tmp_path: &Path,
    destination: &Path,
    bak_path: &Path,
) -> Result<(), String> {
    let src_len = fs::metadata(destination)
        .map(|m| m.len())
        .map_err(|e| e.to_string())?;
    let copied_len = fs::copy(destination, bak_path)
        .map_err(|e| format!("Verified .cst backup copy failed: {e}"))?;
    if copied_len != src_len {
        return Err("Backup copy size mismatch before atomic swap.".to_string());
    }
    fs::rename(tmp_path, destination)
        .map_err(|e| format!("Could not finalize atomic .cst rename: {e}"))
}

pub fn write_cst_file(
    destination: &Path,
    payload: &CstStorePayload,
    deduplicated_bytes_saved: u64,
    master_key: &[u8; 32],
    key_id: &str,
) -> Result<CstExportSummary, String> {
    write_cst_file_inner(
        destination,
        payload,
        deduplicated_bytes_saved,
        master_key,
        key_id,
        true,
    )
}

fn write_cst_file_inner(
    destination: &Path,
    payload: &CstStorePayload,
    deduplicated_bytes_saved: u64,
    master_key: &[u8; 32],
    key_id: &str,
    verify_readback: bool,
) -> Result<CstExportSummary, String> {
    if !is_cst_path(destination) {
        return Err("Celestial Storage files must use the .cst extension.".to_string());
    }

    let file_lock = acquire_cst_file_lock(destination);
    let _file_guard = file_lock.lock().unwrap();

    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| format!("Could not create .cst directory: {e}"))?;

    let payload_json =
        serde_json::to_vec(payload).map_err(|e| format!("Failed to encode .cst payload: {e}"))?;
    let payload_sha = sha256_hex(&payload_json);

    let salt = csprng_bytes::<16>();
    let nonce = csprng_bytes::<12>();
    let derived_key = hkdf_sha256_32(&salt, master_key, b"celestial-cst-v1-aead");

    let attachment_count: usize = payload
        .messages
        .iter()
        .map(|m| m.attachment_refs.len())
        .sum();
    let header = CstHeader {
        format: "CELESTIAL-STORAGE-CST".to_string(),
        format_version: CST_FORMAT_VERSION,
        cipher: "ChaCha20-Poly1305".to_string(),
        key_id: key_id.to_string(),
        created_at_utc: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
        message_count: payload.messages.len(),
        attachment_count,
        unique_blob_count: payload.blobs.len(),
        deduplicated_bytes_saved,
        payload_sha256: payload_sha.clone(),
        account_ids: payload.accounts.iter().map(|a| a.id.clone()).collect(),
    };
    let header_json =
        serde_json::to_vec(&header).map_err(|e| format!("Failed to encode .cst header: {e}"))?;
    if header_json.len() > MAX_HEADER_BYTES {
        return Err(".cst header exceeds maximum supported length".to_string());
    }

    let mut aad = Vec::with_capacity(8 + 4 + 4 + 16 + 12 + 4 + header_json.len());
    aad.extend_from_slice(CST_MAGIC);
    aad.extend_from_slice(&CST_FORMAT_VERSION.to_le_bytes());
    aad.extend_from_slice(&CST_FLAG_ENCRYPTED.to_le_bytes());
    aad.extend_from_slice(&salt);
    aad.extend_from_slice(&nonce);
    aad.extend_from_slice(&(header_json.len() as u32).to_le_bytes());
    aad.extend_from_slice(&header_json);

    let (ciphertext, tag) = chacha20_poly1305_encrypt(&derived_key, &nonce, &aad, &payload_json);

    let tmp_path = parent.join(format!(
        ".{}.cst.tmp-{}",
        destination
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("store"),
        Uuid::new_v4().simple()
    ));

    let write_res = (|| -> Result<u64, String> {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .map_err(|e| format!("Could not stage .cst file: {e}"))?;
        f.write_all(&aad).map_err(|e| e.to_string())?;
        f.write_all(&ciphertext).map_err(|e| e.to_string())?;
        f.write_all(&tag).map_err(|e| e.to_string())?;
        f.flush().map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
        let meta = fs::metadata(&tmp_path).map_err(|e| e.to_string())?;
        Ok(meta.len())
    })();

    let file_size_bytes = match write_res {
        Ok(sz) => sz,
        Err(e) => {
            let _ = fs::remove_file(&tmp_path);
            return Err(e);
        }
    };

    let expected_len = (aad.len() + ciphertext.len() + tag.len()) as u64;
    if file_size_bytes != expected_len {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "Staged .cst size mismatch: wrote {file_size_bytes} bytes, expected {expected_len}."
        ));
    }

    if verify_readback {
        // Full readback decryption + blob SHA-256 verification for exports, backups, and migrations.
        let staged_report = match validate_cst_file(&tmp_path, master_key) {
            Ok(rep) => rep,
            Err(e) => {
                let _ = fs::remove_file(&tmp_path);
                return Err(format!(
                    "Staged .cst file failed post-write verification: {e}"
                ));
            }
        };
        if !staged_report.valid {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!(
                "Staged .cst file failed blob integrity check (corrupted={}, missing={}).",
                staged_report.corrupted_blobs.len(),
                staged_report.missing_blobs.len()
            ));
        }
    }

    // Atomically swap into place while keeping a verified `.cst.bak` copy
    if destination.exists() {
        let bak_path = cst_backup_path(destination);
        if let Err(e) = replace_file_atomically(&tmp_path, destination, &bak_path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(e);
        }
    } else {
        fs::rename(&tmp_path, destination).map_err(|e| {
            let _ = fs::remove_file(&tmp_path);
            format!("Could not finalize atomic .cst write: {e}")
        })?;
    }

    Ok(CstExportSummary {
        path: destination.to_string_lossy().to_string(),
        format_version: CST_FORMAT_VERSION,
        encrypted: true,
        created_at_utc: header.created_at_utc,
        message_count: header.message_count,
        attachment_count: header.attachment_count,
        unique_blob_count: header.unique_blob_count,
        deduplicated_bytes_saved,
        file_size_bytes,
        payload_sha256: payload_sha,
    })
}

/// Appends a single ChaCha20-Poly1305 authenticated delta frame to an existing `.cst` file.
/// Returns the total frame bytes written. Preserves `.cst.bak` on the first delta after a base commit.
pub fn append_cst_delta_frame(
    destination: &Path,
    frame: &CstDeltaFrame,
    master_key: &[u8; 32],
    create_bak_if_missing: bool,
) -> Result<u64, String> {
    if !is_cst_path(destination) || !destination.is_file() {
        return Err("Cannot append delta frame: target .cst file does not exist.".to_string());
    }
    let file_lock = acquire_cst_file_lock(destination);
    let _file_guard = file_lock.lock().unwrap();

    if create_bak_if_missing {
        let bak_path = cst_backup_path(destination);
        let _ = fs::copy(destination, &bak_path);
    }

    let plaintext =
        serde_json::to_vec(frame).map_err(|e| format!("Failed to encode .cst delta frame: {e}"))?;
    let salt = csprng_bytes::<16>();
    let nonce = csprng_bytes::<12>();
    let derived_key = hkdf_sha256_32(&salt, master_key, b"celestial-cst-v3-frame");

    let mut header = Vec::with_capacity(4 + 4 + 16 + 12 + 4);
    header.extend_from_slice(CST_FRAME_MAGIC);
    header.extend_from_slice(&CST_FRAME_VERSION.to_le_bytes());
    header.extend_from_slice(&salt);
    header.extend_from_slice(&nonce);
    header.extend_from_slice(&(plaintext.len() as u32).to_le_bytes());

    let (ciphertext, tag) = chacha20_poly1305_encrypt(&derived_key, &nonce, &header, &plaintext);
    let total_frame_len = (header.len() + ciphertext.len() + tag.len() + 8) as u32;

    let mut f = OpenOptions::new()
        .append(true)
        .open(destination)
        .map_err(|e| format!("Failed to open .cst for delta append: {e}"))?;
    f.write_all(&header).map_err(|e| e.to_string())?;
    f.write_all(&ciphertext).map_err(|e| e.to_string())?;
    f.write_all(&tag).map_err(|e| e.to_string())?;
    f.write_all(CST_FRAME_TRAILER).map_err(|e| e.to_string())?;
    f.write_all(&total_frame_len.to_le_bytes())
        .map_err(|e| e.to_string())?;
    f.flush().map_err(|e| e.to_string())?;
    f.sync_data().map_err(|e| e.to_string())?;
    Ok(total_frame_len as u64)
}

fn apply_delta_frame(payload: &mut CstStorePayload, frame: CstDeltaFrame) {
    if !frame.deleted_message_ids.is_empty() {
        let deleted: HashSet<String> = frame.deleted_message_ids.into_iter().collect();
        payload
            .messages
            .retain(|m| !deleted.contains(&m.message.id));
        payload
            .search_index
            .retain(|s| !deleted.contains(&s.message_id));
        payload
            .message_meta
            .retain(|m| !deleted.contains(&m.message_id));
    }
    if !frame.flag_updates.is_empty() {
        let mut by_id: HashMap<String, usize> = HashMap::with_capacity(payload.messages.len());
        for (idx, entry) in payload.messages.iter().enumerate() {
            by_id.insert(entry.message.id.clone(), idx);
        }
        for upd in frame.flag_updates {
            if let Some(&idx) = by_id.get(&upd.message_id) {
                let msg = &mut payload.messages[idx].message;
                if let Some(v) = upd.is_read {
                    msg.is_read = v;
                }
                if let Some(v) = upd.is_starred {
                    msg.is_starred = v;
                }
                if let Some(v) = upd.is_important {
                    msg.is_important = v;
                }
                if let Some(fid) = upd.folder_id {
                    msg.folder_id = fid;
                }
            }
        }
    }
    for (k, v) in frame.settings_set {
        payload.settings.insert(k, v);
    }
}

pub fn read_cst_file(
    source: &Path,
    master_key: &[u8; 32],
) -> Result<(CstHeader, CstStorePayload), String> {
    let (header, payload, _, _) = read_cst_file_with_stats(source, master_key)?;
    Ok((header, payload))
}

pub fn read_cst_file_with_stats(
    source: &Path,
    master_key: &[u8; 32],
) -> Result<(CstHeader, CstStorePayload, usize, u64), String> {
    let mut f = File::open(source).map_err(|e| format!("Could not open .cst file: {e}"))?;
    let mut all_bytes = Vec::new();
    f.read_to_end(&mut all_bytes)
        .map_err(|e| format!("Could not read .cst file: {e}"))?;

    if all_bytes.len() < 48 + 16 {
        return Err("Corrupt .cst file: file is shorter than minimum container header".to_string());
    }
    if &all_bytes[0..8] != CST_MAGIC {
        return Err("Invalid .cst file: magic signature mismatch".to_string());
    }

    // Walk backward to collect any trailing authenticated `CSTF` incremental delta frames.
    let mut cursor = all_bytes.len();
    let mut frame_ranges: Vec<(usize, usize)> = Vec::new();
    while cursor >= 8 && &all_bytes[cursor - 8..cursor - 4] == CST_FRAME_TRAILER {
        let total_len =
            u32::from_le_bytes(all_bytes[cursor - 4..cursor].try_into().unwrap()) as usize;
        if total_len < 64 || total_len > MAX_FRAME_BYTES || total_len > cursor {
            return Err("Corrupt .cst delta frame: invalid frame length".to_string());
        }
        let start = cursor - total_len;
        if &all_bytes[start..start + 4] != CST_FRAME_MAGIC {
            return Err("Corrupt .cst delta frame: magic signature mismatch".to_string());
        }
        frame_ranges.push((start, cursor));
        cursor = start;
    }
    frame_ranges.reverse();
    let delta_bytes = (all_bytes.len() - cursor) as u64;
    let delta_frame_count = frame_ranges.len();

    let base_bytes = &all_bytes[0..cursor];
    if base_bytes.len() < 48 + 16 {
        return Err("Corrupt .cst file: base container shorter than minimum header".to_string());
    }
    let version = u32::from_le_bytes(base_bytes[8..12].try_into().unwrap());
    if !CST_SUPPORTED_VERSIONS.contains(&version) {
        return Err(format!("Unsupported .cst format version: {version}"));
    }
    let flags = u32::from_le_bytes(base_bytes[12..16].try_into().unwrap());
    if flags & CST_FLAG_ENCRYPTED == 0 {
        return Err("Unsupported unencrypted .cst flags".to_string());
    }
    let mut salt = [0u8; 16];
    salt.copy_from_slice(&base_bytes[16..32]);
    let mut nonce = [0u8; 12];
    nonce.copy_from_slice(&base_bytes[32..44]);
    let header_len = u32::from_le_bytes(base_bytes[44..48].try_into().unwrap()) as usize;
    if header_len == 0 || header_len > MAX_HEADER_BYTES || 48 + header_len + 16 > base_bytes.len() {
        return Err("Corrupt .cst file: invalid header length".to_string());
    }

    let header_bytes = &base_bytes[48..48 + header_len];
    let header: CstHeader = serde_json::from_slice(header_bytes)
        .map_err(|e| format!("Corrupt .cst header JSON: {e}"))?;
    if header.format_version != version {
        return Err(format!(
            "Corrupt .cst header: envelope version ({version}) disagrees with header version ({})",
            header.format_version
        ));
    }

    let aad = &base_bytes[0..48 + header_len];
    let ct_end = base_bytes.len() - 16;
    let ciphertext = &base_bytes[48 + header_len..ct_end];
    let mut tag = [0u8; 16];
    tag.copy_from_slice(&base_bytes[ct_end..]);

    let derived_key = hkdf_sha256_32(&salt, master_key, b"celestial-cst-v1-aead");
    let plaintext = chacha20_poly1305_decrypt(&derived_key, &nonce, aad, ciphertext, &tag)?;
    let actual_sha = sha256_hex(&plaintext);
    if actual_sha != header.payload_sha256 {
        return Err("Corrupt .cst payload: SHA-256 integrity verification failed".to_string());
    }

    let mut payload: CstStorePayload = serde_json::from_slice(&plaintext)
        .map_err(|e| format!("Corrupt .cst payload JSON: {e}"))?;

    for (start, end) in frame_ranges {
        let fbytes = &all_bytes[start..end];
        let fver = u32::from_le_bytes(fbytes[4..8].try_into().unwrap());
        if fver != CST_FRAME_VERSION {
            return Err(format!("Unsupported .cst delta frame version: {fver}"));
        }
        let mut fsalt = [0u8; 16];
        fsalt.copy_from_slice(&fbytes[8..24]);
        let mut fnonce = [0u8; 12];
        fnonce.copy_from_slice(&fbytes[24..36]);
        let ct_len = u32::from_le_bytes(fbytes[36..40].try_into().unwrap()) as usize;
        if 40 + ct_len + 16 + 8 != fbytes.len() {
            return Err("Corrupt .cst delta frame: ciphertext length mismatch".to_string());
        }
        let faad = &fbytes[0..40];
        let fct = &fbytes[40..40 + ct_len];
        let mut ftag = [0u8; 16];
        ftag.copy_from_slice(&fbytes[40 + ct_len..40 + ct_len + 16]);
        let fkey = hkdf_sha256_32(&fsalt, master_key, b"celestial-cst-v3-frame");
        let fplain = chacha20_poly1305_decrypt(&fkey, &fnonce, faad, fct, &ftag)?;
        let delta: CstDeltaFrame = serde_json::from_slice(&fplain)
            .map_err(|e| format!("Corrupt .cst delta frame JSON: {e}"))?;
        apply_delta_frame(&mut payload, delta);
    }

    Ok((header, payload, delta_frame_count, delta_bytes))
}

pub fn validate_cst_payload(header: &CstHeader, payload: &CstStorePayload) -> CstValidationReport {
    let mut corrupted_blobs = Vec::new();
    let mut missing_blobs = Vec::new();

    for (hash, blob) in &payload.blobs {
        match BASE64.decode(&blob.data_base64) {
            Ok(bytes) => {
                if sha256_hex(&bytes) != *hash || bytes.len() as u64 != blob.size_bytes {
                    corrupted_blobs.push(hash.clone());
                }
            }
            Err(_) => corrupted_blobs.push(hash.clone()),
        }
    }

    for entry in &payload.messages {
        for att in &entry.attachment_refs {
            if let Some(ref sha) = att.blob_sha256 {
                if !payload.blobs.contains_key(sha) {
                    missing_blobs.push(format!("{}:{}", att.id, sha));
                }
            }
        }
    }

    let valid = corrupted_blobs.is_empty() && missing_blobs.is_empty();
    CstValidationReport {
        valid,
        format_version: header.format_version,
        encrypted: true,
        key_id: header.key_id.clone(),
        message_count: payload.messages.len(),
        attachment_count: header.attachment_count,
        unique_blob_count: payload.blobs.len(),
        corrupted_blobs,
        missing_blobs,
        payload_sha256: header.payload_sha256.clone(),
    }
}

/// Reads, decrypts, JSON-parses, replays delta frames, and validates a `.cst` store in a single pass.
pub fn read_and_validate_cst_file_with_stats(
    source: &Path,
    master_key: &[u8; 32],
) -> Result<(CstHeader, CstStorePayload, CstValidationReport, usize, u64), String> {
    let (header, payload, delta_frames, delta_bytes) =
        read_cst_file_with_stats(source, master_key)?;
    let report = validate_cst_payload(&header, &payload);
    Ok((header, payload, report, delta_frames, delta_bytes))
}

pub fn read_and_validate_cst_file(
    source: &Path,
    master_key: &[u8; 32],
) -> Result<(CstHeader, CstStorePayload, CstValidationReport), String> {
    let (header, payload, report, _, _) =
        read_and_validate_cst_file_with_stats(source, master_key)?;
    Ok((header, payload, report))
}

pub fn validate_cst_file(
    source: &Path,
    master_key: &[u8; 32],
) -> Result<CstValidationReport, String> {
    let (_, _, report) = read_and_validate_cst_file(source, master_key)?;
    Ok(report)
}

pub fn migrate_sqlite_to_cst(
    db: &MailDatabase,
    destination_cst: &Path,
    master_key: &[u8; 32],
    key_id: &str,
) -> Result<CstMigrationReport, String> {
    // 1. Verify existing SQLite database integrity before migration
    let integrity = db.integrity_check().map_err(|e| e.to_string())?;
    if integrity != "ok" {
        return Err(format!(
            "Source SQLite database failed integrity check: {integrity}"
        ));
    }

    // 2. Recover/clean any incomplete temporary staging files from interrupted runs
    if let Some(parent) = destination_cst
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
    {
        if parent.is_dir() {
            cleanup_stale_tmp_files(parent);
        }
    }

    // 3. Take a rollback-safe SQLite snapshot first
    let backup_dir = db.effective_storage_dir().join("Backups");
    fs::create_dir_all(&backup_dir)
        .map_err(|e| format!("Could not create Backups directory: {e}"))?;
    let backup_sqlite = backup_dir.join(format!(
        "pre-cst-migration-{}.db",
        Utc::now().format("%Y%m%d-%H%M%S-%3f")
    ));
    db.backup_to(&backup_sqlite)
        .map_err(|e| format!("Could not create pre-migration SQLite backup: {e}"))?;

    // 4. Build deduplicated payload and write atomically to .cst
    let (payload, dedup_saved) = build_cst_payload_from_db(db)?;
    let summary = write_cst_file(destination_cst, &payload, dedup_saved, master_key, key_id)?;

    // 5. Verify the migrated .cst archive thoroughly (never deletes source data)
    let report = validate_cst_file(destination_cst, master_key)?;
    if !report.valid {
        return Err(format!(
            "Migrated .cst store failed verification (corrupted={}, missing={}). Original SQLite and backup preserved.",
            report.corrupted_blobs.len(),
            report.missing_blobs.len()
        ));
    }

    Ok(CstMigrationReport {
        status: "verified".to_string(),
        cst_path: summary.path,
        backup_sqlite_path: backup_sqlite.to_string_lossy().to_string(),
        source_preserved: true,
        verified: true,
        messages_migrated: summary.message_count,
        attachments_migrated: summary.attachment_count,
        unique_blobs_written: summary.unique_blob_count,
        deduplicated_bytes_saved: summary.deduplicated_bytes_saved,
        rollback_available: backup_sqlite.is_file(),
    })
}

pub fn restore_cst_to_db(
    db: &MailDatabase,
    source_cst: &Path,
    master_key: &[u8; 32],
) -> Result<CstExportSummary, String> {
    let validation = validate_cst_file(source_cst, master_key)?;
    if !validation.valid {
        return Err("Cannot restore from corrupt or incomplete .cst archive.".to_string());
    }
    let (header, payload) = read_cst_file(source_cst, master_key)?;

    // Create a verified pre-restore rollback copy before modifying the active store
    let backup_dir = db.effective_storage_dir().join("Backups");
    fs::create_dir_all(&backup_dir)
        .map_err(|e| format!("Could not create Backups directory: {e}"))?;
    let (pre_payload, pre_saved) = build_cst_payload_from_db(db)?;
    let rollback_cst = backup_dir.join(format!(
        "pre-restore-rollback-{}.cst",
        Utc::now().format("%Y%m%d-%H%M%S-%3f")
    ));
    write_cst_file(
        &rollback_cst,
        &pre_payload,
        pre_saved,
        master_key,
        CST_MASTER_KEY_VAULT_ID,
    )?;

    db.apply_cst_payload(&payload, false)?;

    // If active CST store is mounted, commit restored state cleanly to active .cst container
    if db.is_cst_active() {
        if let Some(active_path) = db.active_cst_path() {
            commit_runtime_cst(db, &active_path, master_key, CST_MASTER_KEY_VAULT_ID)?;
        }
    }

    let file_size_bytes = fs::metadata(source_cst).map(|m| m.len()).unwrap_or(0);
    Ok(CstExportSummary {
        path: source_cst.to_string_lossy().to_string(),
        format_version: header.format_version,
        encrypted: true,
        created_at_utc: header.created_at_utc,
        message_count: header.message_count,
        attachment_count: header.attachment_count,
        unique_blob_count: header.unique_blob_count,
        deduplicated_bytes_saved: header.deduplicated_bytes_saved,
        file_size_bytes,
        payload_sha256: header.payload_sha256,
    })
}

pub fn search_cst_file(
    source_cst: &Path,
    master_key: &[u8; 32],
    query: &str,
) -> Result<Vec<CstMessageEntry>, String> {
    let (_header, payload) = read_cst_file(source_cst, master_key)?;
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Ok(payload.messages);
    }
    Ok(payload
        .messages
        .into_iter()
        .filter(|entry| {
            let m = &entry.message;
            m.subject.to_lowercase().contains(&q)
                || m.sender_name.to_lowercase().contains(&q)
                || m.sender_address.to_lowercase().contains(&q)
                || m.snippet.to_lowercase().contains(&q)
                || m.body_text.to_lowercase().contains(&q)
                || m.to_recipients
                    .iter()
                    .any(|r| r.to_lowercase().contains(&q))
        })
        .collect())
}

pub fn read_cst_attachment_bytes(
    source_cst: &Path,
    master_key: &[u8; 32],
    message_id: &str,
    attachment_id: &str,
) -> Result<Option<(CstAttachmentMeta, Vec<u8>)>, String> {
    let (_header, payload) = read_cst_file(source_cst, master_key)?;
    for entry in payload.messages {
        if entry.message.id != message_id {
            continue;
        }
        for meta in entry.attachment_refs {
            if meta.id == attachment_id {
                if let Some(ref sha) = meta.blob_sha256 {
                    if let Some(blob) = payload.blobs.get(sha) {
                        let bytes = BASE64
                            .decode(&blob.data_base64)
                            .map_err(|e| format!("Corrupt base64 blob '{sha}': {e}"))?;
                        return Ok(Some((meta, bytes)));
                    }
                }
            }
        }
    }
    Ok(None)
}

pub fn read_cst_inline_image(
    source_cst: &Path,
    master_key: &[u8; 32],
    message_id: &str,
    cid: &str,
) -> Result<Option<(String, Vec<u8>)>, String> {
    let (_header, payload) = read_cst_file(source_cst, master_key)?;
    let target = cid.trim().trim_start_matches('<').trim_end_matches('>');
    for entry in payload.messages {
        if entry.message.id != message_id {
            continue;
        }
        let sha_opt = entry.inline_cids.get(target).cloned().or_else(|| {
            entry
                .inline_cids
                .iter()
                .find(|(k, _)| k.trim_start_matches("cid:") == target)
                .map(|(_, v)| v.clone())
        });
        if let Some(sha) = sha_opt {
            if let Some(blob) = payload.blobs.get(&sha) {
                let bytes = BASE64
                    .decode(&blob.data_base64)
                    .map_err(|e| format!("Corrupt inline blob '{sha}': {e}"))?;
                return Ok(Some((blob.content_type.clone(), bytes)));
            }
        }
    }
    Ok(None)
}

pub fn compute_storage_diagnostics(db: &MailDatabase) -> Result<StorageDiagnosticsReport, String> {
    let storage_dir = db.effective_storage_dir();
    let db_path = storage_dir.join("Data").join("celestial_mail.db");
    let database_bytes = if db.is_cst_active() {
        db.active_cst_path()
            .and_then(|p| fs::metadata(p).map(|m| m.len()).ok())
            .unwrap_or(0)
    } else {
        fs::metadata(&db_path).map(|m| m.len()).unwrap_or(0)
    };

    let att_dir = storage_dir.join("Attachments");
    let mut disk_files: Vec<(PathBuf, u64)> = Vec::new();
    collect_files_recursive(&att_dir, &mut disk_files);
    let attachments_bytes: u64 = disk_files.iter().map(|(_, s)| *s).sum();

    let mut cst_files: Vec<(PathBuf, u64)> = Vec::new();
    collect_cst_files(&storage_dir, &mut cst_files);
    collect_cst_files(&storage_dir.join("Data"), &mut cst_files);
    collect_cst_files(&storage_dir.join("Backups"), &mut cst_files);
    collect_cst_files(&storage_dir.join("Exports"), &mut cst_files);
    let cst_archives_bytes: u64 = cst_files.iter().map(|(_, s)| *s).sum();

    let total_messages = db.message_count().map_err(|e| e.to_string())?;
    let all_attachments = db.get_all_attachment_records().map_err(|e| e.to_string())?;
    let cached_blobs = db.cached_blobs_snapshot();
    let att_extras: HashMap<String, Option<String>> = db
        .get_all_attachment_extended_rows()
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|row| (row.attachment_id, row.sha256))
        .collect();

    let mut referenced_paths: HashSet<String> = HashSet::new();
    let mut hash_groups: HashMap<String, Vec<u64>> = HashMap::new();
    let mut large_attachments = Vec::new();
    let mut missing_attachment_ids = Vec::new();
    let mut corrupted_files = Vec::new();

    for att in &all_attachments {
        if att.size_bytes >= 5 * 1024 * 1024 {
            large_attachments.push(LargeAttachmentInfo {
                id: att.id.clone(),
                message_id: att.message_id.clone(),
                filename: att.filename.clone(),
                size_bytes: att.size_bytes,
                local_path: att.local_path.clone(),
            });
        }
        let in_cst_blobs = att_extras
            .get(&att.id)
            .and_then(|s| s.as_ref())
            .is_some_and(|sha| cached_blobs.contains_key(sha));
        if let Some(ref lp) = att.local_path {
            let norm = lp.to_lowercase();
            referenced_paths.insert(norm);
            let p = Path::new(lp);
            if att.is_downloaded {
                if !p.is_file() {
                    if !in_cst_blobs {
                        missing_attachment_ids.push(att.id.clone());
                    }
                } else if let Ok(bytes) = fs::read(p) {
                    if att.size_bytes > 0 && bytes.len() as u64 != att.size_bytes {
                        corrupted_files.push(lp.clone());
                    }
                    let h = sha256_hex(&bytes);
                    hash_groups.entry(h).or_default().push(bytes.len() as u64);
                }
            }
        } else if att.is_downloaded && !in_cst_blobs {
            missing_attachment_ids.push(att.id.clone());
        }
    }

    let mut duplicate_attachment_groups = 0usize;
    let mut duplicate_reclaimable_bytes = 0u64;
    for sizes in hash_groups.values() {
        if sizes.len() > 1 {
            duplicate_attachment_groups += 1;
            let sum: u64 = sizes.iter().sum();
            duplicate_reclaimable_bytes =
                duplicate_reclaimable_bytes.saturating_add(sum - sizes[0]);
        }
    }

    let mut orphaned_files = Vec::new();
    let mut orphaned_bytes = 0u64;
    for (path, size) in &disk_files {
        let lower = path.to_string_lossy().to_lowercase();
        if !referenced_paths.contains(&lower) {
            orphaned_files.push(path.to_string_lossy().to_string());
            orphaned_bytes = orphaned_bytes.saturating_add(*size);
        }
    }

    Ok(StorageDiagnosticsReport {
        storage_dir: storage_dir.to_string_lossy().to_string(),
        database_bytes,
        attachments_bytes,
        cst_archives_bytes,
        total_messages,
        total_attachments: all_attachments.len() as u64,
        duplicate_attachment_groups,
        duplicate_reclaimable_bytes,
        large_attachments,
        orphaned_files,
        orphaned_bytes,
        missing_attachment_ids,
        corrupted_files,
    })
}

pub fn cleanup_orphaned_attachments(db: &MailDatabase) -> Result<(usize, u64), String> {
    let diag = compute_storage_diagnostics(db)?;
    let mut removed = 0usize;
    let mut freed = 0u64;
    for orphan in &diag.orphaned_files {
        let p = Path::new(orphan);
        if p.is_file() {
            let sz = fs::metadata(p).map(|m| m.len()).unwrap_or(0);
            if fs::remove_file(p).is_ok() {
                removed += 1;
                freed = freed.saturating_add(sz);
            }
        }
    }
    Ok((removed, freed))
}

fn collect_files_recursive(dir: &Path, out: &mut Vec<(PathBuf, u64)>) {
    if !dir.is_dir() {
        return;
    }
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                collect_files_recursive(&p, out);
            } else if p.is_file() {
                let sz = entry.metadata().map(|m| m.len()).unwrap_or(0);
                out.push((p, sz));
            }
        }
    }
}

fn collect_cst_files(dir: &Path, out: &mut Vec<(PathBuf, u64)>) {
    if !dir.is_dir() {
        return;
    }
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file()
                && p.extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.eq_ignore_ascii_case("cst"))
            {
                let sz = entry.metadata().map(|m| m.len()).unwrap_or(0);
                out.push((p, sz));
            }
        }
    }
}

fn cleanup_stale_tmp_files(dir: &Path) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') && name.contains(".cst.tmp-") {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_nist_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn chacha20_poly1305_rfc8439_vector() {
        let key: [u8; 32] = [
            0x80, 0x81, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8a, 0x8b, 0x8c, 0x8d,
            0x8e, 0x8f, 0x90, 0x91, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0x9b,
            0x9c, 0x9d, 0x9e, 0x9f,
        ];
        let nonce: [u8; 12] = [
            0x07, 0x00, 0x00, 0x00, 0x40, 0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47,
        ];
        let aad = [
            0x50, 0x51, 0x52, 0x53, 0xc0, 0xc1, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7,
        ];
        let pt = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";
        let (ct, tag) = chacha20_poly1305_encrypt(&key, &nonce, &aad, pt);
        let expected_tag: [u8; 16] = [
            0x1a, 0xe1, 0x0b, 0x59, 0x4f, 0x09, 0xe2, 0x6a, 0x7e, 0x90, 0x2e, 0xcb, 0xd0, 0x60,
            0x06, 0x91,
        ];
        assert_eq!(tag, expected_tag);
        let dec = chacha20_poly1305_decrypt(&key, &nonce, &aad, &ct, &tag).unwrap();
        assert_eq!(dec, pt);
    }

    #[test]
    fn cst_roundtrip_and_tamper_detection() {
        let dir = std::env::temp_dir().join(format!("cst-test-{}", Uuid::new_v4().simple()));
        fs::create_dir_all(&dir).unwrap();
        let cst_path = dir.join("vault.cst");
        let key = [42u8; 32];
        let payload = create_empty_cst_payload();
        let summary = write_cst_file(&cst_path, &payload, 0, &key, "test-key").unwrap();
        assert!(summary.encrypted);
        assert_eq!(summary.format_version, CST_FORMAT_VERSION);
        let report = validate_cst_file(&cst_path, &key).unwrap();
        assert!(report.valid);
        assert_eq!(report.format_version, CST_FORMAT_VERSION);

        // Wrong key must reject decryption cleanly
        let wrong_key = [99u8; 32];
        assert!(validate_cst_file(&cst_path, &wrong_key).is_err());

        // Tamper with last byte -> must reject
        let mut bytes = fs::read(&cst_path).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xFF;
        fs::write(&cst_path, bytes).unwrap();
        assert!(validate_cst_file(&cst_path, &key).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cst_operational_crud_attachments_inline_search_and_restart() {
        let dir = std::env::temp_dir().join(format!("cst-ops-{}", Uuid::new_v4().simple()));
        let data_dir = dir.join("Data");
        let att_dir = dir.join("Attachments");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&att_dir).unwrap();
        let cst_path = data_dir.join("celestial_mail.cst");
        let key = [7u8; 32];

        let att_file = att_dir.join("logo.png");
        let png_bytes = b"\x89PNG\r\n\x1a\nFAKEPNGPAYLOAD123456";
        fs::write(&att_file, png_bytes).unwrap();

        {
            let db = MailDatabase::open_cst_store(&dir, &cst_path, key, "test-key").unwrap();
            assert!(db.is_cst_active());
            // Ensure NO sqlite file is created on disk
            assert!(!data_dir.join("celestial_mail.db").exists());
            assert!(cst_path.is_file());

            db.insert_account(&AccountRecord {
                id: "acc_1".to_string(),
                email: "alice@example.com".to_string(),
                display_name: "Alice".to_string(),
                provider_type: "generic_imap".to_string(),
                incoming_protocol: "imap".to_string(),
                auth_mode: "password".to_string(),
                imap_host: "imap.example.com".to_string(),
                imap_port: 993,
                imap_ssl: true,
                smtp_host: "smtp.example.com".to_string(),
                smtp_port: 465,
                smtp_ssl: true,
                is_active: true,
                created_at: 1,
                incoming_username: Some("alice@example.com".to_string()),
                incoming_security: "ssl_tls".to_string(),
                smtp_username: Some("alice@example.com".to_string()),
                smtp_security: "ssl_tls".to_string(),
                smtp_auth_mode: "password".to_string(),
                leave_on_server: true,
                oauth_config_json: None,
            })
            .unwrap();
            let inbox = db
                .ensure_account_folder("acc_1", "inbox", "Inbox", "INBOX")
                .unwrap();
            let custom = db.create_folder("acc_1", "Projects", None, false).unwrap();

            db.save_messages_batch(&[MessageRecord {
                id: "msg_1".to_string(),
                account_id: "acc_1".to_string(),
                folder_id: inbox.clone(),
                server_uid: 101,
                server_uidl: None,
                sender_name: "Bob".to_string(),
                sender_address: "bob@example.com".to_string(),
                to_recipients: vec!["alice@example.com".to_string()],
                cc_recipients: vec![],
                bcc_recipients: vec![],
                subject: "Quarterly Rocket Launch".to_string(),
                snippet: "Inline image attached".to_string(),
                body_text: "See inline chart cid:hero-logo".to_string(),
                body_html: Some("<img src=\"cid:hero-logo\">".to_string()),
                timestamp: 1_700_000_000_000,
                is_read: false,
                is_starred: false,
                is_important: false,
                is_draft: false,
                has_attachments: true,
                size_bytes: 512,
                attachments: vec![AttachmentRecord {
                    id: "att_1".to_string(),
                    message_id: "msg_1".to_string(),
                    filename: "logo.png".to_string(),
                    content_type: "image/png".to_string(),
                    size_bytes: png_bytes.len() as u64,
                    local_path: Some(att_file.to_string_lossy().to_string()),
                    is_downloaded: true,
                }],
                tag_ids: vec![],
            }])
            .unwrap();

            db.set_attachment_cid_and_hash(
                "att_1",
                Some("hero-logo"),
                true,
                Some(&sha256_hex(png_bytes)),
            )
            .unwrap();
            db.set_read("msg_1", true).unwrap();
            db.set_starred("msg_1", true).unwrap();
            db.set_message_category("msg_1", "updates").unwrap();
            db.set_setting("theme_mode", "dark").unwrap();
            db.save_tag(&TagRecord {
                id: "tag_vip".to_string(),
                name: "VIP".to_string(),
                color: "#F59E0B".to_string(),
                is_system: false,
            })
            .unwrap();
            db.toggle_message_tag("msg_1", "tag_vip").unwrap();
            db.move_message("msg_1", &custom.id).unwrap();
        }

        // Remove original loose attachment file to prove .cst holds the encrypted blob & inline CID
        fs::remove_file(&att_file).unwrap();

        // Direct .cst search & inline CID retrieval
        let direct_hits = search_cst_file(&cst_path, &key, "rocket").unwrap();
        assert_eq!(direct_hits.len(), 1);
        let inline = read_cst_inline_image(&cst_path, &key, "msg_1", "hero-logo")
            .unwrap()
            .unwrap();
        assert_eq!(inline.0, "image/png");
        assert_eq!(inline.1, png_bytes);

        // Simulate full application restart: reopen purely from .cst into a fresh engine
        let reopened = MailDatabase::open_cst_store(&dir, &cst_path, key, "test-key").unwrap();
        assert_eq!(reopened.message_count().unwrap(), 1);
        assert_eq!(
            reopened.get_setting("theme_mode").unwrap().as_deref(),
            Some("dark")
        );
        let loaded = reopened.get_message_by_id("msg_1").unwrap().unwrap();
        assert!(loaded.is_read);
        assert!(loaded.is_starred);
        assert_eq!(loaded.tag_ids, vec!["tag_vip".to_string()]);
        let ext = reopened
            .get_message_extended_meta("msg_1")
            .unwrap()
            .unwrap();
        assert_eq!(ext.category, "updates");
        let (_fname, _ct, att_bytes) = reopened.read_attachment_bytes("att_1").unwrap();
        assert_eq!(att_bytes, png_bytes);

        // Delete message and confirm persistence after reopen
        reopened.delete_message("msg_1").unwrap();
        drop(reopened);
        let after_del = MailDatabase::open_cst_store(&dir, &cst_path, key, "test-key").unwrap();
        assert_eq!(after_del.message_count().unwrap(), 0);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cst_interrupted_write_recovery_and_sqlite_migration() {
        let dir = std::env::temp_dir().join(format!("cst-mig-{}", Uuid::new_v4().simple()));
        let data_dir = dir.join("Data");
        fs::create_dir_all(&data_dir).unwrap();
        let db_path = data_dir.join("celestial_mail.db");
        let cst_path = data_dir.join("celestial_mail.cst");
        let key = [19u8; 32];

        // Create legacy SQLite data
        let sqlite_db = MailDatabase::new(&db_path).unwrap();
        sqlite_db.set_setting("theme_mode", "light").unwrap();
        sqlite_db
            .insert_account(&AccountRecord {
                id: "acc_leg".to_string(),
                email: "legacy@example.com".to_string(),
                display_name: "Legacy".to_string(),
                provider_type: "generic_imap".to_string(),
                incoming_protocol: "imap".to_string(),
                auth_mode: "password".to_string(),
                imap_host: "imap.example.com".to_string(),
                imap_port: 993,
                imap_ssl: true,
                smtp_host: "smtp.example.com".to_string(),
                smtp_port: 465,
                smtp_ssl: true,
                is_active: true,
                created_at: 1,
                incoming_username: Some("legacy@example.com".to_string()),
                incoming_security: "ssl_tls".to_string(),
                smtp_username: Some("legacy@example.com".to_string()),
                smtp_security: "ssl_tls".to_string(),
                smtp_auth_mode: "password".to_string(),
                leave_on_server: true,
                oauth_config_json: None,
            })
            .unwrap();
        let inbox = sqlite_db
            .ensure_account_folder("acc_leg", "inbox", "Inbox", "INBOX")
            .unwrap();
        sqlite_db
            .save_messages_batch(&[MessageRecord {
                id: "leg_msg".to_string(),
                account_id: "acc_leg".to_string(),
                folder_id: inbox,
                server_uid: 1,
                server_uidl: None,
                sender_name: "Sender".to_string(),
                sender_address: "s@example.com".to_string(),
                to_recipients: vec!["legacy@example.com".to_string()],
                cc_recipients: vec![],
                bcc_recipients: vec![],
                subject: "Migrated Mail".to_string(),
                snippet: "Legacy body".to_string(),
                body_text: "Legacy body".to_string(),
                body_html: None,
                timestamp: 1000,
                is_read: false,
                is_starred: true,
                is_important: false,
                is_draft: false,
                has_attachments: false,
                size_bytes: 11,
                attachments: vec![],
                tag_ids: vec![],
            }])
            .unwrap();

        let report = migrate_sqlite_to_cst(&sqlite_db, &cst_path, &key, "mig-key").unwrap();
        assert!(report.verified);
        assert!(report.source_preserved);
        assert!(report.rollback_available);
        assert_eq!(report.messages_migrated, 1);
        // Source SQLite and pre-migration backup remain safely intact
        assert!(db_path.is_file());
        assert!(Path::new(&report.backup_sqlite_path).is_file());

        // Trigger a second write so .cst.bak exists, then simulate interrupted swap crash
        let mut updated_payload = create_empty_cst_payload();
        updated_payload
            .settings
            .insert("crash_test".to_string(), "ok".to_string());
        write_cst_file(&cst_path, &updated_payload, 0, &key, "mig-key").unwrap();
        let bak_path = cst_path.with_extension("cst.bak");
        assert!(bak_path.is_file());
        let stale_tmp = data_dir.join(".celestial_mail.cst.tmp-interrupted");
        fs::write(&stale_tmp, b"partial-write").unwrap();
        fs::remove_file(&cst_path).unwrap();

        let recovered = recover_interrupted_cst_writes(&cst_path, &key).unwrap();
        assert!(recovered);
        assert!(!stale_tmp.exists());
        assert!(cst_path.is_file());
        let (_hdr, restored) = read_cst_file(&cst_path, &key).unwrap();
        assert_eq!(restored.messages.len(), 1);
        assert_eq!(restored.messages[0].message.subject, "Migrated Mail");

        drop(sqlite_db);
        let _ = fs::remove_dir_all(&dir);
    }
}
