//! Comprehensive end-to-end integration tests for the hardened serverless OTA update engine.
//! Generates ephemeral Ed25519 keys via `scripts/ota/sign_manifest.mjs` (never commits private keys)
//! and validates:
//! - Node.js -> Rust `ed25519-dalek` strict canonical Ed25519 verification + key rotation + revocation
//! - Strict `semver`, schema, expiry, channel, min supported version, engine compatibility,
//!   filename safety, package target matrix, duplicate assets, URL rules
//! - `reqwest` HTTP handling: chunked, redirects, HTTPS downgrade refusal, invalid Content-Range,
//!   ETag mismatch safe restart, oversized rejection, mid-stream interrupt + verified Range resume, cancel
//! - Persistence: corrupt `state.json` quarantine, concurrent operation guard, non-destructive staging,
//!   path traversal rejection, post-restart `installed` / `install_failed` reconciliation
//! - Installer: OS/package validation, Windows updater script TOCTOU hash check & status JSON,
//!   Linux AppImage verified backup + checksum sidecar + atomic rollback, POSIX single-quote escaping

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use uuid::Uuid;

use celestial_mail_engine::updates::crypto::sha256_file_hex;
use celestial_mail_engine::updates::http::{download_file_resumable, parse_content_range};
use celestial_mail_engine::updates::installer::{
    build_windows_updater_script, linux_package_install_command, replace_appimage_with_rollback,
    rollback_appimage, validate_install_compatibility, write_install_status, InstallStatusRecord,
};
use celestial_mail_engine::updates::manager::{
    AnchorTrustStore, KeyringAnchorTrustStore, PersistedUpdateState, RecoveryAuthorization,
    UpdateManager, UpdateManagerConfig, VAULT_CORRUPTED_PREFIX,
};
use celestial_mail_engine::updates::manifest::{
    parse_ed25519_pubkey_hex, parse_semver_strict, validate_safe_filename, validate_update_url,
    verify_and_decode_manifest_ctx, ManifestValidationContext, UpdateChannel,
};

fn temp_dir(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("celestial-ota-{name}-{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

fn signer_script() -> PathBuf {
    repo_root()
        .join("scripts")
        .join("ota")
        .join("sign_manifest.mjs")
}

struct EphemeralKeypair {
    priv_pem_path: PathBuf,
    pub_key: [u8; 32],
}

fn generate_ephemeral_keypair(dir: &Path, sub: &str) -> EphemeralKeypair {
    let key_dir = dir.join(sub);
    let status = Command::new("node")
        .arg(signer_script())
        .arg("keygen")
        .arg("--out-dir")
        .arg(&key_dir)
        .status()
        .expect("node must be available to run sign_manifest.mjs");
    assert!(status.success(), "sign_manifest.mjs keygen failed");

    let pub_hex = std::fs::read_to_string(key_dir.join("ota_ed25519_public.hex")).unwrap();
    let pub_key = parse_ed25519_pubkey_hex(&pub_hex).expect("valid 32-byte ed25519 pubkey hex");
    EphemeralKeypair {
        priv_pem_path: key_dir.join("ota_ed25519_private.pem"),
        pub_key,
    }
}

#[allow(clippy::too_many_arguments)]
fn sign_manifest(
    priv_pem_path: &Path,
    channel: &str,
    version: &str,
    build: u64,
    sequence: u64,
    key_id: &str,
    base_url: &str,
    assets_dir: &Path,
    out_file: &Path,
    now_ms: i64,
    expires_days: i64,
    min_version: Option<&str>,
) -> Vec<u8> {
    let mut cmd = Command::new("node");
    cmd.arg(signer_script())
        .arg("sign")
        .arg("--channel")
        .arg(channel)
        .arg("--version")
        .arg(version)
        .arg("--build")
        .arg(build.to_string())
        .arg("--engine-version")
        .arg("0.1.0")
        .arg("--sequence")
        .arg(sequence.to_string())
        .arg("--key-id")
        .arg(key_id)
        .arg("--base-url")
        .arg(base_url)
        .arg("--assets-dir")
        .arg(assets_dir)
        .arg("--out")
        .arg(out_file)
        .arg("--now-ms")
        .arg(now_ms.to_string())
        .arg("--expires-days")
        .arg(expires_days.to_string())
        .arg("--private-key-file")
        .arg(priv_pem_path);
    if base_url.starts_with("http://127.0.0.1:") {
        cmd.arg("--allow-insecure-loopback");
    }
    if let Some(mv) = min_version {
        cmd.arg("--min-version").arg(mv);
    }
    let status = cmd.status().expect("node sign failed to spawn");
    assert!(status.success(), "sign_manifest.mjs sign failed");
    std::fs::read(out_file).unwrap()
}

/// Re-signs an arbitrary manifest JSON using Node's `crypto` so tests can verify negative cases
/// against genuinely signed envelopes (ensuring validation checks catch bad payloads even when signed!).
fn resign_raw_manifest(
    priv_pem_path: &Path,
    key_id: &str,
    manifest_json: &serde_json::Value,
) -> Vec<u8> {
    let payload_str = serde_json::to_string(manifest_json).unwrap();
    let payload_b64 = BASE64.encode(payload_str.as_bytes());
    let script = r#"
import crypto from 'node:crypto';
import fs from 'node:fs';
const [privPath, keyId, b64] = process.argv.slice(1);
const key = crypto.createPrivateKey(fs.readFileSync(privPath, 'utf8'));
const raw = Buffer.from(b64, 'base64');
const sig = crypto.sign(null, raw, key).toString('hex');
process.stdout.write(JSON.stringify({
  format: 'celestial-ota-v1',
  key_id: keyId,
  manifest_canonical_b64: b64,
  signature_hex: sig,
}));
"#;
    let out = Command::new("node")
        .arg("--input-type=module")
        .arg("-e")
        .arg(script)
        .arg(priv_pem_path)
        .arg(key_id)
        .arg(&payload_b64)
        .output()
        .expect("node resign failed");
    assert!(
        out.status.success(),
        "resign failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}

struct MockOtaServer {
    base_url: String,
    drop_first_asset_midstream: Arc<AtomicBool>,
    range_requests: Arc<AtomicUsize>,
    _handle: tokio::task::JoinHandle<()>,
}

async fn start_mock_server(
    routes: Arc<tokio::sync::RwLock<HashMap<String, Vec<u8>>>>,
    drop_first_asset: bool,
    etag: &'static str,
    bad_range_etag: bool,
) -> MockOtaServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let drop_flag = Arc::new(AtomicBool::new(drop_first_asset));
    let range_count = Arc::new(AtomicUsize::new(0));

    let drop_c = drop_flag.clone();
    let range_c = range_count.clone();
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let routes_c = routes.clone();
            let drop_inner = drop_c.clone();
            let range_inner = range_c.clone();
            tokio::spawn(async move {
                let mut req_buf = vec![0u8; 4096];
                let n = match sock.read(&mut req_buf).await {
                    Ok(n) if n > 0 => n,
                    _ => return,
                };
                let req = String::from_utf8_lossy(&req_buf[..n]);
                let mut lines = req.lines();
                let first = lines.next().unwrap_or("");
                let path = first.split_whitespace().nth(1).unwrap_or("/");
                let mut range_start: Option<usize> = None;
                for line in lines {
                    if let Some((k, v)) = line.split_once(':') {
                        if k.trim().eq_ignore_ascii_case("range") {
                            if let Some(rest) = v.trim().strip_prefix("bytes=") {
                                if let Some(s) = rest.split('-').next() {
                                    range_start = s.parse::<usize>().ok();
                                }
                            }
                        }
                    }
                }

                if path == "/redirect-to-http" {
                    let _ = sock
                        .write_all(
                            b"HTTP/1.1 302 Found\r\nLocation: http://example.com/evil.exe\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        )
                        .await;
                    return;
                }
                if path == "/chunked-manifest.json" {
                    let body = routes_c
                        .read()
                        .await
                        .get("/updates/stable.json")
                        .cloned()
                        .unwrap_or_default();
                    let mid = body.len() / 2;
                    let hdr = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n";
                    let _ = sock.write_all(hdr.as_bytes()).await;
                    let c1 = format!("{:x}\r\n", mid);
                    let _ = sock.write_all(c1.as_bytes()).await;
                    let _ = sock.write_all(&body[..mid]).await;
                    let _ = sock.write_all(b"\r\n").await;
                    let c2 = format!("{:x}\r\n", body.len() - mid);
                    let _ = sock.write_all(c2.as_bytes()).await;
                    let _ = sock.write_all(&body[mid..]).await;
                    let _ = sock.write_all(b"\r\n0\r\n\r\n").await;
                    return;
                }

                let body_opt = routes_c.read().await.get(path).cloned();
                let Some(body) = body_opt else {
                    let _ = sock
                        .write_all(
                            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        )
                        .await;
                    return;
                };

                let is_asset = path.ends_with(".exe") || path.ends_with(".AppImage");
                if let Some(start) = range_start {
                    range_inner.fetch_add(1, Ordering::SeqCst);
                    let start = start.min(body.len());
                    let slice = &body[start..];
                    let reply_etag = if bad_range_etag {
                        "\"different-v211\""
                    } else {
                        etag
                    };
                    let hdr = format!(
                        "HTTP/1.1 206 Partial Content\r\nETag: {reply_etag}\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {start}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len().saturating_sub(1),
                        body.len(),
                        slice.len()
                    );
                    let _ = sock.write_all(hdr.as_bytes()).await;
                    let _ = sock.write_all(slice).await;
                    return;
                }

                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nETag: {etag}\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(hdr.as_bytes()).await;
                if is_asset && drop_inner.swap(false, Ordering::SeqCst) {
                    let half = body.len() / 2;
                    let _ = sock.write_all(&body[..half]).await;
                    let _ = sock.flush().await;
                    drop(sock);
                    return;
                }
                let _ = sock.write_all(&body).await;
            });
        }
    });

    MockOtaServer {
        base_url: format!("http://{addr}"),
        drop_first_asset_midstream: drop_flag,
        range_requests: range_count,
        _handle: handle,
    }
}

#[derive(Default)]
struct InMemoryAnchorTrustStore {
    keys: Mutex<HashMap<String, [u8; 32]>>,
    floors: Mutex<HashMap<String, String>>,
}

impl AnchorTrustStore for InMemoryAnchorTrustStore {
    fn mode_label(&self) -> &'static str {
        "os_vault_hmac"
    }
    fn load_key(&self, namespace: &str) -> Result<Option<[u8; 32]>, String> {
        Ok(self.keys.lock().unwrap().get(namespace).copied())
    }
    fn store_key(&self, namespace: &str, key: &[u8; 32]) -> Result<(), String> {
        self.keys
            .lock()
            .unwrap()
            .insert(namespace.to_string(), *key);
        Ok(())
    }
    fn load_floor(&self, namespace: &str) -> Result<Option<String>, String> {
        Ok(self.floors.lock().unwrap().get(namespace).cloned())
    }
    fn store_floor(&self, namespace: &str, floor_json: &str) -> Result<(), String> {
        self.floors
            .lock()
            .unwrap()
            .insert(namespace.to_string(), floor_json.to_string());
        Ok(())
    }
}

struct FailingAnchorTrustStore;

impl AnchorTrustStore for FailingAnchorTrustStore {
    fn mode_label(&self) -> &'static str {
        "unauthenticated_local"
    }
    fn load_key(&self, _namespace: &str) -> Result<Option<[u8; 32]>, String> {
        Err("simulated unavailable OS keyring".to_string())
    }
    fn store_key(&self, _namespace: &str, _key: &[u8; 32]) -> Result<(), String> {
        Err("simulated unavailable OS keyring".to_string())
    }
    fn load_floor(&self, _namespace: &str) -> Result<Option<String>, String> {
        Err("simulated unavailable OS keyring".to_string())
    }
    fn store_floor(&self, _namespace: &str, _floor_json: &str) -> Result<(), String> {
        Err("simulated unavailable OS keyring".to_string())
    }
}

fn make_manager_with_store(
    storage_dir: &Path,
    base_url: &str,
    trusted_keys: Vec<(String, [u8; 32])>,
    revoked_key_ids: Vec<String>,
    installed_version: &str,
    installed_build: u64,
    trust_store: Arc<dyn AnchorTrustStore>,
) -> UpdateManager {
    let config = UpdateManagerConfig {
        manifest_base_url: format!("{base_url}/updates"),
        trusted_public_keys: trusted_keys,
        revoked_key_ids,
        installed_version: installed_version.to_string(),
        installed_build,
        installed_engine_version: "0.1.0".to_string(),
        target_os: "windows".to_string(),
        target_arch: "x64".to_string(),
        running_as_appimage: false,
        allow_insecure_loopback: true,
        require_asset_signature: false,
        require_authenticated_trust_store: false,
    };
    UpdateManager::with_config_and_trust_store(storage_dir, config, trust_store)
}

fn make_manager(
    storage_dir: &Path,
    base_url: &str,
    trusted_keys: Vec<(String, [u8; 32])>,
    revoked_key_ids: Vec<String>,
    installed_version: &str,
    installed_build: u64,
) -> UpdateManager {
    make_manager_with_store(
        storage_dir,
        base_url,
        trusted_keys,
        revoked_key_ids,
        installed_version,
        installed_build,
        Arc::new(FailingAnchorTrustStore),
    )
}

#[tokio::test]
async fn ota_signed_manifest_resume_download_and_verify() {
    let work = temp_dir("resume");
    let kp = generate_ephemeral_keypair(&work, "keys");
    let assets_dir = work.join("assets");
    std::fs::create_dir_all(&assets_dir).unwrap();

    let asset_name = "CelestialMail-Setup-2.1.0.exe";
    let asset_bytes: Vec<u8> = (0..163_840).map(|i| ((i * 31 + 17) % 251) as u8).collect();
    std::fs::write(assets_dir.join(asset_name), &asset_bytes).unwrap();

    let routes = Arc::new(tokio::sync::RwLock::new(HashMap::new()));
    let server = start_mock_server(routes.clone(), true, "\"v210\"", false).await;
    let now_ms = chrono::Utc::now().timestamp_millis();
    let manifest_bytes = sign_manifest(
        &kp.priv_pem_path,
        "stable",
        "2.1.0",
        2,
        10,
        "primary",
        &format!("{}/releases", server.base_url),
        &assets_dir,
        &work.join("stable.json"),
        now_ms,
        30,
        None,
    );

    {
        let mut r = routes.write().await;
        r.insert("/updates/stable.json".to_string(), manifest_bytes);
        r.insert(format!("/releases/{asset_name}"), asset_bytes.clone());
    }

    let mgr = make_manager(
        &work.join("storage"),
        &server.base_url,
        vec![("primary".to_string(), kp.pub_key)],
        vec![],
        "2.0.0",
        1,
    );

    let snap = mgr
        .check_for_updates()
        .await
        .expect("valid signed manifest");
    assert_eq!(snap.phase, "available");
    assert_eq!(snap.available_version.as_deref(), Some("2.1.0"));

    // First attempt drops halfway through, but strong ETag MUST already be persisted so retry resumes via Range!
    assert!(mgr.download_and_verify().await.is_err());
    assert!(!server.drop_first_asset_midstream.load(Ordering::SeqCst));

    // Retry via manager MUST issue an HTTP Range request and succeed cleanly.
    let done = mgr
        .download_and_verify()
        .await
        .expect("manager retry download resumes via Range and succeeds");
    assert_eq!(done.phase, "ready_to_install");
    assert!(done.staged_ready);
    assert!(
        server.range_requests.load(Ordering::SeqCst) >= 1,
        "expected manager retry after interrupted first download to issue HTTP Range resume"
    );

    let staged = work
        .join("storage")
        .join("Updates")
        .join("staged")
        .join(asset_name);
    assert!(staged.is_file());
    assert_eq!(std::fs::read(&staged).unwrap(), asset_bytes);

    // Test ETag mismatch on 206 discards partial and restarts cleanly from byte 0 (never mixes bytes!).
    let mismatch_server = start_mock_server(routes.clone(), false, "\"v210\"", true).await;
    let mismatch_part = work.join("mismatch.part");
    let mut poisoned = vec![0xAAu8; 40_960];
    poisoned.truncate(40_960);
    std::fs::write(&mismatch_part, &poisoned).unwrap();
    let res = download_file_resumable(
        &format!("{}/releases/{asset_name}", mismatch_server.base_url),
        &mismatch_part,
        asset_bytes.len() as u64,
        Some("\"v210\""),
        true,
        true,
        None,
        |_, _| {},
    )
    .await
    .expect("mismatched 206 ETag must restart fresh from byte 0");
    assert!(!res.resumed);
    assert_eq!(std::fs::read(&mismatch_part).unwrap(), asset_bytes);

    let _ = std::fs::remove_dir_all(&work);
}

#[tokio::test]
async fn ota_rejects_tampered_package_and_deletes_file() {
    let work = temp_dir("tamper-pkg");
    let kp = generate_ephemeral_keypair(&work, "keys");
    let assets_dir = work.join("assets");
    std::fs::create_dir_all(&assets_dir).unwrap();
    let asset_name = "CelestialMail-Setup-2.2.0.exe";
    let good_bytes = vec![0x42u8; 64 * 1024];
    std::fs::write(assets_dir.join(asset_name), &good_bytes).unwrap();

    let routes = Arc::new(tokio::sync::RwLock::new(HashMap::new()));
    let server = start_mock_server(routes.clone(), false, "\"v220\"", false).await;
    let now_ms = chrono::Utc::now().timestamp_millis();
    let manifest_bytes = sign_manifest(
        &kp.priv_pem_path,
        "stable",
        "2.2.0",
        3,
        11,
        "primary",
        &format!("{}/releases", server.base_url),
        &assets_dir,
        &work.join("stable.json"),
        now_ms,
        30,
        None,
    );

    let mut tampered = good_bytes.clone();
    tampered[123] ^= 0xFF;

    {
        let mut r = routes.write().await;
        r.insert("/updates/stable.json".to_string(), manifest_bytes);
        r.insert(format!("/releases/{asset_name}"), tampered);
    }

    let mgr = make_manager(
        &work.join("storage"),
        &server.base_url,
        vec![("primary".to_string(), kp.pub_key)],
        vec![],
        "2.0.0",
        1,
    );
    mgr.check_for_updates().await.unwrap();
    let err = mgr.download_and_verify().await.unwrap_err();
    assert!(err.contains("SHA-256"), "unexpected error: {err}");

    let part_path = work
        .join("storage")
        .join("Updates")
        .join("downloads")
        .join(format!("{asset_name}.part"));
    let staged_path = work
        .join("storage")
        .join("Updates")
        .join("staged")
        .join(asset_name);
    assert!(!part_path.exists());
    assert!(!staged_path.exists());

    let _ = std::fs::remove_dir_all(&work);
}

#[tokio::test]
async fn ota_rejects_forged_sig_rotation_revocation_downgrade_replay_expiry_and_bad_manifests() {
    let work = temp_dir("security");
    let kp1 = generate_ephemeral_keypair(&work, "keys1");
    let kp2 = generate_ephemeral_keypair(&work, "keys2");
    let assets_dir = work.join("assets");
    std::fs::create_dir_all(&assets_dir).unwrap();
    let asset_name = "CelestialMail-Setup-2.1.0.exe";
    std::fs::write(assets_dir.join(asset_name), b"installer-bytes").unwrap();

    let routes = Arc::new(tokio::sync::RwLock::new(HashMap::new()));
    let server = start_mock_server(routes.clone(), false, "\"v210\"", false).await;
    let now_ms = chrono::Utc::now().timestamp_millis();

    let valid_manifest = sign_manifest(
        &kp1.priv_pem_path,
        "stable",
        "2.1.0",
        2,
        20,
        "primary",
        &format!("{}/releases", server.base_url),
        &assets_dir,
        &work.join("valid.json"),
        now_ms,
        30,
        None,
    );

    // 1. Missing trusted key refuses any manifest.
    routes
        .write()
        .await
        .insert("/updates/stable.json".to_string(), valid_manifest.clone());
    let no_key_mgr = make_manager(
        &work.join("s0"),
        &server.base_url,
        vec![],
        vec![],
        "2.0.0",
        1,
    );
    assert!(no_key_mgr.check_for_updates().await.is_err());

    // 2. Key rotation: manifest signed by `secondary` succeeds when both keys are trusted; fails if revoked.
    let rotated_manifest = sign_manifest(
        &kp2.priv_pem_path,
        "stable",
        "2.1.0",
        2,
        21,
        "secondary",
        &format!("{}/releases", server.base_url),
        &assets_dir,
        &work.join("rotated.json"),
        now_ms,
        30,
        None,
    );
    routes
        .write()
        .await
        .insert("/updates/stable.json".to_string(), rotated_manifest.clone());
    let rot_mgr = make_manager(
        &work.join("s_rot"),
        &server.base_url,
        vec![
            ("primary".to_string(), kp1.pub_key),
            ("secondary".to_string(), kp2.pub_key),
        ],
        vec![],
        "2.0.0",
        1,
    );
    assert_eq!(
        rot_mgr.check_for_updates().await.unwrap().phase,
        "available"
    );

    let rev_mgr = make_manager(
        &work.join("s_rev"),
        &server.base_url,
        vec![
            ("primary".to_string(), kp1.pub_key),
            ("secondary".to_string(), kp2.pub_key),
        ],
        vec!["secondary".to_string()],
        "2.0.0",
        1,
    );
    assert!(rev_mgr
        .check_for_updates()
        .await
        .unwrap_err()
        .contains("revoked"));

    // 3. Duplicate asset, unknown package kind, minimum supported version, and engine downgrade rejected!
    let base_sha = sha256_file_hex(&assets_dir.join(asset_name)).unwrap().0;
    let dup_asset = serde_json::json!({
        "schema_version": 1,
        "channel": "stable",
        "sequence": 30,
        "version": "2.1.0",
        "build_number": 2,
        "rust_engine_version": "0.2.0",
        "released_at_ms": now_ms,
        "expires_at_ms": now_ms + 86_400_000,
        "assets": [
            {
                "os": "windows", "arch": "x64", "package_kind": "inno_installer",
                "file_name": asset_name, "url": "https://example.com/a.exe",
                "size_bytes": 15, "sha256": base_sha
            },
            {
                "os": "windows", "arch": "x64", "package_kind": "inno_installer",
                "file_name": "CelestialMail-Setup-2.1.0-alt.exe", "url": "https://example.com/b.exe",
                "size_bytes": 15, "sha256": base_sha
            }
        ]
    });
    let dup_env = resign_raw_manifest(&kp1.priv_pem_path, "primary", &dup_asset);
    let keys = vec![("primary".to_string(), kp1.pub_key)];
    let mk_ctx = |installed_ver: &'static str| ManifestValidationContext {
        expected_channel: UpdateChannel::Stable,
        trusted_keys: &keys,
        revoked_key_ids: &[],
        installed_version: installed_ver,
        installed_build: 1,
        installed_engine_version: "0.2.0",
        last_seen_sequence: 0,
        last_seen_version: None,
        last_seen_build: None,
        now_ms,
        allow_insecure_loopback: true,
        require_asset_signature: false,
    };
    assert!(verify_and_decode_manifest_ctx(&dup_env, &mk_ctx("2.0.0"))
        .unwrap_err()
        .contains("Duplicate"));

    let bad_kind = serde_json::json!({
        "schema_version": 1, "channel": "stable", "sequence": 30,
        "version": "2.1.0", "build_number": 2, "rust_engine_version": "0.2.0",
        "released_at_ms": now_ms, "expires_at_ms": now_ms + 86_400_000,
        "assets": [{
            "os": "linux", "arch": "x64", "package_kind": "shell_script",
            "file_name": "install.sh", "url": "https://example.com/install.sh",
            "size_bytes": 15, "sha256": base_sha
        }]
    });
    let bad_kind_env = resign_raw_manifest(&kp1.priv_pem_path, "primary", &bad_kind);
    assert!(
        verify_and_decode_manifest_ctx(&bad_kind_env, &mk_ctx("2.0.0"))
            .unwrap_err()
            .contains("Unsupported or mismatched package kind")
    );

    let engine_down = serde_json::json!({
        "schema_version": 1, "channel": "stable", "sequence": 30,
        "version": "2.1.0", "build_number": 2, "rust_engine_version": "0.1.0",
        "released_at_ms": now_ms, "expires_at_ms": now_ms + 86_400_000,
        "assets": [{
            "os": "windows", "arch": "x64", "package_kind": "inno_installer",
            "file_name": asset_name, "url": "https://example.com/a.exe",
            "size_bytes": 15, "sha256": base_sha
        }]
    });
    let engine_down_env = resign_raw_manifest(&kp1.priv_pem_path, "primary", &engine_down);
    assert!(
        verify_and_decode_manifest_ctx(&engine_down_env, &mk_ctx("2.0.0"))
            .unwrap_err()
            .contains("engine downgrade")
    );

    let min_ver_env = sign_manifest(
        &kp1.priv_pem_path,
        "stable",
        "3.0.0",
        10,
        35,
        "primary",
        &format!("{}/releases", server.base_url),
        &assets_dir,
        &work.join("minver.json"),
        now_ms,
        30,
        Some("2.5.0"),
    );
    let mut ctx_old = mk_ctx("2.0.0");
    ctx_old.installed_engine_version = "0.1.0";
    assert!(verify_and_decode_manifest_ctx(&min_ver_env, &ctx_old)
        .unwrap_err()
        .contains("minimum supported version"));

    // 4. SemVer precedence check (`2.1.0-alpha.10 > 2.1.0-alpha.2`!), filename & URL checks.
    assert!(
        parse_semver_strict("2.1.0-alpha.10").unwrap()
            > parse_semver_strict("2.1.0-alpha.2").unwrap()
    );
    assert!(parse_semver_strict("1.2").is_err());
    assert!(validate_safe_filename("../evil.exe").is_err());
    assert!(validate_safe_filename("CON.exe").is_err());
    assert!(validate_safe_filename("CelestialMail-Setup-2.1.0.exe").is_ok());
    assert!(validate_update_url("https://user:pass@example.com/a.exe", false).is_err());
    assert!(validate_update_url("https://example.com/a.exe#frag", false).is_err());
    assert!(validate_update_url("http://localhost.evil.com/a.exe", true).is_err());
    assert!(validate_update_url("http://127.0.0.1:8080/a.exe", false).is_err());
    assert!(validate_update_url("http://127.0.0.1:8080/a.exe", true).is_ok());

    // 5. Invalid Content-Range parser checks.
    assert!(parse_content_range("bytes 10-19/20").is_ok());
    assert!(parse_content_range("bytes 20-10/30").is_err());
    assert!(parse_content_range("bytes 0-20/20").is_err());
    assert!(parse_content_range("bytes */20").is_err());
    assert!(parse_content_range("items 0-5/10").is_err());

    // 6. Channel validation rejects unknown channel names strictly.
    assert!(UpdateChannel::parse_strict("nightly-bogus").is_err());
    assert_eq!(
        UpdateChannel::parse_strict("developer").unwrap(),
        UpdateChannel::Dev
    );

    // 7. Chunked manifest response & blocked redirect to non-HTTPS URL.
    routes
        .write()
        .await
        .insert("/updates/stable.json".to_string(), valid_manifest.clone());
    let chunked = celestial_mail_engine::updates::http::fetch_manifest_bytes(
        &format!("{}/chunked-manifest.json", server.base_url),
        true,
    )
    .await
    .expect("chunked transfer manifest should succeed");
    assert_eq!(chunked, valid_manifest);
    let redir_err = celestial_mail_engine::updates::http::fetch_manifest_bytes(
        &format!("{}/redirect-to-http", server.base_url),
        true,
    )
    .await
    .unwrap_err();
    assert!(
        redir_err.to_ascii_lowercase().contains("insecure")
            || redir_err.to_ascii_lowercase().contains("redirect"),
        "unexpected redirect error: {redir_err}"
    );

    // 8. Cross-channel, expired, downgrade, replay sequence checks.
    let mgr = make_manager(
        &work.join("s1"),
        &server.base_url,
        vec![("primary".to_string(), kp1.pub_key)],
        vec![],
        "2.0.0",
        1,
    );
    assert_eq!(mgr.check_for_updates().await.unwrap().phase, "available");

    let replay_manifest = sign_manifest(
        &kp1.priv_pem_path,
        "stable",
        "2.1.0",
        2,
        19,
        "primary",
        &format!("{}/releases", server.base_url),
        &assets_dir,
        &work.join("replay.json"),
        now_ms,
        30,
        None,
    );
    routes
        .write()
        .await
        .insert("/updates/stable.json".to_string(), replay_manifest);
    assert!(mgr
        .check_for_updates()
        .await
        .unwrap_err()
        .contains("replay"));

    let _ = std::fs::remove_dir_all(&work);
}

#[test]
fn persistence_quarantines_corrupt_state_and_reconciles_post_restart() {
    let work = temp_dir("persistence");
    let storage = work.join("storage");
    let updates_dir = storage.join("Updates");
    std::fs::create_dir_all(&updates_dir).unwrap();

    // 1. Corrupt state.json is quarantined, NEVER deleted, stays locked across restarts,
    //    and blocks check/download/install/channel-switch until explicit authorized recovery!
    let kp = generate_ephemeral_keypair(&work, "recovery_keys");
    let assets_dir = work.join("recovery_assets");
    std::fs::create_dir_all(&assets_dir).unwrap();
    let asset_name = "CelestialMail-Setup-2.2.0.exe";
    std::fs::write(assets_dir.join(asset_name), b"recovery-installer-bytes").unwrap();
    let now_ms = chrono::Utc::now().timestamp_millis();

    std::fs::write(updates_dir.join("state.json"), "{not-valid-json").unwrap();
    let mgr = make_manager(
        &storage,
        "https://example.com",
        vec![("primary".to_string(), kp.pub_key)],
        vec![],
        "2.0.0",
        1,
    );
    let st = mgr.status();
    assert!(st.state_corrupted);
    assert!(st.recovery_required);
    assert_eq!(st.phase, "error");
    let quarantined_names: Vec<String> = std::fs::read_dir(&updates_dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("state.json.corrupt-"))
        .collect();
    assert!(
        !quarantined_names.is_empty(),
        "corrupt state.json must be quarantined"
    );

    // Corruption flag persists across restart!
    let mgr_restarted = make_manager(
        &storage,
        "https://example.com",
        vec![("primary".to_string(), kp.pub_key)],
        vec![],
        "2.0.0",
        1,
    );
    assert!(mgr_restarted.status().state_corrupted);
    assert!(mgr_restarted.status().recovery_required);
    assert!(mgr_restarted.set_channel(UpdateChannel::Beta).is_err());
    assert!(mgr_restarted.set_auto_check(true).is_err());
    assert!(mgr_restarted.defer_update().is_err());
    assert!(mgr_restarted.install_staged_update(false).is_err());

    // Write a valid replay anchor floor (seq=20) to simulate surviving history.
    std::fs::write(
        updates_dir.join(".replay_anchor.json"),
        serde_json::json!({
            "last_sequence_by_channel": { "stable": 20 },
            "last_version_by_channel": { "stable": "2.1.0" },
            "last_build_by_channel": { "stable": 2 },
            "updated_at_ms": now_ms
        })
        .to_string(),
    )
    .unwrap();
    let mgr_anchored = make_manager(
        &storage,
        "https://example.com",
        vec![("primary".to_string(), kp.pub_key)],
        vec![],
        "2.0.0",
        1,
    );

    // Unacknowledged, empty-reason, below-floor, and downgrade recoveries MUST all be rejected!
    let old_seq_env = sign_manifest(
        &kp.priv_pem_path,
        "stable",
        "2.2.0",
        3,
        19,
        "primary",
        "https://example.com/releases",
        &assets_dir,
        &work.join("old_seq.json"),
        now_ms,
        30,
        None,
    );
    let downgrade_env = sign_manifest(
        &kp.priv_pem_path,
        "stable",
        "1.9.0",
        1,
        25,
        "primary",
        "https://example.com/releases",
        &assets_dir,
        &work.join("down_rec.json"),
        now_ms,
        30,
        None,
    );
    let valid_env = sign_manifest(
        &kp.priv_pem_path,
        "stable",
        "2.2.0",
        3,
        25,
        "primary",
        "https://example.com/releases",
        &assets_dir,
        &work.join("valid_rec.json"),
        now_ms,
        30,
        None,
    );
    assert!(mgr_anchored
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: false,
            authorization_id: Some("legacy-test-1".to_string()),
            reason: "ack missing".to_string(),
            signed_manifest_b64: Some(BASE64.encode(&valid_env)),
            ..Default::default()
        })
        .is_err());
    assert!(mgr_anchored
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("legacy-test-2".to_string()),
            reason: "   ".to_string(),
            signed_manifest_b64: Some(BASE64.encode(&valid_env)),
            ..Default::default()
        })
        .is_err());
    assert!(mgr_anchored
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("legacy-test-3".to_string()),
            reason: "try older sequence".to_string(),
            signed_manifest_b64: Some(BASE64.encode(&old_seq_env)),
            ..Default::default()
        })
        .is_err());
    assert!(mgr_anchored
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("legacy-test-4".to_string()),
            reason: "try downgrade".to_string(),
            signed_manifest_b64: Some(BASE64.encode(&downgrade_env)),
            ..Default::default()
        })
        .is_err());
    let mut low_floor = HashMap::new();
    low_floor.insert("stable".to_string(), 10u64);
    assert!(mgr_anchored
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("legacy-test-5".to_string()),
            reason: "try lower floor".to_string(),
            minimum_sequence_by_channel: low_floor,
            ..Default::default()
        })
        .is_err());

    // Valid explicit recovery succeeds, preserves quarantined file, and keeps state clean across restart.
    let recovered = mgr_anchored
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("legacy-test-ok".to_string()),
            reason: "Maintainer verified seq=25 signed manifest".to_string(),
            signed_manifest_b64: Some(BASE64.encode(&valid_env)),
            ..Default::default()
        })
        .expect("valid explicit recovery should succeed");
    assert!(!recovered.state_corrupted);
    assert!(!recovered.recovery_required);
    assert_eq!(
        recovered.last_recovery_mode.as_deref(),
        Some("signed_manifest")
    );
    assert!(
        updates_dir.join(&quarantined_names[0]).is_file(),
        "quarantined state file must NOT be deleted by recovery"
    );

    // 1b. Missing state.json AFTER initialization (.initialized sentinel exists) MUST fail closed!
    std::fs::remove_file(updates_dir.join("state.json")).unwrap();
    let missing_mgr = make_manager(
        &storage,
        "https://example.com",
        vec![("primary".to_string(), kp.pub_key)],
        vec![],
        "2.0.0",
        1,
    );
    assert!(missing_mgr.status().state_corrupted);
    assert!(missing_mgr.status().recovery_required);

    // 1c. Startup reconciliation persistence failure: make state.json read-only so rename fails!
    let s_ro = work.join("s_readonly");
    let u_ro = s_ro.join("Updates");
    std::fs::create_dir_all(u_ro.join("staged")).unwrap();
    let ro_state_path = u_ro.join("state.json");
    let ro_pending = PersistedUpdateState {
        pending_install_version: Some("2.1.0".to_string()),
        pending_install_build: Some(2),
        ..Default::default()
    };
    std::fs::write(&ro_state_path, serde_json::to_string(&ro_pending).unwrap()).unwrap();
    write_install_status(
        &u_ro,
        &InstallStatusRecord {
            state: "installer_succeeded".to_string(),
            target_version: "2.1.0".to_string(),
            target_build: 2,
            exit_code: Some(0),
            error: None,
            restart_error: None,
            timestamp_ms: now_ms,
        },
    )
    .unwrap();
    let mut ro_perms = std::fs::metadata(&ro_state_path).unwrap().permissions();
    ro_perms.set_readonly(true);
    std::fs::set_permissions(&ro_state_path, ro_perms).unwrap();

    let ro_cfg = UpdateManagerConfig {
        manifest_base_url: "https://example.com/updates".to_string(),
        trusted_public_keys: vec![],
        revoked_key_ids: vec![],
        installed_version: "2.1.0".to_string(),
        installed_build: 2,
        installed_engine_version: "0.1.0".to_string(),
        target_os: "windows".to_string(),
        target_arch: "x64".to_string(),
        running_as_appimage: false,
        allow_insecure_loopback: true,
        require_asset_signature: false,
        require_authenticated_trust_store: false,
    };
    #[cfg(windows)]
    {
        let fallible = UpdateManager::try_with_config(&s_ro, ro_cfg.clone());
        assert!(
            fallible.is_err(),
            "try_with_config must fail when state.json is read-only"
        );

        let compat = UpdateManager::with_config(&s_ro, ro_cfg.clone());
        assert_ne!(
            compat.status().phase,
            "installed",
            "must not claim installed when write failed"
        );
        assert!(compat.status().persistence_error.is_some());
        assert!(
            u_ro.join("install_status.json").is_file(),
            "install_status.json must be preserved"
        );
    }

    // Restore write permissions (simulate next restart with writable storage) -> reconciliation succeeds!
    let mut rw_perms = std::fs::metadata(&ro_state_path).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    rw_perms.set_readonly(false);
    std::fs::set_permissions(&ro_state_path, rw_perms).unwrap();
    let recovered_restart = UpdateManager::try_with_config(&s_ro, ro_cfg)
        .expect("restart after restoring permissions succeeds");
    assert_eq!(recovered_restart.status().phase, "installed");
    assert_eq!(
        recovered_restart.status().install_outcome.as_deref(),
        Some("confirmed_installed")
    );

    // 2. Post-restart confirmation: pending_install_version == installed_version => "installed".
    let s2 = work.join("s2");
    let u2 = s2.join("Updates");
    std::fs::create_dir_all(u2.join("staged")).unwrap();
    let p_state = PersistedUpdateState {
        pending_install_version: Some("2.1.0".to_string()),
        pending_install_build: Some(2),
        ..Default::default()
    };
    std::fs::write(
        u2.join("state.json"),
        serde_json::to_string(&p_state).unwrap(),
    )
    .unwrap();
    let confirmed_mgr = make_manager(&s2, "https://example.com", vec![], vec![], "2.1.0", 2);
    assert_eq!(confirmed_mgr.status().phase, "installed");
    assert_eq!(
        confirmed_mgr.status().install_outcome.as_deref(),
        Some("confirmed_installed")
    );

    // 3. Post-restart failure: helper wrote `installer_failed` and version stayed 2.0.0 => "install_failed".
    let s3 = work.join("s3");
    let u3 = s3.join("Updates");
    std::fs::create_dir_all(u3.join("staged")).unwrap();
    std::fs::write(
        u3.join("state.json"),
        serde_json::to_string(&p_state).unwrap(),
    )
    .unwrap();
    write_install_status(
        &u3,
        &InstallStatusRecord {
            state: "installer_failed".to_string(),
            target_version: "2.1.0".to_string(),
            target_build: 2,
            exit_code: Some(1603),
            error: Some("Installer exited with code 1603".to_string()),
            restart_error: None,
            timestamp_ms: chrono::Utc::now().timestamp_millis(),
        },
    )
    .unwrap();
    // Simulate Windows PowerShell 5.1 UTF-8 BOM prefix on install_status.json.
    let status_file = u3.join("install_status.json");
    let raw_status = std::fs::read_to_string(&status_file).unwrap();
    std::fs::write(&status_file, format!("\u{feff}{raw_status}")).unwrap();
    let failed_mgr = make_manager(&s3, "https://example.com", vec![], vec![], "2.0.0", 1);
    assert_eq!(failed_mgr.status().phase, "install_failed");
    assert!(failed_mgr.status().message.contains("1603"));

    // 4. Staged path outside Updates/staged/ is rejected as path traversal.
    let s4 = work.join("s4");
    let u4 = s4.join("Updates");
    std::fs::create_dir_all(u4.join("staged")).unwrap();
    let outside = work.join("outside.exe");
    std::fs::write(&outside, b"evil").unwrap();
    let sha = sha256_file_hex(&outside).unwrap().0;
    let esc_state = PersistedUpdateState {
        staged_version: Some("2.1.0".to_string()),
        staged_path: Some(outside.to_string_lossy().to_string()),
        staged_sha256: Some(sha),
        staged_package_kind: Some("inno_installer".to_string()),
        ..Default::default()
    };
    std::fs::write(
        u4.join("state.json"),
        serde_json::to_string(&esc_state).unwrap(),
    )
    .unwrap();
    let esc_mgr = make_manager(&s4, "https://example.com", vec![], vec![], "2.0.0", 1);
    assert!(!esc_mgr.status().staged_ready);

    let _ = std::fs::remove_dir_all(&work);
}

#[test]
fn installer_compatibility_scripts_and_appimage_verified_rollback() {
    let work = temp_dir("installer");
    assert!(validate_install_compatibility("windows", "inno_installer").is_ok());
    assert!(validate_install_compatibility("windows", "appimage").is_err());
    assert!(validate_install_compatibility("linux", "unknown").is_err());
    assert!(validate_install_compatibility("linux", "deb").is_ok());

    // Safe POSIX shell quoting neutralizes command substitution characters.
    let evil_path = Path::new("/tmp/$(id)'test.deb");
    let cmd = linux_package_install_command(evil_path, "deb").unwrap();
    assert_eq!(cmd, "sudo apt install -y '/tmp/$(id)'\\''test.deb'");
    assert!(linux_package_install_command(evil_path, "sh").is_err());

    // Windows updater script contains handle-bound SHA-256 verification, LinkType guards, and install_status.json.
    let fake_sha = "a".repeat(64);
    let script = build_windows_updater_script(
        1234,
        Path::new(r"C:\Temp\Celestial Mail\Updates\pending_install\pkg-1.exe"),
        &fake_sha,
        Path::new(r"C:\Program Files\Celestial Mail\celestial_mail.exe"),
        Path::new(r"C:\Temp\Celestial Mail\Updates"),
        "2.1.0",
        2,
        true,
    )
    .unwrap();
    assert!(script.contains("$sha256.ComputeHash($pkgLockStream)"));
    assert!(script.contains("[System.IO.FileShare]::Read"));
    assert!(script.contains(".LinkType"));
    assert!(script.contains("Write-InstallStatus 'installer_failed'"));
    assert!(script.contains("\"/LOG="));

    // AppImage replace saves verified backup + sidecar; corrupted backup refuses rollback!
    let current = work.join("CelestialMail.AppImage");
    let new_bin = work.join("new.AppImage");
    std::fs::write(&current, b"old-appimage-v200").unwrap();
    std::fs::write(&new_bin, b"new-appimage-v210").unwrap();
    let (new_sha, _) = sha256_file_hex(&new_bin).unwrap();

    assert!(replace_appimage_with_rollback(&current, &new_bin, &"0".repeat(64)).is_err());
    let bak = replace_appimage_with_rollback(&current, &new_bin, &new_sha).unwrap();
    assert_eq!(std::fs::read(&current).unwrap(), b"new-appimage-v210");
    assert_eq!(std::fs::read(&bak).unwrap(), b"old-appimage-v200");

    // Corrupt backup must refuse rollback.
    let orig_bak = std::fs::read(&bak).unwrap();
    std::fs::write(&bak, b"corrupted-backup!").unwrap();
    assert!(rollback_appimage(&current, &bak).is_err());
    assert_eq!(std::fs::read(&current).unwrap(), b"new-appimage-v210");

    // Restore authentic backup and verify rollback succeeds cleanly.
    std::fs::write(&bak, &orig_bak).unwrap();
    rollback_appimage(&current, &bak).unwrap();
    assert_eq!(std::fs::read(&current).unwrap(), b"old-appimage-v200");

    let _ = std::fs::remove_dir_all(&work);
}

#[tokio::test]
async fn adversarial_replay_anchor_and_recovery_audit_suite() {
    let work = temp_dir("adversarial-anchor");
    let kp = generate_ephemeral_keypair(&work, "primary");
    let kp_revoked = generate_ephemeral_keypair(&work, "revoked");
    let assets_dir = work.join("assets");
    std::fs::create_dir_all(&assets_dir).unwrap();
    let asset_name = "CelestialMail-Setup-2.2.0.exe";
    std::fs::write(assets_dir.join(asset_name), b"installer-bytes").unwrap();
    let now_ms = chrono::Utc::now().timestamp_millis();

    let routes = Arc::new(tokio::sync::RwLock::new(HashMap::new()));
    let server = start_mock_server(routes.clone(), false, "\"adv\"", false).await;

    let seed_state =
        |storage: &Path, store: Arc<InMemoryAnchorTrustStore>, seq: u64, ver: &str, build: u64| {
            let env = sign_manifest(
                &kp.priv_pem_path,
                "stable",
                ver,
                build,
                seq,
                "primary",
                &format!("{}/releases", server.base_url),
                &assets_dir,
                &work.join(format!("seed-{seq}-{build}.json")),
                now_ms,
                30,
                None,
            );
            let routes_c = routes.clone();
            let store_c: Arc<dyn AnchorTrustStore> = store;
            let storage_p = storage.to_path_buf();
            let base_url = server.base_url.clone();
            let pub_key = kp.pub_key;
            let rev_key = kp_revoked.pub_key;
            async move {
                routes_c
                    .write()
                    .await
                    .insert("/updates/stable.json".to_string(), env);
                let mgr = make_manager_with_store(
                    &storage_p,
                    &base_url,
                    vec![
                        ("primary".to_string(), pub_key),
                        ("revoked".to_string(), rev_key),
                    ],
                    vec!["revoked".to_string()],
                    "2.0.0",
                    1,
                    store_c,
                );
                let snap = mgr.check_for_updates().await.expect("seed check succeeds");
                assert_eq!(snap.anchor_protection_mode, "os_vault_hmac");
                mgr
            }
        };

    // Scenario 1: Lowered `.replay_anchor.json` sequence (re-encoded payload with original MAC)
    // is caught by HMAC verification AND quarantined without lowering the vault floor.
    let s1 = work.join("s1_lowered_seq");
    let u1 = s1.join("Updates");
    let store1 = Arc::new(InMemoryAnchorTrustStore::default());
    seed_state(&s1, store1.clone(), 20, "2.1.0", 2).await;
    let anchor_path1 = u1.join(".replay_anchor.json");
    let mut env1: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&anchor_path1).unwrap()).unwrap();
    let orig_payload1: serde_json::Value = serde_json::from_slice(
        &BASE64
            .decode(env1["payload_b64"].as_str().unwrap())
            .unwrap(),
    )
    .unwrap();
    let mut lowered1 = orig_payload1.clone();
    lowered1["last_sequence_by_channel"]["stable"] = serde_json::json!(10);
    env1["payload_b64"] =
        serde_json::json!(BASE64.encode(serde_json::to_string(&lowered1).unwrap().as_bytes()));
    std::fs::write(&anchor_path1, serde_json::to_string_pretty(&env1).unwrap()).unwrap();

    let m1 = make_manager_with_store(
        &s1,
        &server.base_url,
        vec![("primary".to_string(), kp.pub_key)],
        vec![],
        "2.0.0",
        1,
        store1.clone(),
    );
    assert!(m1.status().state_corrupted);
    assert!(m1.status().recovery_required);
    assert!(
        m1.status()
            .quarantined_state_files
            .iter()
            .any(|n| n.starts_with(".replay_anchor.json.corrupt-")),
        "tampered replay anchor must be quarantined"
    );

    // Scenario 2: Modified anchor `version` and `build_number` at equal sequence (20).
    // Verify BOTH tampered-MAC rejection AND valid-MAC-vs-vault-floor rejection!
    let s2 = work.join("s2_mod_ver_build");
    let u2 = s2.join("Updates");
    let store2 = Arc::new(InMemoryAnchorTrustStore::default());
    seed_state(&s2, store2.clone(), 20, "2.1.0", 2).await;
    let anchor_path2 = u2.join(".replay_anchor.json");
    let mut env2: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&anchor_path2).unwrap()).unwrap();
    let mut mod_ver: serde_json::Value = serde_json::from_slice(
        &BASE64
            .decode(env2["payload_b64"].as_str().unwrap())
            .unwrap(),
    )
    .unwrap();
    mod_ver["last_version_by_channel"]["stable"] = serde_json::json!("2.0.1");
    mod_ver["last_build_by_channel"]["stable"] = serde_json::json!(1);
    let mod_ver_b64 = BASE64.encode(serde_json::to_string(&mod_ver).unwrap().as_bytes());
    let vault_key2 = store2
        .keys
        .lock()
        .unwrap()
        .values()
        .next()
        .copied()
        .unwrap();
    let valid_mac_for_tampered = celestial_mail_engine::updates::crypto::hmac_sha256_hex(
        &vault_key2,
        celestial_mail_engine::updates::recovery_protocol::anchor_v2_mac_message(
            celestial_mail_engine::updates::recovery_protocol::AuthState::HmacBound,
            &celestial_mail_engine::updates::recovery_protocol::compute_vault_key_id_hex(
                &vault_key2,
            ),
            &mod_ver_b64,
        )
        .as_bytes(),
    )
    .unwrap();
    env2["payload_b64"] = serde_json::json!(mod_ver_b64);
    env2["mac_hex"] = serde_json::json!(valid_mac_for_tampered);
    std::fs::write(&anchor_path2, serde_json::to_string_pretty(&env2).unwrap()).unwrap();
    let m2 = make_manager_with_store(
        &s2,
        &server.base_url,
        vec![("primary".to_string(), kp.pub_key)],
        vec![],
        "2.0.0",
        1,
        store2.clone(),
    );
    assert!(m2.status().state_corrupted);
    assert!(m2.status().recovery_required);
    assert!(
        m2.status()
            .last_error
            .as_deref()
            .unwrap_or("")
            .contains("Anchor rollback vs OS vault"),
        "expected vault floor to catch same-seq version/build rollback: {:?}",
        m2.status().last_error
    );

    // Scenario 3: Simultaneous modification of BOTH `state.json` AND `.replay_anchor.json`
    // (including downgrade to legacy unauthenticated JSON), plus wiping ALL 3 local files!
    let s3 = work.join("s3_dual_wipe");
    let u3 = s3.join("Updates");
    let store3 = Arc::new(InMemoryAnchorTrustStore::default());
    seed_state(&s3, store3.clone(), 20, "2.1.0", 2).await;
    let mut forged_state: PersistedUpdateState =
        serde_json::from_str(&std::fs::read_to_string(u3.join("state.json")).unwrap()).unwrap();
    forged_state
        .last_sequence_by_channel
        .insert("stable".to_string(), 1);
    forged_state
        .last_version_by_channel
        .insert("stable".to_string(), "2.0.0".to_string());
    forged_state
        .last_build_by_channel
        .insert("stable".to_string(), 1);
    std::fs::write(
        u3.join("state.json"),
        serde_json::to_string(&forged_state).unwrap(),
    )
    .unwrap();
    std::fs::write(
        u3.join(".replay_anchor.json"),
        serde_json::json!({
            "last_sequence_by_channel": { "stable": 1 },
            "last_version_by_channel": { "stable": "2.0.0" },
            "last_build_by_channel": { "stable": 1 },
            "updated_at_ms": now_ms
        })
        .to_string(),
    )
    .unwrap();
    let m3_dual = make_manager_with_store(
        &s3,
        &server.base_url,
        vec![("primary".to_string(), kp.pub_key)],
        vec![],
        "2.0.0",
        1,
        store3.clone(),
    );
    assert!(m3_dual.status().state_corrupted);
    assert!(m3_dual.status().recovery_required);

    // Wipe ALL three local files (`state.json`, `.replay_anchor.json`, `.initialized`).
    let _ = std::fs::remove_file(u3.join("state.json"));
    let _ = std::fs::remove_file(u3.join(".replay_anchor.json"));
    let _ = std::fs::remove_file(u3.join(".initialized"));
    let m3_wiped = make_manager_with_store(
        &s3,
        &server.base_url,
        vec![("primary".to_string(), kp.pub_key)],
        vec![],
        "2.0.0",
        1,
        store3.clone(),
    );
    assert!(
        m3_wiped.status().state_corrupted && m3_wiped.status().recovery_required,
        "OS vault floor must detect total deletion of local update files"
    );

    // Scenario 4: Deleted `.initialized` sentinel with remaining `.replay_anchor.json` & `state.json`.
    let s4 = work.join("s4_del_sentinel");
    let u4 = s4.join("Updates");
    let store4 = Arc::new(InMemoryAnchorTrustStore::default());
    seed_state(&s4, store4.clone(), 20, "2.1.0", 2).await;
    std::fs::remove_file(u4.join(".initialized")).unwrap();
    let m4 = make_manager_with_store(
        &s4,
        &server.base_url,
        vec![("primary".to_string(), kp.pub_key)],
        vec![],
        "2.0.0",
        1,
        store4.clone(),
    );
    assert!(m4.status().state_corrupted);
    assert!(m4.status().recovery_required);
    assert!(
        m4.status()
            .last_error
            .as_deref()
            .unwrap_or("")
            .contains(".initialized"),
        "expected missing .initialized diagnostic: {:?}",
        m4.status().last_error
    );

    // Scenario 5: Deleted `.replay_anchor.json` with remaining `state.json`.
    let s5 = work.join("s5_del_anchor");
    let u5 = s5.join("Updates");
    let store5 = Arc::new(InMemoryAnchorTrustStore::default());
    seed_state(&s5, store5.clone(), 20, "2.1.0", 2).await;
    std::fs::remove_file(u5.join(".replay_anchor.json")).unwrap();
    let m5 = make_manager_with_store(
        &s5,
        &server.base_url,
        vec![("primary".to_string(), kp.pub_key)],
        vec![],
        "2.0.0",
        1,
        store5.clone(),
    );
    assert!(m5.status().state_corrupted);
    assert!(m5.status().recovery_required);
    assert!(
        m5.status()
            .last_error
            .as_deref()
            .unwrap_or("")
            .contains(".replay_anchor.json"),
        "expected missing anchor diagnostic: {:?}",
        m5.status().last_error
    );

    // Scenario 6: Recovery with caller-supplied artificially low (0, 19) AND high (30_001) floors.
    let mut f_zero = HashMap::new();
    f_zero.insert("stable".to_string(), 0u64);
    assert!(m5
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("sc6-zero".to_string()),
            reason: "zero floor".to_string(),
            minimum_sequence_by_channel: f_zero,
            ..Default::default()
        })
        .is_err());
    let mut f_low = HashMap::new();
    f_low.insert("stable".to_string(), 19u64);
    assert!(m5
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("sc6-low".to_string()),
            reason: "low floor".to_string(),
            minimum_sequence_by_channel: f_low,
            ..Default::default()
        })
        .is_err());
    let mut f_huge = HashMap::new();
    f_huge.insert("stable".to_string(), 30_001u64);
    assert!(m5
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("sc6-huge".to_string()),
            reason: "dos huge floor".to_string(),
            minimum_sequence_by_channel: f_huge,
            ..Default::default()
        })
        .is_err());
    // Also test huge initial floor on empty-floor corrupted install.
    let s6_empty = work.join("s6_empty_floor");
    std::fs::create_dir_all(s6_empty.join("Updates")).unwrap();
    std::fs::write(s6_empty.join("Updates").join("state.json"), "{bad").unwrap();
    let m6_empty = make_manager_with_store(
        &s6_empty,
        &server.base_url,
        vec![("primary".to_string(), kp.pub_key)],
        vec![],
        "2.0.0",
        1,
        Arc::new(InMemoryAnchorTrustStore::default()),
    );
    let mut f_init_huge = HashMap::new();
    f_init_huge.insert("stable".to_string(), 1_000_001u64);
    assert!(m6_empty
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("sc6-init-huge".to_string()),
            reason: "dos huge init floor".to_string(),
            minimum_sequence_by_channel: f_init_huge,
            ..Default::default()
        })
        .is_err());

    // Valid external_trusted_floor recovery succeeds and distinguishes recovery mode!
    let mut f_ok = HashMap::new();
    f_ok.insert("stable".to_string(), 25u64);
    let rec6 = m5
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("sc6-ok".to_string()),
            reason: "external floor verified".to_string(),
            minimum_sequence_by_channel: f_ok,
            ..Default::default()
        })
        .expect("bounded external floor recovery succeeds");
    assert_eq!(
        rec6.last_recovery_mode.as_deref(),
        Some("external_trusted_floor")
    );

    // Scenario 7: Recovery using old-but-validly-signed manifest, expired, revoked-key,
    // same-seq lower version/build, and below installed_version.
    let s7 = work.join("s7_signed_rec");
    let u7 = s7.join("Updates");
    let store7 = Arc::new(InMemoryAnchorTrustStore::default());
    seed_state(&s7, store7.clone(), 20, "2.1.0", 2).await;
    std::fs::write(u7.join("state.json"), "{corrupt").unwrap();
    let m7 = make_manager_with_store(
        &s7,
        &server.base_url,
        vec![
            ("primary".to_string(), kp.pub_key),
            ("revoked".to_string(), kp_revoked.pub_key),
        ],
        vec!["revoked".to_string()],
        "2.0.0",
        1,
        store7.clone(),
    );
    let env_old = sign_manifest(
        &kp.priv_pem_path,
        "stable",
        "2.2.0",
        3,
        19,
        "primary",
        &format!("{}/releases", server.base_url),
        &assets_dir,
        &work.join("sc7_old.json"),
        now_ms,
        30,
        None,
    );
    let env_expired = sign_manifest(
        &kp.priv_pem_path,
        "stable",
        "2.2.0",
        3,
        30,
        "primary",
        &format!("{}/releases", server.base_url),
        &assets_dir,
        &work.join("sc7_exp.json"),
        now_ms - 10 * 86_400_000,
        1,
        None,
    );
    let env_revoked = sign_manifest(
        &kp_revoked.priv_pem_path,
        "stable",
        "2.2.0",
        3,
        30,
        "revoked",
        &format!("{}/releases", server.base_url),
        &assets_dir,
        &work.join("sc7_rev.json"),
        now_ms,
        30,
        None,
    );
    let env_same_seq_low_build = sign_manifest(
        &kp.priv_pem_path,
        "stable",
        "2.1.0",
        1,
        20,
        "primary",
        &format!("{}/releases", server.base_url),
        &assets_dir,
        &work.join("sc7_sub.json"),
        now_ms,
        30,
        None,
    );
    let env_below_installed = sign_manifest(
        &kp.priv_pem_path,
        "stable",
        "1.9.0",
        1,
        30,
        "primary",
        &format!("{}/releases", server.base_url),
        &assets_dir,
        &work.join("sc7_down.json"),
        now_ms,
        30,
        None,
    );
    for (idx, bad_env) in [
        env_old,
        env_expired,
        env_revoked,
        env_same_seq_low_build,
        env_below_installed,
    ]
    .iter()
    .enumerate()
    {
        assert!(
            m7.authorize_state_recovery(&RecoveryAuthorization {
                explicit_acknowledge_quarantine: true,
                authorization_id: Some(format!("sc7-bad-{idx}")),
                reason: "bad manifest test".to_string(),
                signed_manifest_b64: Some(BASE64.encode(bad_env)),
                ..Default::default()
            })
            .is_err(),
            "bad recovery manifest #{idx} must be rejected"
        );
    }

    // Scenario 8: Restart after failed recovery keeps manager locked fail-closed!
    let m7_restarted = make_manager_with_store(
        &s7,
        &server.base_url,
        vec![
            ("primary".to_string(), kp.pub_key),
            ("revoked".to_string(), kp_revoked.pub_key),
        ],
        vec!["revoked".to_string()],
        "2.0.0",
        1,
        store7.clone(),
    );
    assert!(m7_restarted.status().state_corrupted);
    assert!(m7_restarted.status().recovery_required);
    assert_eq!(m7_restarted.status().phase, "error");
    assert!(m7_restarted.set_channel(UpdateChannel::Beta).is_err());

    // Valid signed manifest recovery succeeds, records mode, preserves quarantined file.
    let env_valid_30 = sign_manifest(
        &kp.priv_pem_path,
        "stable",
        "2.2.0",
        3,
        30,
        "primary",
        &format!("{}/releases", server.base_url),
        &assets_dir,
        &work.join("sc7_ok30.json"),
        now_ms,
        30,
        None,
    );
    let rec7 = m7_restarted
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("sc9-once".to_string()),
            reason: "verified seq 30 manifest".to_string(),
            signed_manifest_b64: Some(BASE64.encode(&env_valid_30)),
            ..Default::default()
        })
        .expect("valid signed manifest recovery succeeds");
    assert_eq!(rec7.last_recovery_mode.as_deref(), Some("signed_manifest"));
    assert!(!rec7.quarantined_state_files.is_empty());

    // Scenario 9: Repeated recovery authorization (replaying `sc9-once` even after wiping all local files!)
    let _ = std::fs::remove_file(u7.join("state.json"));
    let _ = std::fs::remove_file(u7.join(".replay_anchor.json"));
    let _ = std::fs::remove_file(u7.join(".initialized"));
    let m9 = make_manager_with_store(
        &s7,
        &server.base_url,
        vec![("primary".to_string(), kp.pub_key)],
        vec![],
        "2.0.0",
        1,
        store7.clone(),
    );
    assert!(m9.status().recovery_required);
    let env_valid_40 = sign_manifest(
        &kp.priv_pem_path,
        "stable",
        "2.3.0",
        4,
        40,
        "primary",
        &format!("{}/releases", server.base_url),
        &assets_dir,
        &work.join("sc9_ok40.json"),
        now_ms,
        30,
        None,
    );
    let replay_err = m9
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("sc9-once".to_string()),
            reason: "replaying old approval".to_string(),
            signed_manifest_b64: Some(BASE64.encode(&env_valid_40)),
            ..Default::default()
        })
        .unwrap_err();
    assert!(
        replay_err.contains("already been used"),
        "expected nonce replay rejection, got: {replay_err}"
    );
    assert!(m9
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: None,
            reason: "missing nonce".to_string(),
            signed_manifest_b64: Some(BASE64.encode(&env_valid_40)),
            ..Default::default()
        })
        .is_err());
    assert!(m9
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("bad\nid".to_string()),
            reason: "control char nonce".to_string(),
            signed_manifest_b64: Some(BASE64.encode(&env_valid_40)),
            ..Default::default()
        })
        .is_err());
    // Fresh nonce succeeds.
    assert!(m9
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("sc9-fresh".to_string()),
            reason: "fresh authorization".to_string(),
            signed_manifest_b64: Some(BASE64.encode(&env_valid_40)),
            ..Default::default()
        })
        .is_ok());

    // Scenario 10: Cross-platform persistence behavior when OS keyring is unavailable.
    // Must report `unauthenticated_local`, write NO key file next to `.replay_anchor.json`,
    // still enforce cross-file deletion checks, and refuse to downgrade an HMAC-authenticated anchor!
    let s10 = work.join("s10_no_keyring");
    let u10 = s10.join("Updates");
    routes
        .write()
        .await
        .insert("/updates/stable.json".to_string(), env_valid_40);
    let m10 = make_manager_with_store(
        &s10,
        &server.base_url,
        vec![("primary".to_string(), kp.pub_key)],
        vec![],
        "2.0.0",
        1,
        Arc::new(FailingAnchorTrustStore),
    );
    let st10 = m10
        .check_for_updates()
        .await
        .expect("check works unauthenticated_local");
    assert_eq!(st10.anchor_protection_mode, "unauthenticated_local");
    let filenames10: Vec<String> = std::fs::read_dir(&u10)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        !filenames10
            .iter()
            .any(|n| n.to_ascii_lowercase().contains("key")
                || n.to_ascii_lowercase().contains("secret")
                || n.to_ascii_lowercase().contains("hmac")),
        "must never store HMAC key beside anchor files: {filenames10:?}"
    );
    // Cross-file deletion check still triggers even without OS vault.
    std::fs::remove_file(u10.join(".replay_anchor.json")).unwrap();
    let m10_del = make_manager_with_store(
        &s10,
        &server.base_url,
        vec![("primary".to_string(), kp.pub_key)],
        vec![],
        "2.0.0",
        1,
        Arc::new(FailingAnchorTrustStore),
    );
    assert!(m10_del.status().state_corrupted);
    assert!(m10_del.status().recovery_required);

    // Also verify refusing to downgrade an already HMAC-authenticated anchor when vault vanishes!
    let s10_dg = work.join("s10_no_downgrade");
    let store10 = Arc::new(InMemoryAnchorTrustStore::default());
    seed_state(&s10_dg, store10.clone(), 20, "2.1.0", 2).await;
    let m10_vanished = make_manager_with_store(
        &s10_dg,
        &server.base_url,
        vec![("primary".to_string(), kp.pub_key)],
        vec![],
        "2.0.0",
        1,
        Arc::new(FailingAnchorTrustStore),
    );
    assert_eq!(
        m10_vanished.status().anchor_protection_mode,
        "unauthenticated_local"
    );
    let dg_err = m10_vanished.set_channel(UpdateChannel::Beta).unwrap_err();
    assert!(
        dg_err.contains("Refusing to downgrade"),
        "expected downgrade refusal when vault unavailable, got: {dg_err}"
    );

    let _ = std::fs::remove_dir_all(&work);
}

struct ConfigurableMockTrustStore {
    mode: &'static str,
    backend: &'static str,
    keys: Mutex<HashMap<String, [u8; 32]>>,
    floors: Mutex<HashMap<String, String>>,
    load_key_err: Mutex<Option<String>>,
    store_key_err: Mutex<Option<String>>,
    load_floor_err: Mutex<Option<String>>,
    store_floor_err: Mutex<Option<String>>,
    store_floor_calls: Mutex<usize>,
    fail_store_floor_on_call: Mutex<Option<usize>>,
}

impl ConfigurableMockTrustStore {
    fn new(mode: &'static str, backend: &'static str) -> Self {
        Self {
            mode,
            backend,
            keys: Mutex::new(HashMap::new()),
            floors: Mutex::new(HashMap::new()),
            load_key_err: Mutex::new(None),
            store_key_err: Mutex::new(None),
            load_floor_err: Mutex::new(None),
            store_floor_err: Mutex::new(None),
            store_floor_calls: Mutex::new(0),
            fail_store_floor_on_call: Mutex::new(None),
        }
    }

    fn reset_store_floor_counter_and_fail_on(
        &self,
        call_num_1_based: Option<usize>,
        err: Option<&str>,
    ) {
        *self.store_floor_calls.lock().unwrap() = 0;
        *self.fail_store_floor_on_call.lock().unwrap() = call_num_1_based;
        *self.store_floor_err.lock().unwrap() = err.map(str::to_string);
    }
}

impl AnchorTrustStore for ConfigurableMockTrustStore {
    fn mode_label(&self) -> &'static str {
        self.mode
    }
    fn backend_label(&self) -> &'static str {
        self.backend
    }
    fn load_key(&self, namespace: &str) -> Result<Option<[u8; 32]>, String> {
        if let Some(ref e) = *self.load_key_err.lock().unwrap() {
            return Err(e.clone());
        }
        Ok(self.keys.lock().unwrap().get(namespace).copied())
    }
    fn store_key(&self, namespace: &str, key: &[u8; 32]) -> Result<(), String> {
        if let Some(ref e) = *self.store_key_err.lock().unwrap() {
            return Err(e.clone());
        }
        self.keys
            .lock()
            .unwrap()
            .insert(namespace.to_string(), *key);
        Ok(())
    }
    fn load_floor(&self, namespace: &str) -> Result<Option<String>, String> {
        if let Some(ref e) = *self.load_floor_err.lock().unwrap() {
            return Err(e.clone());
        }
        Ok(self.floors.lock().unwrap().get(namespace).cloned())
    }
    fn store_floor(&self, namespace: &str, floor_json: &str) -> Result<(), String> {
        let mut cnt = self.store_floor_calls.lock().unwrap();
        *cnt += 1;
        let fail_on = *self.fail_store_floor_on_call.lock().unwrap();
        let should_fail = match fail_on {
            Some(target) => *cnt == target,
            None => true,
        };
        if should_fail {
            if let Some(ref e) = *self.store_floor_err.lock().unwrap() {
                return Err(e.clone());
            }
        }
        self.floors
            .lock()
            .unwrap()
            .insert(namespace.to_string(), floor_json.to_string());
        Ok(())
    }
}

#[test]
fn recovery_ledger_survives_more_than_64_recoveries_and_tampering() {
    let work = temp_dir("ledger-80");
    let storage = work.join("storage");
    let updates_dir = storage.join("Updates");
    std::fs::create_dir_all(&updates_dir).unwrap();
    let store = Arc::new(ConfigurableMockTrustStore::new(
        "os_vault_hmac",
        "mock_vault",
    ));

    // Seed initial corrupted state so recovery #0 starts cleanly.
    std::fs::write(updates_dir.join("state.json"), "{corrupt").unwrap();
    let mgr = make_manager_with_store(
        &storage,
        "https://example.com",
        vec![],
        vec![],
        "2.0.0",
        1,
        store.clone(),
    );

    // Run 80 sequential recoveries (well beyond MAX_CONSUMED_RECOVERY_IDS = 64!).
    for i in 0u64..80 {
        let mut floors = HashMap::new();
        floors.insert("stable".to_string(), i + 1);
        let snap = mgr
            .authorize_state_recovery(&RecoveryAuthorization {
                explicit_acknowledge_quarantine: true,
                authorization_id: Some(format!("rec-{i:03}")),
                expected_recovery_generation: Some(i),
                reason: format!("Recovery step {i}"),
                minimum_sequence_by_channel: floors,
                ..Default::default()
            })
            .expect("sequential recovery should succeed");
        assert_eq!(snap.recovery_generation, i + 1);
    }

    // Compact OS-vault floor JSON must remain tiny (< 1 KiB, well under Windows 2,560-byte limit!).
    let vault_json = store
        .floors
        .lock()
        .unwrap()
        .values()
        .next()
        .cloned()
        .expect("vault floor must be stored");
    assert!(
        vault_json.len() < 1024,
        "vault floor JSON must stay O(1) compact, got {} bytes: {vault_json}",
        vault_json.len()
    );
    assert!(
        !vault_json.contains("rec-000"),
        "vault floor must not store unbounded ID arrays"
    );

    // Attempt to reuse evicted ID `rec-000` (was evicted from the 64-entry tail!) -> MUST fail!
    let mut f81 = HashMap::new();
    f81.insert("stable".to_string(), 81u64);
    let evicted_err = mgr
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("rec-000".to_string()),
            expected_recovery_generation: Some(80),
            reason: "reuse evicted id".to_string(),
            minimum_sequence_by_channel: f81.clone(),
            ..Default::default()
        })
        .unwrap_err();
    assert!(
        evicted_err.contains("already been used"),
        "evicted ID must remain permanently rejected, got: {evicted_err}"
    );

    // Wrong expected_recovery_generation -> rejected!
    let gen_err = mgr
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("rec-wrong-gen".to_string()),
            expected_recovery_generation: Some(79),
            reason: "stale generation binding".to_string(),
            minimum_sequence_by_channel: f81.clone(),
            ..Default::default()
        })
        .unwrap_err();
    assert!(
        gen_err.contains("generation mismatch"),
        "wrong generation must be rejected, got: {gen_err}"
    );

    // Wipe state.json, .replay_anchor.json, .initialized (leaving .recovery_ledger.json + vault):
    // evicted ID `rec-000` is STILL permanently rejected!
    let _ = std::fs::remove_file(updates_dir.join("state.json"));
    let _ = std::fs::remove_file(updates_dir.join(".replay_anchor.json"));
    let _ = std::fs::remove_file(updates_dir.join(".initialized"));
    let mgr_wiped = make_manager_with_store(
        &storage,
        "https://example.com",
        vec![],
        vec![],
        "2.0.0",
        1,
        store.clone(),
    );
    assert!(mgr_wiped.status().recovery_required);
    assert!(mgr_wiped
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("rec-000".to_string()),
            expected_recovery_generation: Some(80),
            reason: "reuse after wipe".to_string(),
            minimum_sequence_by_channel: f81.clone(),
            ..Default::default()
        })
        .unwrap_err()
        .contains("already been used"));

    // Mid-recovery crash simulation: vault `store_floor` fails on call #2 (`LedgerStaged`, AFTER
    // `Prepared` is durably latched in the OS vault and `.recovery_ledger.json.staged` is written!).
    // State MUST stay locked fail-closed AND `rec-crash` MUST NOT become reusable!
    store.reset_store_floor_counter_and_fail_on(
        Some(2),
        Some("simulated crash before vault commit"),
    );
    let crash_err = mgr_wiped
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("rec-crash".to_string()),
            expected_recovery_generation: Some(80),
            reason: "crash test".to_string(),
            minimum_sequence_by_channel: f81.clone(),
            ..Default::default()
        })
        .unwrap_err();
    assert!(
        crash_err.contains("remains consumed in ledger"),
        "unexpected crash_err: {crash_err}"
    );
    store.reset_store_floor_counter_and_fail_on(None, None);

    // On restart after mid-recovery crash, ledger digest mismatch locks fail-closed
    // AND `rec-crash` cannot be replayed.
    let mgr_post_crash = make_manager_with_store(
        &storage,
        "https://example.com",
        vec![],
        vec![],
        "2.0.0",
        1,
        store.clone(),
    );
    assert!(mgr_post_crash.status().state_corrupted);
    assert!(mgr_post_crash.status().recovery_required);
    assert!(mgr_post_crash
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("rec-crash".to_string()),
            expected_recovery_generation: Some(80),
            reason: "try replaying crashed id".to_string(),
            minimum_sequence_by_channel: f81.clone(),
            ..Default::default()
        })
        .is_err());

    // Tampering with or deleting `.recovery_ledger.json` fails closed!
    let ledger_path = updates_dir.join(".recovery_ledger.json");
    std::fs::write(
        &ledger_path,
        "{\"format\":\"celestial-recovery-ledger-v1\",\"payload_b64\":\"e30=\"}",
    )
    .unwrap();
    let mgr_tampered = make_manager_with_store(
        &storage,
        "https://example.com",
        vec![],
        vec![],
        "2.0.0",
        1,
        store.clone(),
    );
    assert!(mgr_tampered.status().recovery_required);
    assert!(mgr_tampered
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("rec-after-tamper".to_string()),
            reason: "bypass tampered ledger".to_string(),
            minimum_sequence_by_channel: f81.clone(),
            ..Default::default()
        })
        .is_err());

    std::fs::remove_file(&ledger_path).unwrap();
    let mgr_del_ledger = make_manager_with_store(
        &storage,
        "https://example.com",
        vec![],
        vec![],
        "2.0.0",
        1,
        store,
    );
    assert!(mgr_del_ledger.status().recovery_required);
    assert!(mgr_del_ledger
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("rec-after-del".to_string()),
            reason: "bypass deleted ledger".to_string(),
            minimum_sequence_by_channel: f81,
            ..Default::default()
        })
        .is_err());

    let _ = std::fs::remove_dir_all(&work);
}

#[tokio::test]
async fn trust_store_enforcement_and_corrupted_vault_secrets() {
    let work = temp_dir("trust-enforce");

    // 1. Verify platform backend label matches compiled OS target.
    let expected_backend = if cfg!(target_os = "windows") {
        "windows_credential_manager"
    } else if cfg!(target_os = "linux") {
        "linux_secret_service"
    } else {
        "unavailable"
    };
    assert_eq!(KeyringAnchorTrustStore.backend_label(), expected_backend);

    // 2. When `require_authenticated_trust_store: true` and vault is unavailable,
    //    ALL update operations and recovery fail closed!
    let s_req = work.join("s_req");
    let req_cfg = UpdateManagerConfig {
        manifest_base_url: "https://example.com/updates".to_string(),
        trusted_public_keys: vec![],
        revoked_key_ids: vec![],
        installed_version: "2.0.0".to_string(),
        installed_build: 1,
        installed_engine_version: "0.1.0".to_string(),
        target_os: "linux".to_string(),
        target_arch: "x64".to_string(),
        running_as_appimage: false,
        allow_insecure_loopback: true,
        require_asset_signature: false,
        require_authenticated_trust_store: true,
    };
    let req_mgr = UpdateManager::with_config_and_trust_store(
        &s_req,
        req_cfg,
        Arc::new(FailingAnchorTrustStore),
    );
    let req_st = req_mgr.status();
    assert_eq!(req_st.anchor_protection_mode, "unauthenticated_local");
    assert!(req_st.require_authenticated_trust_store);
    assert!(req_st.trust_store_error.is_some());
    assert_eq!(req_st.phase, "error");
    assert!(req_mgr.check_for_updates().await.is_err());
    assert!(req_mgr.set_channel(UpdateChannel::Beta).is_err());
    assert!(req_mgr.install_staged_update(false).is_err());
    let mut f1 = HashMap::new();
    f1.insert("stable".to_string(), 1u64);
    assert!(req_mgr
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("req-fail".to_string()),
            reason: "should fail without vault".to_string(),
            minimum_sequence_by_channel: f1.clone(),
            ..Default::default()
        })
        .is_err());

    // 3. Corrupted vault key fails closed as `vault_corrupted`!
    let s_ckey = work.join("s_ckey");
    let bad_key_store = Arc::new(ConfigurableMockTrustStore::new(
        "os_vault_hmac",
        "linux_secret_service",
    ));
    *bad_key_store.load_key_err.lock().unwrap() = Some(format!("{VAULT_CORRUPTED_PREFIX} bad hex"));
    let ck_mgr = make_manager_with_store(
        &s_ckey,
        "https://example.com",
        vec![],
        vec![],
        "2.0.0",
        1,
        bad_key_store,
    );
    assert_eq!(ck_mgr.status().anchor_protection_mode, "vault_corrupted");
    assert!(ck_mgr.status().state_corrupted);
    assert!(ck_mgr.status().recovery_required);
    assert!(ck_mgr.check_for_updates().await.is_err());
    assert!(ck_mgr
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("ckey-rec".to_string()),
            reason: "must not overwrite corrupted vault key".to_string(),
            minimum_sequence_by_channel: f1.clone(),
            ..Default::default()
        })
        .is_err());

    // 4. Corrupted vault floor JSON fails closed as `vault_corrupted` (never swallowed by `.ok()`)!
    let s_cfloor = work.join("s_cfloor");
    let bad_floor_store = Arc::new(ConfigurableMockTrustStore::new(
        "os_vault_hmac",
        "windows_credential_manager",
    ));
    let ns_path = s_cfloor.join("Updates");
    std::fs::create_dir_all(&ns_path).unwrap();
    // Seed key & corrupt floor via a temporary manager write then direct tamper.
    let tmp_mgr = make_manager_with_store(
        &s_cfloor,
        "https://example.com",
        vec![],
        vec![],
        "2.0.0",
        1,
        bad_floor_store.clone(),
    );
    let _ = tmp_mgr.set_channel(UpdateChannel::Beta);
    let ns_key = bad_floor_store
        .floors
        .lock()
        .unwrap()
        .keys()
        .next()
        .cloned()
        .unwrap();
    bad_floor_store
        .floors
        .lock()
        .unwrap()
        .insert(ns_key.clone(), "{not-valid-floor-json".to_string());
    let cf_mgr = make_manager_with_store(
        &s_cfloor,
        "https://example.com",
        vec![],
        vec![],
        "2.0.0",
        1,
        bad_floor_store.clone(),
    );
    assert_eq!(cf_mgr.status().anchor_protection_mode, "vault_corrupted");
    assert!(cf_mgr.status().state_corrupted);
    assert!(cf_mgr.status().recovery_required);
    assert!(cf_mgr.check_for_updates().await.is_err());

    // 5. Unavailable vault floor while vault key exists degrades and refuses to downgrade anchor!
    *bad_floor_store.load_floor_err.lock().unwrap() =
        Some("OS credential vault locked".to_string());
    let lk_mgr = make_manager_with_store(
        &s_cfloor,
        "https://example.com",
        vec![],
        vec![],
        "2.0.0",
        1,
        bad_floor_store,
    );
    assert_eq!(
        lk_mgr.status().anchor_protection_mode,
        "unauthenticated_local"
    );
    assert!(lk_mgr.status().trust_store_error.is_some());
    assert!(lk_mgr.check_for_updates().await.is_err());

    let _ = std::fs::remove_dir_all(&work);
}

#[test]
#[ignore = "Live OS credential store round-trip (run explicitly outside sandbox on target OS)"]
fn live_os_keyring_anchor_trust_store_roundtrip() {
    use celestial_mail_engine::updates::crypto::sha256_bytes;

    struct KeyringCleanup {
        users: Vec<String>,
    }
    impl Drop for KeyringCleanup {
        fn drop(&mut self) {
            for user in &self.users {
                let entry = keyring::Entry::new("CelestialMail", user);
                if let Ok(e) = entry {
                    let _ = e.delete_credential();
                }
            }
        }
    }

    let work = temp_dir("live-os-keyring");
    let storage = work.join("storage");
    let updates_dir = storage.join("Updates");
    std::fs::create_dir_all(&updates_dir).unwrap();
    let norm = celestial_mail_engine::updates::cross_process_lock::canonicalize_for_lock_identity(
        &updates_dir,
    );
    let ns = hex::encode(&sha256_bytes(norm.as_bytes())[..8]);
    let _cleanup = KeyringCleanup {
        users: vec![
            format!("ota_anchor_key_v1_{ns}"),
            format!("ota_anchor_floor_v1_{ns}"),
        ],
    };

    let store = Arc::new(KeyringAnchorTrustStore);
    // Direct store round-trip against the real OS vault.
    let test_key = [0x5Au8; 32];
    store
        .store_key(&ns, &test_key)
        .expect("real OS keyring store_key must succeed");
    assert_eq!(store.load_key(&ns).unwrap(), Some(test_key));

    let cfg = UpdateManagerConfig {
        manifest_base_url: "https://example.com/updates".to_string(),
        trusted_public_keys: vec![],
        revoked_key_ids: vec![],
        installed_version: "2.0.0".to_string(),
        installed_build: 1,
        installed_engine_version: "0.1.0".to_string(),
        target_os: std::env::consts::OS.to_string(),
        target_arch: std::env::consts::ARCH.to_string(),
        running_as_appimage: false,
        allow_insecure_loopback: true,
        require_asset_signature: false,
        require_authenticated_trust_store: true,
    };

    // Start fresh manager backed by real OS keyring, persist state, and verify restart persistence!
    let mgr1 = UpdateManager::try_with_config_and_trust_store(&storage, cfg.clone(), store.clone())
        .expect("live OS keyring init succeeds");
    assert_eq!(mgr1.status().anchor_protection_mode, "os_vault_hmac");
    mgr1.set_channel(UpdateChannel::Beta)
        .expect("channel switch persists HMAC anchor + vault floor");

    // Verify tamper detection on real OS keyring!
    std::fs::write(updates_dir.join("state.json"), "{corrupt").unwrap();
    let mgr2 = UpdateManager::try_with_config_and_trust_store(&storage, cfg.clone(), store.clone())
        .expect("restart loads corrupt state safely");
    assert!(mgr2.status().state_corrupted);
    assert!(mgr2.status().recovery_required);
    assert_eq!(mgr2.status().anchor_protection_mode, "os_vault_hmac");

    let mut floor = HashMap::new();
    floor.insert("stable".to_string(), 5u64);
    let rec = mgr2
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("live-os-rec-1".to_string()),
            expected_recovery_generation: Some(0),
            reason: "Live OS vault verification".to_string(),
            minimum_sequence_by_channel: floor,
            ..Default::default()
        })
        .expect("live OS recovery succeeds");
    assert_eq!(rec.recovery_generation, 1);

    let floor_raw = store.load_floor(&ns).unwrap().unwrap();
    assert!(
        floor_raw.len() < 1024,
        "live OS vault floor must stay compact ({} bytes)",
        floor_raw.len()
    );

    // Restart cleanly confirms recovery + ledger integrity against real OS vault!
    let mgr3 = UpdateManager::try_with_config_and_trust_store(&storage, cfg, store)
        .expect("post-recovery restart succeeds");
    assert!(!mgr3.status().state_corrupted);
    assert_eq!(mgr3.status().recovery_generation, 1);
    assert_eq!(mgr3.status().anchor_protection_mode, "os_vault_hmac");

    let _ = std::fs::remove_dir_all(&work);
}

#[tokio::test]
async fn updater_race_fix_revocation_parser_cancellation_and_concurrency_guards() {
    use celestial_mail_engine::updates::manifest::parse_revoked_key_ids;

    // 1. Revoked-key list parsing (trimmed, deduplicated, skips empty entries).
    assert_eq!(
        parse_revoked_key_ids(" old-2025 , compromised , old-2025 , , key-3 "),
        vec!["old-2025", "compromised", "key-3"]
    );
    assert!(parse_revoked_key_ids(" , ").is_empty());

    // 2. Windows updater script writes install_status.json BEFORE restarting executable
    //    (eliminates fast-restart reconciliation race!) and compares paths case-insensitively.
    let fake_sha = "b".repeat(64);
    let script = build_windows_updater_script(
        4321,
        Path::new(r"C:\Temp\Celestial Mail\Updates\staged\Setup.exe"),
        &fake_sha,
        Path::new(r"C:\Program Files\Celestial Mail\celestial_mail.exe"),
        Path::new(r"C:\Temp\Celestial Mail\Updates"),
        "2.2.0",
        5,
        true,
    )
    .unwrap();
    let fail_write_pos = script
        .find("Write-InstallStatus 'installer_failed'")
        .expect("installer_failed status write present");
    let ok_write_pos = script
        .find("Write-InstallStatus 'installer_succeeded'")
        .expect("installer_succeeded status write present");
    let restart_pos = script
        .find("Start-Process -FilePath $exePath")
        .expect("restart command present");
    assert!(
        fail_write_pos < restart_pos && ok_write_pos > fail_write_pos,
        "installer_failed status must be written BEFORE restarting app"
    );
    let ok_restart_pos = script[ok_write_pos..]
        .find("Start-Process -FilePath $exePath")
        .expect("post-success restart present");
    assert!(ok_restart_pos > 0);
    assert!(script.contains("StringComparison]::OrdinalIgnoreCase"));

    // 3. Extensionless AppImage backup & rollback sidecar verification.
    let work = temp_dir("phase5-guards");
    let cur_app = work.join("CelestialMailApp");
    let new_app = work.join("CelestialMailAppNew");
    std::fs::write(&cur_app, b"old-no-ext").unwrap();
    std::fs::write(&new_app, b"new-no-ext").unwrap();
    let (new_sha, _) = sha256_file_hex(&new_app).unwrap();
    let bak_no_ext = replace_appimage_with_rollback(&cur_app, &new_app, &new_sha).unwrap();
    assert!(
        work.join("CelestialMailApp.bak.sha256").is_file(),
        "sidecar must be named <backup>.sha256 even without binary extension"
    );
    rollback_appimage(&cur_app, &bak_no_ext).unwrap();
    assert_eq!(std::fs::read(&cur_app).unwrap(), b"old-no-ext");

    // 4. Download cancellation pauses cleanly and preserves `.part` file without marking staged.
    let kp = generate_ephemeral_keypair(&work, "cancel_keys");
    let assets_dir = work.join("cancel_assets");
    std::fs::create_dir_all(&assets_dir).unwrap();
    let asset_name = "CelestialMail-Setup-2.5.0.exe";
    let large_payload = vec![0x33u8; 512 * 1024];
    std::fs::write(assets_dir.join(asset_name), &large_payload).unwrap();

    let routes = Arc::new(tokio::sync::RwLock::new(HashMap::new()));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://{addr}");
    let now_ms = chrono::Utc::now().timestamp_millis();
    let manifest_bytes = sign_manifest(
        &kp.priv_pem_path,
        "stable",
        "2.5.0",
        5,
        50,
        "primary",
        &format!("{base_url}/releases"),
        &assets_dir,
        &work.join("cancel.json"),
        now_ms,
        30,
        None,
    );
    routes
        .write()
        .await
        .insert("/updates/stable.json".to_string(), manifest_bytes);

    let payload_for_srv = large_payload.clone();
    let routes_srv = routes.clone();
    let srv_handle = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let p_c = payload_for_srv.clone();
            let r_c = routes_srv.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 2048];
                let n = match sock.read(&mut buf).await {
                    Ok(n) if n > 0 => n,
                    _ => return,
                };
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .unwrap_or("")
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("/");
                if let Some(body) = r_c.read().await.get(path).cloned() {
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = sock.write_all(hdr.as_bytes()).await;
                    let _ = sock.write_all(&body).await;
                    return;
                }
                if path.ends_with(".exe") {
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nETag: \"slow250\"\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        p_c.len()
                    );
                    let _ = sock.write_all(hdr.as_bytes()).await;
                    for chunk in p_c.chunks(8192) {
                        if sock.write_all(chunk).await.is_err() {
                            break;
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    }
                }
            });
        }
    });

    let mgr = make_manager_with_store(
        &work.join("cancel_storage"),
        &base_url,
        vec![("primary".to_string(), kp.pub_key)],
        vec![],
        "2.0.0",
        1,
        Arc::new(InMemoryAnchorTrustStore::default()),
    );
    mgr.check_for_updates().await.unwrap();

    let mgr_dl = mgr.clone();
    let dl_task = tokio::spawn(async move { mgr_dl.download_and_verify().await });
    tokio::time::sleep(std::time::Duration::from_millis(60)).await;

    // 5. Concurrent operation guard refuses overlapping `set_channel` while download runs!
    let overlap_err = mgr.set_channel(UpdateChannel::Beta).unwrap_err();
    assert!(
        overlap_err.contains("already running"),
        "expected concurrent operation rejection, got: {overlap_err}"
    );

    mgr.cancel_download();
    let paused = dl_task
        .await
        .unwrap()
        .expect("cancel returns paused snapshot");
    assert_eq!(paused.phase, "available");
    assert!(!paused.staged_ready);
    assert!(paused.message.contains("paused"));

    srv_handle.abort();
    let _ = std::fs::remove_dir_all(&work);
}

#[test]
fn unsupported_macos_ota_targets_are_rejected_everywhere() {
    use celestial_mail_engine::updates::manifest::validate_package_target;

    // 1. Rust package target matrix allows Windows and Linux only.
    assert!(validate_package_target("windows", "x64", "inno_installer", "Setup.exe").is_ok());
    assert!(validate_package_target("linux", "x64", "appimage", "CelestialMail.AppImage").is_ok());
    assert!(validate_package_target("macos", "x64", "dmg", "CelestialMail.dmg").is_err());
    assert!(validate_package_target("macos", "arm64", "dmg", "CelestialMail-arm64.dmg").is_err());
    assert!(validate_package_target("macos", "x64", "tar_gz", "CelestialMail-mac.tar.gz").is_err());
    assert!(validate_install_compatibility("macos", "dmg").is_err());
    assert!(validate_install_compatibility("macos", "tar_gz").is_err());

    // 2. Even a validly signed manifest containing a macOS asset is rejected!
    let work = temp_dir("reject-macos");
    let kp = generate_ephemeral_keypair(&work, "keys");
    let now_ms = chrono::Utc::now().timestamp_millis();
    let mac_manifest = serde_json::json!({
        "schema_version": 1,
        "channel": "stable",
        "sequence": 100,
        "version": "2.5.0",
        "build_number": 5,
        "rust_engine_version": "0.1.0",
        "released_at_ms": now_ms,
        "expires_at_ms": now_ms + 86_400_000,
        "assets": [{
            "os": "macos",
            "arch": "arm64",
            "package_kind": "dmg",
            "file_name": "CelestialMail-2.5.0-arm64.dmg",
            "url": "https://example.com/CelestialMail-2.5.0-arm64.dmg",
            "size_bytes": 1024,
            "sha256": "ab".repeat(32)
        }]
    });
    let signed_mac = resign_raw_manifest(&kp.priv_pem_path, "primary", &mac_manifest);
    let keys = vec![("primary".to_string(), kp.pub_key)];
    let ctx = ManifestValidationContext {
        expected_channel: UpdateChannel::Stable,
        trusted_keys: &keys,
        revoked_key_ids: &[],
        installed_version: "2.0.0",
        installed_build: 1,
        installed_engine_version: "0.1.0",
        last_seen_sequence: 0,
        last_seen_version: None,
        last_seen_build: None,
        now_ms,
        allow_insecure_loopback: true,
        require_asset_signature: false,
    };
    let err = verify_and_decode_manifest_ctx(&signed_mac, &ctx).unwrap_err();
    assert!(
        err.to_ascii_lowercase().contains("unsupported target os"),
        "expected unsupported target OS rejection, got: {err}"
    );

    // 3. `sign_manifest.mjs` explicitly rejects macOS `.dmg` and macOS `.tar.gz` assets!
    for mac_file in [
        "CelestialMail-2.5.0-arm64.dmg",
        "CelestialMail-2.5.0-macos.tar.gz",
    ] {
        let assets_dir = work.join(format!("assets_{mac_file}"));
        std::fs::create_dir_all(&assets_dir).unwrap();
        std::fs::write(assets_dir.join(mac_file), b"mac-bundle").unwrap();
        let out = Command::new("node")
            .arg(signer_script())
            .arg("sign")
            .arg("--channel")
            .arg("stable")
            .arg("--version")
            .arg("2.5.0")
            .arg("--build")
            .arg("5")
            .arg("--engine-version")
            .arg("0.1.0")
            .arg("--sequence")
            .arg("100")
            .arg("--key-id")
            .arg("primary")
            .arg("--base-url")
            .arg("https://example.com/releases")
            .arg("--assets-dir")
            .arg(&assets_dir)
            .arg("--out")
            .arg(work.join("out.json"))
            .arg("--private-key-file")
            .arg(&kp.priv_pem_path)
            .output()
            .expect("node sign spawned");
        assert!(
            !out.status.success(),
            "sign_manifest.mjs must reject macOS asset '{mac_file}'"
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.to_ascii_lowercase().contains("unsupported macos"),
            "unexpected stderr for '{mac_file}': {stderr}"
        );
    }

    let _ = std::fs::remove_dir_all(&work);
}

#[tokio::test]
async fn ed25519_key_configuration_validation_and_rotation_audit_suite() {
    use celestial_mail_engine::updates::manifest::parse_trusted_key_config;

    let work = temp_dir("key-cfg-audit");
    let kp1 = generate_ephemeral_keypair(&work, "primary_v1");
    let kp2 = generate_ephemeral_keypair(&work, "replacement_v2");
    let kp1_hex = hex::encode(kp1.pub_key);
    let kp2_hex = hex::encode(kp2.pub_key);
    let assets_dir = work.join("assets");
    std::fs::create_dir_all(&assets_dir).unwrap();
    let asset_name = "CelestialMail-Setup-2.6.0.exe";
    std::fs::write(assets_dir.join(asset_name), b"release-installer-payload").unwrap();

    let run_node = |extra_args: &[&str], env_pairs: &[(&str, &str)]| {
        let mut cmd = Command::new("node");
        cmd.arg(signer_script()).args(extra_args);
        // Always isolate OTA env vars so host env never leaks into tests.
        for k in [
            "OTA_ED25519_PRIVATE_KEY_PEM",
            "OTA_PUBLIC_KEY_HEX",
            "OTA_KEY_ID",
            "OTA_ROTATION_PUBLIC_KEY_HEX",
            "OTA_ROTATION_KEY_ID",
            "OTA_REVOKED_KEY_IDS",
        ] {
            cmd.env_remove(k);
        }
        for (k, v) in env_pairs {
            cmd.env(k, v);
        }
        cmd.output().expect("node sign_manifest.mjs spawned")
    };

    // 1. Valid matching private/public key pair passes `validate-keypair`.
    let ok_val = run_node(
        &[
            "validate-keypair",
            "--key-id",
            "primary-2026-v2",
            "--public-key-hex",
            &kp2_hex,
            "--private-key-file",
            kp2.priv_pem_path.to_str().unwrap(),
            "--revoked-key-ids",
            "primary-2026-v1",
        ],
        &[],
    );
    assert!(
        ok_val.status.success(),
        "valid keypair failed: {}",
        String::from_utf8_lossy(&ok_val.stderr)
    );

    // 2. Mismatched private/public key pair fails both `validate-keypair` and `sign --require-key-match`.
    let mis_val = run_node(
        &[
            "validate-keypair",
            "--key-id",
            "primary-2026-v2",
            "--public-key-hex",
            &kp1_hex,
            "--private-key-file",
            kp2.priv_pem_path.to_str().unwrap(),
        ],
        &[],
    );
    assert!(!mis_val.status.success());
    assert!(String::from_utf8_lossy(&mis_val.stderr).contains("mismatch"));

    let mis_sign = run_node(
        &[
            "sign",
            "--channel",
            "stable",
            "--version",
            "2.6.0",
            "--build",
            "6",
            "--engine-version",
            "0.1.0",
            "--sequence",
            "60",
            "--key-id",
            "primary-2026-v2",
            "--expected-public-key-hex",
            &kp1_hex,
            "--require-key-match",
            "--base-url",
            "https://example.com/releases",
            "--assets-dir",
            assets_dir.to_str().unwrap(),
            "--out",
            work.join("mis.json").to_str().unwrap(),
            "--private-key-file",
            kp2.priv_pem_path.to_str().unwrap(),
        ],
        &[],
    );
    assert!(!mis_sign.status.success());
    assert!(String::from_utf8_lossy(&mis_sign.stderr).contains("mismatch"));

    // 3. Malformed private PEM rejected (garbage and non-Ed25519 RSA key!).
    let bad_pem = work.join("bad.pem");
    std::fs::write(
        &bad_pem,
        "-----BEGIN PRIVATE KEY-----\nnot-valid\n-----END PRIVATE KEY-----\n",
    )
    .unwrap();
    let bad_pem_out = run_node(
        &[
            "validate-keypair",
            "--key-id",
            "primary-2026-v2",
            "--public-key-hex",
            &kp2_hex,
            "--private-key-file",
            bad_pem.to_str().unwrap(),
        ],
        &[],
    );
    assert!(!bad_pem_out.status.success());
    assert!(String::from_utf8_lossy(&bad_pem_out.stderr)
        .to_ascii_lowercase()
        .contains("malformed"));

    let rsa_pem = work.join("rsa.pem");
    let gen_rsa = Command::new("node")
        .arg("-e")
        .arg(format!(
            "const c=require('node:crypto'),f=require('node:fs');const {{privateKey}}=c.generateKeyPairSync('rsa',{{modulusLength:2048}});f.writeFileSync({},privateKey.export({{type:'pkcs8',format:'pem'}}));",
            serde_json::to_string(rsa_pem.to_str().unwrap()).unwrap()
        ))
        .status()
        .unwrap();
    assert!(gen_rsa.success());
    let rsa_out = run_node(
        &[
            "validate-keypair",
            "--key-id",
            "primary-2026-v2",
            "--public-key-hex",
            &kp2_hex,
            "--private-key-file",
            rsa_pem.to_str().unwrap(),
        ],
        &[],
    );
    assert!(!rsa_out.status.success());
    assert!(
        String::from_utf8_lossy(&rsa_out.stderr).contains("ed25519")
            || String::from_utf8_lossy(&rsa_out.stderr).contains("Ed25519")
    );

    // 4. Invalid public-key hex (short, non-hex, weak identity key) rejected in BOTH Node and Rust!
    let identity_hex = format!("01{}", "00".repeat(31));
    for bad_hex in ["abcd", "zz".repeat(32).as_str(), identity_hex.as_str()] {
        let out = run_node(
            &[
                "validate-keypair",
                "--public-only",
                "--key-id",
                "primary-2026-v2",
                "--public-key-hex",
                bad_hex,
            ],
            &[],
        );
        assert!(
            !out.status.success(),
            "Node must reject invalid/weak public key hex '{bad_hex}'"
        );
        assert!(
            parse_trusted_key_config(Some(bad_hex), Some("primary"), None, None, None).is_err(),
            "Rust must reject invalid/weak public key hex '{bad_hex}'"
        );
    }

    // 5. Missing signing secret and missing primary public key rejected.
    let no_secret = run_node(
        &[
            "validate-keypair",
            "--key-id",
            "primary-2026-v2",
            "--public-key-hex",
            &kp2_hex,
        ],
        &[],
    );
    assert!(!no_secret.status.success());
    assert!(String::from_utf8_lossy(&no_secret.stderr).contains("Missing Ed25519 private key"));
    assert!(parse_trusted_key_config(Some(""), Some("primary"), None, None, None).is_err());

    // 6. Active key_id inside revoked list rejected in Node; duplicate primary/rotation ID rejected in BOTH!
    let rev_active = run_node(
        &[
            "validate-keypair",
            "--public-only",
            "--key-id",
            "primary-2026-v1",
            "--public-key-hex",
            &kp1_hex,
            "--revoked-key-ids",
            " other , primary-2026-v1 ",
        ],
        &[],
    );
    assert!(!rev_active.status.success());
    let rev_stderr = String::from_utf8_lossy(&rev_active.stderr);
    assert!(
        rev_stderr.to_ascii_lowercase().contains("revoked"),
        "expected revoked-key rejection, got: {rev_stderr}"
    );

    let dup_id_node = run_node(
        &[
            "validate-keypair",
            "--public-only",
            "--key-id",
            "same-id",
            "--public-key-hex",
            &kp1_hex,
            "--rotation-key-id",
            "same-id",
            "--rotation-public-key-hex",
            &kp2_hex,
        ],
        &[],
    );
    assert!(!dup_id_node.status.success());
    assert!(
        parse_trusted_key_config(
            Some(&kp1_hex),
            Some("same-id"),
            Some(&kp2_hex),
            Some("same-id"),
            None,
        )
        .is_err(),
        "Rust must reject duplicate primary/rotation key_id"
    );

    // 7. Rust empty key_id falls back cleanly instead of silently dropping key.
    let (parsed_keys, parsed_rev) = parse_trusted_key_config(
        Some(&kp2_hex),
        Some("   "),
        Some(&kp1_hex),
        Some(""),
        Some(" old-v1 , "),
    )
    .expect("empty key IDs fall back to primary/secondary");
    assert_eq!(parsed_keys.len(), 2);
    assert_eq!(parsed_keys[0].0, "primary");
    assert_eq!(parsed_keys[1].0, "secondary");
    assert_eq!(parsed_rev, vec!["old-v1"]);

    // 8. Incorrect manifest key_id, unknown key_id, revoked key_id (including whitespace),
    //    AND valid secondary-key signature + detached asset signature revocation enforcement!
    let now_ms = chrono::Utc::now().timestamp_millis();
    let signed_v2 = sign_manifest(
        &kp2.priv_pem_path,
        "stable",
        "2.6.0",
        6,
        60,
        "replacement-v2",
        "https://example.com/releases",
        &assets_dir,
        &work.join("v2.json"),
        now_ms,
        30,
        None,
    );
    let mut wrong_id_env: serde_json::Value = serde_json::from_slice(&signed_v2).unwrap();
    wrong_id_env["key_id"] = serde_json::json!("primary-v1");
    let wrong_id_bytes = serde_json::to_vec(&wrong_id_env).unwrap();

    let trusted_both = vec![
        ("primary-v1".to_string(), kp1.pub_key),
        ("replacement-v2".to_string(), kp2.pub_key),
    ];
    fn mk_ctx<'a>(
        trusted_keys: &'a [(String, [u8; 32])],
        revoked_key_ids: &'a [String],
        now_ms: i64,
    ) -> ManifestValidationContext<'a> {
        ManifestValidationContext {
            expected_channel: UpdateChannel::Stable,
            trusted_keys,
            revoked_key_ids,
            installed_version: "2.0.0",
            installed_build: 1,
            installed_engine_version: "0.1.0",
            last_seen_sequence: 0,
            last_seen_version: None,
            last_seen_build: None,
            now_ms,
            allow_insecure_loopback: true,
            require_asset_signature: true,
        }
    }
    let no_rev: Vec<String> = vec![];
    assert!(verify_and_decode_manifest_ctx(
        &wrong_id_bytes,
        &mk_ctx(&trusted_both, &no_rev, now_ms)
    )
    .unwrap_err()
    .contains("signature verification failed"));

    let mut unknown_id_env = wrong_id_env.clone();
    unknown_id_env["key_id"] = serde_json::json!("unknown-id");
    assert!(verify_and_decode_manifest_ctx(
        &serde_json::to_vec(&unknown_id_env).unwrap(),
        &mk_ctx(&trusted_both, &no_rev, now_ms)
    )
    .unwrap_err()
    .contains("Untrusted"));

    // Primary v1 revoked (with whitespace padding!), replacement v2 succeeds!
    let rev_v1 = vec![" primary-v1 ".to_string()];
    assert!(
        verify_and_decode_manifest_ctx(&signed_v2, &mk_ctx(&trusted_both, &rev_v1, now_ms)).is_ok()
    );

    let signed_v1_compromised = sign_manifest(
        &kp1.priv_pem_path,
        "stable",
        "2.6.0",
        6,
        61,
        "primary-v1",
        "https://example.com/releases",
        &assets_dir,
        &work.join("v1_comp.json"),
        now_ms,
        30,
        None,
    );
    assert!(verify_and_decode_manifest_ctx(
        &signed_v1_compromised,
        &mk_ctx(&trusted_both, &rev_v1, now_ms)
    )
    .unwrap_err()
    .contains("revoked"));

    // Also verify detached asset signature signed by revoked key is rejected by UpdateManager download!
    let routes = Arc::new(tokio::sync::RwLock::new(HashMap::new()));
    let server = start_mock_server(routes.clone(), false, "\"v260\"", false).await;
    let signed_with_revoked_asset_env = sign_manifest(
        &kp1.priv_pem_path,
        "stable",
        "2.6.0",
        6,
        62,
        "primary-v1",
        &format!("{}/releases", server.base_url),
        &assets_dir,
        &work.join("rev_asset.json"),
        now_ms,
        30,
        None,
    );
    routes.write().await.insert(
        "/updates/stable.json".to_string(),
        signed_with_revoked_asset_env,
    );
    let mgr_rev = make_manager_with_store(
        &work.join("s_rev_asset"),
        &server.base_url,
        trusted_both.clone(),
        vec![" primary-v1 ".to_string()],
        "2.0.0",
        1,
        Arc::new(InMemoryAnchorTrustStore::default()),
    );
    assert!(mgr_rev
        .check_for_updates()
        .await
        .unwrap_err()
        .contains("revoked"));

    // 9. Windows and Linux release workflow key-configuration consistency check!
    // Public OTA key variables are validated once inside `validate-signing-config`
    // (environment: ota-production) and exported as validated public job outputs so
    // Windows, Linux, and publish-release share one consistent configuration.
    let wf =
        std::fs::read_to_string(repo_root().join(".github/workflows/ota-release.yml")).unwrap();
    let val_idx = wf.find("validate-signing-config:").unwrap();
    let win_idx = wf.find("test-and-build-windows:").unwrap();
    let lin_idx = wf.find("build-linux:").unwrap();
    let art_idx = wf.find("validate-release-artifacts:").unwrap();
    let pub_idx = wf.find("publish-release:").unwrap();
    let val_block = &wf[val_idx..win_idx];
    let win_block = &wf[win_idx..lin_idx];
    let lin_block = &wf[lin_idx..art_idx];
    let pub_block = &wf[pub_idx..];
    for export_line in [
        "environment: ota-production",
        "public_key_hex:",
        "key_id:",
        "rotation_public_key_hex:",
        "rotation_key_id:",
        "revoked_key_ids:",
        "validate-keypair --github-output",
    ] {
        assert!(
            val_block.contains(export_line),
            "validate-signing-config missing '{export_line}'"
        );
    }
    for var_line in [
        "CELESTIAL_UPDATE_PUBKEY_HEX: ${{ needs.validate-signing-config.outputs.public_key_hex }}",
        "CELESTIAL_UPDATE_KEY_ID: ${{ needs.validate-signing-config.outputs.key_id }}",
        "CELESTIAL_UPDATE_ROTATION_PUBKEY_HEX: ${{ needs.validate-signing-config.outputs.rotation_public_key_hex }}",
        "CELESTIAL_UPDATE_ROTATION_KEY_ID: ${{ needs.validate-signing-config.outputs.rotation_key_id }}",
        "CELESTIAL_UPDATE_REVOKED_KEY_IDS: ${{ needs.validate-signing-config.outputs.revoked_key_ids }}",
        "validate-signing-config",
        "validate-keypair --public-only",
    ] {
        assert!(
            win_block.contains(var_line),
            "Windows release job missing '{var_line}'"
        );
        assert!(
            lin_block.contains(var_line),
            "Linux release job missing '{var_line}'"
        );
    }
    assert!(!win_block.contains("OTA_ED25519_PRIVATE_KEY_PEM"));
    assert!(!lin_block.contains("OTA_ED25519_PRIVATE_KEY_PEM"));
    assert!(pub_block.contains("--require-key-match"));
    assert!(pub_block.contains("--expected-public-key-hex"));
    assert!(pub_block.contains("Configuration drift detected"));

    let _ = std::fs::remove_dir_all(&work);
}

#[tokio::test]
async fn ota_remediation_missing_key_auth_downgrade_regression_suite() {
    let work = temp_dir("remed-missing-key");
    let kp = generate_ephemeral_keypair(&work, "primary");
    let assets_dir = work.join("assets");
    std::fs::create_dir_all(&assets_dir).unwrap();
    let asset_name = "CelestialMail-Setup-2.2.0.exe";
    std::fs::write(assets_dir.join(asset_name), b"remediation-installer-bytes").unwrap();
    let now_ms = chrono::Utc::now().timestamp_millis();

    let routes = Arc::new(tokio::sync::RwLock::new(HashMap::new()));
    let server = start_mock_server(routes.clone(), false, "\"remed\"", false).await;
    let env_20 = sign_manifest(
        &kp.priv_pem_path,
        "stable",
        "2.1.0",
        2,
        20,
        "primary",
        &format!("{}/releases", server.base_url),
        &assets_dir,
        &work.join("m20.json"),
        now_ms,
        30,
        None,
    );
    let env_25 = sign_manifest(
        &kp.priv_pem_path,
        "stable",
        "2.2.0",
        3,
        25,
        "primary",
        &format!("{}/releases", server.base_url),
        &assets_dir,
        &work.join("m25.json"),
        now_ms,
        30,
        None,
    );
    routes
        .write()
        .await
        .insert("/updates/stable.json".to_string(), env_20.clone());

    // 1. Fresh installation with no vault key initializes cleanly (including with require_authenticated_trust_store).
    let s_fresh = work.join("s_fresh");
    let fresh_store = Arc::new(ConfigurableMockTrustStore::new(
        "os_vault_hmac",
        "mock_vault",
    ));
    let fresh_cfg = UpdateManagerConfig {
        manifest_base_url: format!("{}/updates", server.base_url),
        trusted_public_keys: vec![("primary".to_string(), kp.pub_key)],
        revoked_key_ids: vec![],
        installed_version: "2.0.0".to_string(),
        installed_build: 1,
        installed_engine_version: "0.1.0".to_string(),
        target_os: "windows".to_string(),
        target_arch: "x64".to_string(),
        running_as_appimage: false,
        allow_insecure_loopback: true,
        require_asset_signature: false,
        require_authenticated_trust_store: true,
    };
    let fresh_mgr =
        UpdateManager::try_with_config_and_trust_store(&s_fresh, fresh_cfg, fresh_store.clone())
            .expect("fresh install with empty ready vault succeeds");
    assert!(!fresh_mgr.status().state_corrupted);
    assert!(!fresh_mgr.status().recovery_required);
    assert_eq!(fresh_mgr.status().anchor_protection_mode, "os_vault_hmac");
    let checked = fresh_mgr
        .check_for_updates()
        .await
        .expect("first update check creates key and seals anchor");
    assert_eq!(checked.phase, "available");
    assert_eq!(fresh_store.keys.lock().unwrap().len(), 1);
    assert_eq!(fresh_store.floors.lock().unwrap().len(), 1);
    let persisted_after_seal: PersistedUpdateState =
        serde_json::from_str(&std::fs::read_to_string(s_fresh.join("Updates/state.json")).unwrap())
            .unwrap();
    assert!(persisted_after_seal.anchor_authenticated);

    // 2. Existing authenticated anchor with MISSING vault key (`load_key() -> Ok(None)`):
    //    MUST fail closed, MUST NOT skip HMAC verification, MUST NOT auto-replace key,
    //    MUST NOT quarantine/delete `.replay_anchor.json`, and failed recovery MUST NOT write a key
    //    or clear the locked runtime state!
    let s_miss = work.join("s_miss_key");
    let miss_store = Arc::new(ConfigurableMockTrustStore::new(
        "os_vault_hmac",
        "mock_vault",
    ));
    let m_seed = make_manager_with_store(
        &s_miss,
        &server.base_url,
        vec![("primary".to_string(), kp.pub_key)],
        vec![],
        "2.0.0",
        1,
        miss_store.clone(),
    );
    m_seed.check_for_updates().await.unwrap();
    let old_key = *miss_store.keys.lock().unwrap().values().next().unwrap();
    // Simulate vault key vanishing while vault remains online (`Ok(None)`) AND also remove floor
    // in a separate sub-case below to verify anchor_has_mac alone catches it!
    miss_store.keys.lock().unwrap().clear();
    let orig_anchor_bytes = std::fs::read(s_miss.join("Updates/.replay_anchor.json")).unwrap();
    let orig_state_bytes = std::fs::read(s_miss.join("Updates/state.json")).unwrap();

    let m_miss = make_manager_with_store(
        &s_miss,
        &server.base_url,
        vec![("primary".to_string(), kp.pub_key)],
        vec![],
        "2.0.0",
        1,
        miss_store.clone(),
    );
    let st_miss = m_miss.status();
    assert_eq!(st_miss.anchor_protection_mode, "vault_corrupted");
    assert!(st_miss.state_corrupted);
    assert!(st_miss.recovery_required);
    assert_eq!(st_miss.phase, "error");
    assert!(
        st_miss
            .trust_store_error
            .as_deref()
            .unwrap_or("")
            .to_ascii_lowercase()
            .contains("missing"),
        "expected missing-key error, got: {:?}",
        st_miss.trust_store_error
    );
    assert!(m_miss.check_operation_allowed("check for updates").is_err());
    assert!(m_miss.check_for_updates().await.is_err());
    assert!(m_miss.download_and_verify().await.is_err());
    assert!(m_miss.install_staged_update(false).is_err());
    assert!(m_miss.set_channel(UpdateChannel::Beta).is_err());
    assert!(m_miss.set_auto_check(true).is_err());
    assert!(m_miss.set_auto_check(false).is_err());
    assert!(m_miss.defer_update().is_err());
    // Vault key must NOT have been auto-replaced; on-disk anchor and state remain untouched!
    assert!(miss_store.keys.lock().unwrap().is_empty());
    assert_eq!(
        std::fs::read(s_miss.join("Updates/.replay_anchor.json")).unwrap(),
        orig_anchor_bytes
    );
    assert_eq!(
        std::fs::read(s_miss.join("Updates/state.json")).unwrap(),
        orig_state_bytes
    );

    // Invalid recovery (below floor) MUST NOT create a replacement key or clear vault_corrupted mode!
    assert!(m_miss
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("miss-bad-rec".to_string()),
            reason: "try old manifest".to_string(),
            signed_manifest_b64: Some(BASE64.encode(&env_20)),
            minimum_sequence_by_channel: {
                let mut f = HashMap::new();
                f.insert("stable".to_string(), 10u64);
                f
            },
            ..Default::default()
        })
        .is_err());
    assert!(miss_store.keys.lock().unwrap().is_empty());
    assert_eq!(m_miss.status().anchor_protection_mode, "vault_corrupted");
    assert!(m_miss.status().trust_store_error.is_some());

    // Valid authorized recovery re-keys the vault, preserves the old anchor in quarantine,
    // and keeps the replay floor >= 25!
    let rec_ok = m_miss
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("miss-ok-rec".to_string()),
            reason: "re-key after lost vault entry".to_string(),
            signed_manifest_b64: Some(BASE64.encode(&env_25)),
            ..Default::default()
        })
        .expect("authorized recovery after missing key succeeds");
    assert_eq!(rec_ok.anchor_protection_mode, "os_vault_hmac");
    assert!(!rec_ok.state_corrupted);
    assert!(!rec_ok.recovery_required);
    assert_eq!(rec_ok.recovery_generation, 1);
    let new_key = *miss_store.keys.lock().unwrap().values().next().unwrap();
    assert_ne!(new_key, old_key);
    assert!(
        rec_ok
            .quarantined_state_files
            .iter()
            .any(|n| n.starts_with(".replay_anchor.json.corrupt-")),
        "old anchor must be preserved in quarantine on re-key"
    );

    // 2b. Missing key with NO vault floor (only `.replay_anchor.json` has mac_hex) STILL fails closed!
    let s_miss_no_floor = work.join("s_miss_no_floor");
    let no_floor_store = Arc::new(ConfigurableMockTrustStore::new(
        "os_vault_hmac",
        "mock_vault",
    ));
    let m_nf_seed = make_manager_with_store(
        &s_miss_no_floor,
        &server.base_url,
        vec![("primary".to_string(), kp.pub_key)],
        vec![],
        "2.0.0",
        1,
        no_floor_store.clone(),
    );
    m_nf_seed.check_for_updates().await.unwrap();
    no_floor_store.keys.lock().unwrap().clear();
    no_floor_store.floors.lock().unwrap().clear();
    let m_nf = make_manager_with_store(
        &s_miss_no_floor,
        &server.base_url,
        vec![("primary".to_string(), kp.pub_key)],
        vec![],
        "2.0.0",
        1,
        no_floor_store.clone(),
    );
    assert_eq!(m_nf.status().anchor_protection_mode, "vault_corrupted");
    assert!(m_nf.status().state_corrupted);
    assert!(m_nf.status().recovery_required);
    assert!(no_floor_store.keys.lock().unwrap().is_empty());

    // 2c. Missing key with surviving vault floor AND existing `.recovery_ledger.json`:
    //     startup fails closed; recovery verifies ledger against OS-vault SHA-256 pin, rejects
    //     replayed ID without replacing key, rejects tampered ledger without replacing key,
    //     and accepts fresh ID with valid manifest!
    miss_store.keys.lock().unwrap().clear();
    let m_miss_ledger = make_manager_with_store(
        &s_miss,
        &server.base_url,
        vec![("primary".to_string(), kp.pub_key)],
        vec![],
        "2.0.0",
        1,
        miss_store.clone(),
    );
    assert_eq!(
        m_miss_ledger.status().anchor_protection_mode,
        "vault_corrupted"
    );
    assert!(m_miss_ledger.status().recovery_required);
    let replay_err = m_miss_ledger
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("miss-ok-rec".to_string()),
            expected_recovery_generation: Some(1),
            reason: "try reusing ID after key loss".to_string(),
            signed_manifest_b64: Some(BASE64.encode(&env_25)),
            ..Default::default()
        })
        .unwrap_err();
    assert!(replay_err.contains("already been used"));
    assert!(miss_store.keys.lock().unwrap().is_empty());

    let mut f26 = HashMap::new();
    f26.insert("stable".to_string(), 26u64);
    let rec_pinned_ok = m_miss_ledger
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("miss-fresh-after-pin".to_string()),
            expected_recovery_generation: Some(1),
            reason: "recover using vault-pinned ledger".to_string(),
            minimum_sequence_by_channel: f26,
            ..Default::default()
        })
        .expect("vault-pinned recovery succeeds");
    assert_eq!(rec_pinned_ok.recovery_generation, 2);
    assert_eq!(miss_store.keys.lock().unwrap().len(), 1);

    // 2d. Missing key AND NO vault floor AND existing authenticated `.recovery_ledger.json`:
    //     recovery MUST fail closed because ledger cannot be authenticated without key or vault pin!
    miss_store.keys.lock().unwrap().clear();
    miss_store.floors.lock().unwrap().clear();
    let m_unpinned = make_manager_with_store(
        &s_miss,
        &server.base_url,
        vec![("primary".to_string(), kp.pub_key)],
        vec![],
        "2.0.0",
        1,
        miss_store.clone(),
    );
    assert!(m_unpinned.status().recovery_required);
    let mut f27 = HashMap::new();
    f27.insert("stable".to_string(), 27u64);
    let unpinned_err = m_unpinned
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("unpinned-attempt".to_string()),
            reason: "must fail without key or pin".to_string(),
            minimum_sequence_by_channel: f27,
            ..Default::default()
        })
        .unwrap_err();
    assert!(
        unpinned_err
            .to_ascii_lowercase()
            .contains("cannot be authenticated"),
        "expected unauthenticated ledger refusal, got: {unpinned_err}"
    );
    assert!(miss_store.keys.lock().unwrap().is_empty());

    // 3. Unavailable vault after initialization: MUST block ALL operations (including
    //    check_operation_allowed and staged_ready = false) AND MUST NOT mutate state.json on disk!
    let s_unavail = work.join("s_unavail");
    let unavail_store = Arc::new(ConfigurableMockTrustStore::new(
        "os_vault_hmac",
        "mock_vault",
    ));
    let m_u_seed = make_manager_with_store(
        &s_unavail,
        &server.base_url,
        vec![("primary".to_string(), kp.pub_key)],
        vec![],
        "2.0.0",
        1,
        unavail_store.clone(),
    );
    m_u_seed.check_for_updates().await.unwrap();
    let state_before_unavail =
        std::fs::read_to_string(s_unavail.join("Updates/state.json")).unwrap();
    let anchor_before_unavail =
        std::fs::read_to_string(s_unavail.join("Updates/.replay_anchor.json")).unwrap();
    *unavail_store.load_key_err.lock().unwrap() = Some("OS keyring locked".to_string());
    let m_u_locked = make_manager_with_store(
        &s_unavail,
        &server.base_url,
        vec![("primary".to_string(), kp.pub_key)],
        vec![],
        "2.0.0",
        1,
        unavail_store.clone(),
    );
    assert_eq!(
        m_u_locked.status().anchor_protection_mode,
        "unauthenticated_local"
    );
    assert!(!m_u_locked.status().staged_ready);
    assert_eq!(m_u_locked.status().phase, "error");
    assert!(m_u_locked
        .set_channel(UpdateChannel::Beta)
        .unwrap_err()
        .contains("Refusing to downgrade"));
    assert!(m_u_locked
        .check_operation_allowed("check for updates")
        .is_err());
    assert!(m_u_locked.check_for_updates().await.is_err());
    // state.json and .replay_anchor.json MUST remain untouched (not overwritten or quarantined)!
    assert_eq!(
        std::fs::read_to_string(s_unavail.join("Updates/state.json")).unwrap(),
        state_before_unavail
    );
    assert_eq!(
        std::fs::read_to_string(s_unavail.join("Updates/.replay_anchor.json")).unwrap(),
        anchor_before_unavail
    );
    // Unlocking the vault restores normal operation seamlessly without spurious corruption.
    *unavail_store.load_key_err.lock().unwrap() = None;
    let m_u_restored = make_manager_with_store(
        &s_unavail,
        &server.base_url,
        vec![("primary".to_string(), kp.pub_key)],
        vec![],
        "2.0.0",
        1,
        unavail_store,
    );
    assert!(!m_u_restored.status().state_corrupted);
    assert!(!m_u_restored.status().recovery_required);
    assert_eq!(
        m_u_restored.status().anchor_protection_mode,
        "os_vault_hmac"
    );

    let _ = std::fs::remove_dir_all(&work);
}

#[tokio::test]
async fn ota_remediation_replay_malformed_version_ledger_and_crash_reconciliation() {
    let work = temp_dir("remed-replay-crash");
    let kp = generate_ephemeral_keypair(&work, "primary");
    let assets_dir = work.join("assets");
    std::fs::create_dir_all(&assets_dir).unwrap();
    let asset_name = "CelestialMail-Setup-2.2.0.exe";
    std::fs::write(assets_dir.join(asset_name), b"replay-installer-bytes").unwrap();
    let now_ms = chrono::Utc::now().timestamp_millis();

    let routes = Arc::new(tokio::sync::RwLock::new(HashMap::new()));
    let server = start_mock_server(routes.clone(), false, "\"rep\"", false).await;
    let env_20 = sign_manifest(
        &kp.priv_pem_path,
        "stable",
        "2.1.0",
        2,
        20,
        "primary",
        &format!("{}/releases", server.base_url),
        &assets_dir,
        &work.join("m20.json"),
        now_ms,
        30,
        None,
    );
    routes
        .write()
        .await
        .insert("/updates/stable.json".to_string(), env_20.clone());

    // 1. Malformed `last_seen_version` MUST fail closed in `verify_and_decode_manifest_ctx`!
    let keys = vec![("primary".to_string(), kp.pub_key)];
    let bad_last_ver_ctx = ManifestValidationContext {
        expected_channel: UpdateChannel::Stable,
        trusted_keys: &keys,
        revoked_key_ids: &[],
        installed_version: "2.0.0",
        installed_build: 1,
        installed_engine_version: "0.1.0",
        last_seen_sequence: 20,
        last_seen_version: Some("not-a-semver"),
        last_seen_build: Some(2),
        now_ms,
        allow_insecure_loopback: true,
        require_asset_signature: false,
    };
    assert!(
        verify_and_decode_manifest_ctx(&env_20, &bad_last_ver_ctx)
            .unwrap_err()
            .to_ascii_lowercase()
            .contains("malformed"),
        "malformed last_seen_version must fail closed"
    );

    // 2. Malformed version data in `state.json` (same sequence = 20, version = "garbage") MUST fail closed!
    let s_mal_ver = work.join("s_mal_ver");
    let store_mal = Arc::new(ConfigurableMockTrustStore::new(
        "os_vault_hmac",
        "mock_vault",
    ));
    let m_mv_seed = make_manager_with_store(
        &s_mal_ver,
        &server.base_url,
        keys.clone(),
        vec![],
        "2.0.0",
        1,
        store_mal.clone(),
    );
    m_mv_seed.check_for_updates().await.unwrap();
    let mut bad_state: PersistedUpdateState = serde_json::from_str(
        &std::fs::read_to_string(s_mal_ver.join("Updates/state.json")).unwrap(),
    )
    .unwrap();
    bad_state
        .last_version_by_channel
        .insert("stable".to_string(), "not-a-semver".to_string());
    std::fs::write(
        s_mal_ver.join("Updates/state.json"),
        serde_json::to_string_pretty(&bad_state).unwrap(),
    )
    .unwrap();
    let m_mv = make_manager_with_store(
        &s_mal_ver,
        &server.base_url,
        keys.clone(),
        vec![],
        "2.0.0",
        1,
        store_mal.clone(),
    );
    assert!(m_mv.status().state_corrupted);
    assert!(m_mv.status().recovery_required);
    assert!(
        m_mv.status()
            .last_error
            .as_deref()
            .unwrap_or("")
            .to_ascii_lowercase()
            .contains("malformed"),
        "expected malformed version diagnostic, got: {:?}",
        m_mv.status().last_error
    );

    // 3. Recovery ledger with invalid HMAC, recovery count regression, generation regression,
    //    stripped/altered `consumed_recovery_ledger_sha256`, and duplicate canonical channel alias!
    let s_reg = work.join("s_regressions");
    let store_reg = Arc::new(ConfigurableMockTrustStore::new(
        "os_vault_hmac",
        "mock_vault",
    ));
    std::fs::create_dir_all(s_reg.join("Updates")).unwrap();
    std::fs::write(s_reg.join("Updates/state.json"), "{corrupt").unwrap();
    let m_reg = make_manager_with_store(
        &s_reg,
        &server.base_url,
        keys.clone(),
        vec![],
        "2.0.0",
        1,
        store_reg.clone(),
    );
    // Duplicate canonical channel alias (`dev` + `nightly`) rejected!
    let mut dup_ch = HashMap::new();
    dup_ch.insert("dev".to_string(), 10u64);
    dup_ch.insert("nightly".to_string(), 10u64);
    dup_ch.insert("stable".to_string(), 10u64);
    assert!(m_reg
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("dup-ch-1".to_string()),
            reason: "dup channel alias".to_string(),
            minimum_sequence_by_channel: dup_ch,
            ..Default::default()
        })
        .unwrap_err()
        .contains("Duplicate canonical channel"));

    // Perform one legitimate recovery so ledger, count=1, generation=1, and ledger_sha256 exist.
    let mut f1 = HashMap::new();
    f1.insert("stable".to_string(), 20u64);
    m_reg
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("reg-ok-1".to_string()),
            reason: "initial valid recovery".to_string(),
            minimum_sequence_by_channel: f1,
            ..Default::default()
        })
        .unwrap();
    let clean_state_json = std::fs::read_to_string(s_reg.join("Updates/state.json")).unwrap();
    let clean_ledger_json =
        std::fs::read_to_string(s_reg.join("Updates/.recovery_ledger.json")).unwrap();

    // 3a. Recovery generation regression in state.json (1 -> 0).
    let mut gen_reg: PersistedUpdateState = serde_json::from_str(&clean_state_json).unwrap();
    gen_reg.recovery_generation = 0;
    std::fs::write(
        s_reg.join("Updates/state.json"),
        serde_json::to_string_pretty(&gen_reg).unwrap(),
    )
    .unwrap();
    let m_gen_reg = make_manager_with_store(
        &s_reg,
        &server.base_url,
        keys.clone(),
        vec![],
        "2.0.0",
        1,
        store_reg.clone(),
    );
    assert!(m_gen_reg.status().state_corrupted);
    assert!(m_gen_reg
        .status()
        .last_error
        .as_deref()
        .unwrap_or("")
        .contains("Recovery generation regression"));

    // 3b. Recovery count regression in state.json (1 -> 0).
    let mut cnt_reg: PersistedUpdateState = serde_json::from_str(&clean_state_json).unwrap();
    cnt_reg.consumed_recovery_count = 0;
    std::fs::write(
        s_reg.join("Updates/state.json"),
        serde_json::to_string_pretty(&cnt_reg).unwrap(),
    )
    .unwrap();
    let m_cnt_reg = make_manager_with_store(
        &s_reg,
        &server.base_url,
        keys.clone(),
        vec![],
        "2.0.0",
        1,
        store_reg.clone(),
    );
    assert!(m_cnt_reg.status().state_corrupted);
    assert!(m_cnt_reg
        .status()
        .last_error
        .as_deref()
        .unwrap_or("")
        .contains("Recovery ledger count regression"));

    // 3c. Altered/stripped `consumed_recovery_ledger_sha256` at equal count (1).
    let mut sha_reg: PersistedUpdateState = serde_json::from_str(&clean_state_json).unwrap();
    sha_reg.consumed_recovery_ledger_sha256 = Some("f".repeat(64));
    std::fs::write(
        s_reg.join("Updates/state.json"),
        serde_json::to_string_pretty(&sha_reg).unwrap(),
    )
    .unwrap();
    let m_sha_reg = make_manager_with_store(
        &s_reg,
        &server.base_url,
        keys.clone(),
        vec![],
        "2.0.0",
        1,
        store_reg.clone(),
    );
    assert!(m_sha_reg.status().state_corrupted);
    assert!(m_sha_reg
        .status()
        .last_error
        .as_deref()
        .unwrap_or("")
        .contains("digest mismatch"));

    // Restore clean state.json and test 3d. Recovery ledger with invalid HMAC (same payload bytes length? altered MAC tag).
    std::fs::write(s_reg.join("Updates/state.json"), &clean_state_json).unwrap();
    let mut bad_ledger_env: serde_json::Value = serde_json::from_str(&clean_ledger_json).unwrap();
    bad_ledger_env["mac_hex"] = serde_json::json!("0".repeat(64));
    std::fs::write(
        s_reg.join("Updates/.recovery_ledger.json"),
        serde_json::to_string_pretty(&bad_ledger_env).unwrap(),
    )
    .unwrap();
    let m_bad_mac = make_manager_with_store(
        &s_reg,
        &server.base_url,
        keys.clone(),
        vec![],
        "2.0.0",
        1,
        store_reg.clone(),
    );
    assert!(m_bad_mac.status().state_corrupted);
    assert!(m_bad_mac.status().recovery_required);

    // 4. Interrupted normal persistence: crash right after writing HMAC-authenticated `.replay_anchor.json`
    //    (seq=25) before updating OS vault floor (still seq=20) reconciles vault floor UPWARD on startup
    //    without false lockout or downgrade!
    let s_crash = work.join("s_crash_sync");
    let store_crash = Arc::new(ConfigurableMockTrustStore::new(
        "os_vault_hmac",
        "mock_vault",
    ));
    let m_c_seed = make_manager_with_store(
        &s_crash,
        &server.base_url,
        keys.clone(),
        vec![],
        "2.0.0",
        1,
        store_crash.clone(),
    );
    m_c_seed.check_for_updates().await.unwrap();
    let floor_at_20 = store_crash
        .floors
        .lock()
        .unwrap()
        .values()
        .next()
        .cloned()
        .unwrap();
    let vf_at_20 = celestial_mail_engine::updates::recovery_protocol::VaultFloorV2::decode_compact(
        &floor_at_20,
    )
    .expect("vault floor must be compact cvf2:");
    assert_eq!(vf_at_20.committed_channels["stable"].seq, 20);

    // Simulate store_floor failure during update to seq=25.
    let env_25 = sign_manifest(
        &kp.priv_pem_path,
        "stable",
        "2.2.0",
        3,
        25,
        "primary",
        &format!("{}/releases", server.base_url),
        &assets_dir,
        &work.join("c25.json"),
        now_ms,
        30,
        None,
    );
    routes
        .write()
        .await
        .insert("/updates/stable.json".to_string(), env_25);
    *store_crash.store_floor_err.lock().unwrap() =
        Some("simulated power loss before vault floor update".to_string());
    assert!(m_c_seed.check_for_updates().await.is_err());
    *store_crash.store_floor_err.lock().unwrap() = None;

    // Vault floor is still 20 while authenticated anchor & state reached 25.
    let floor_before_restart = store_crash
        .floors
        .lock()
        .unwrap()
        .values()
        .next()
        .cloned()
        .unwrap();
    let vf_before_restart =
        celestial_mail_engine::updates::recovery_protocol::VaultFloorV2::decode_compact(
            &floor_before_restart,
        )
        .unwrap();
    assert_eq!(vf_before_restart.committed_channels["stable"].seq, 20);

    // Restart reconciles OS vault floor monotonically upward to 25 with no false corruption lock!
    let m_c_restarted = make_manager_with_store(
        &s_crash,
        &server.base_url,
        keys.clone(),
        vec![],
        "2.0.0",
        1,
        store_crash.clone(),
    );
    assert!(!m_c_restarted.status().state_corrupted);
    assert!(!m_c_restarted.status().recovery_required);
    let floor_after_restart = store_crash
        .floors
        .lock()
        .unwrap()
        .values()
        .next()
        .cloned()
        .unwrap();
    let vf_after_restart =
        celestial_mail_engine::updates::recovery_protocol::VaultFloorV2::decode_compact(
            &floor_after_restart,
        )
        .unwrap();
    assert_eq!(
        vf_after_restart.committed_channels["stable"].seq, 25,
        "expected vault floor reconciled upward to 25, got: {vf_after_restart:?}"
    );

    // 5. Re-verifying version/build regression at equal sequence in state.json (build 3 -> 2).
    let mut build_reg: PersistedUpdateState =
        serde_json::from_str(&std::fs::read_to_string(s_crash.join("Updates/state.json")).unwrap())
            .unwrap();
    build_reg
        .last_build_by_channel
        .insert("stable".to_string(), 2);
    std::fs::write(
        s_crash.join("Updates/state.json"),
        serde_json::to_string_pretty(&build_reg).unwrap(),
    )
    .unwrap();
    let m_build_reg = make_manager_with_store(
        &s_crash,
        &server.base_url,
        keys,
        vec![],
        "2.0.0",
        1,
        store_crash,
    );
    assert!(m_build_reg.status().state_corrupted);
    assert!(m_build_reg
        .status()
        .last_error
        .as_deref()
        .unwrap_or("")
        .contains("version/build regression"));

    let _ = std::fs::remove_dir_all(&work);
}

#[test]
fn h2_p1_p2_generation_invariant_and_double_crash_keyless_finalization() {
    use celestial_mail_engine::updates::recovery_protocol::{
        compute_recovery_id_hash, compute_vault_key_id, verify_recovery_ledger_v2_bytes, AuthState,
        PendingTxState, VaultFloorV2, VaultKeyState,
    };

    let work = temp_dir("h2-p1-p2");
    let storage = work.join("storage");
    let updates_dir = storage.join("Updates");
    std::fs::create_dir_all(&updates_dir).unwrap();
    let store = Arc::new(ConfigurableMockTrustStore::new(
        "os_vault_hmac",
        "mock_vault",
    ));

    // Seed initial corrupted state and run 5 real recoveries (L5, count=5, gen=5), then bump
    // committed_recovery_generation to 10 via VaultFloorV2 (simulating exact Section 3.4 setup:
    // committed_gen=10, committed_count=5, committed_ledger=L5, original key K0 missing!).
    std::fs::write(updates_dir.join("state.json"), "{corrupt").unwrap();
    let mgr0 = make_manager_with_store(
        &storage,
        "https://example.com",
        vec![],
        vec![],
        "2.0.0",
        1,
        store.clone(),
    );
    for i in 1u64..=5 {
        let mut f = HashMap::new();
        f.insert("stable".to_string(), i * 10);
        mgr0.authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some(format!("seed-rec-{i}")),
            reason: format!("seed {i}"),
            minimum_sequence_by_channel: f,
            ..Default::default()
        })
        .unwrap();
    }
    let k0 = *store.keys.lock().unwrap().values().next().unwrap();
    let k0_id = compute_vault_key_id(&k0);
    let ns = store.floors.lock().unwrap().keys().next().cloned().unwrap();
    // Bump committed_recovery_generation from 5 to 10 while keeping count=5 and L5 exact!
    let mut vf_10 =
        VaultFloorV2::decode_compact(store.floors.lock().unwrap().get(&ns).unwrap()).unwrap();
    assert_eq!(vf_10.committed_consumed_recovery_count, 5);
    vf_10.committed_recovery_generation = 10;
    // Also update L5's last entry generation to 10 (keeping valid hash chain + HMAC with K0).
    let l5_path = updates_dir.join(".recovery_ledger.json");
    let raw_l5 = std::fs::read(&l5_path).unwrap();
    let verified_l5 = verify_recovery_ledger_v2_bytes(
        &raw_l5,
        Some(&k0),
        Some(&k0_id),
        None,
        None,
        false,
        Some(5),
        5,
        Some(5),
    )
    .unwrap();
    let mut l5 = verified_l5.ledger;
    l5.entries.last_mut().unwrap().generation = 10;
    let sealed_l5 = celestial_mail_engine::updates::recovery_protocol::seal_recovery_ledger_v2(
        &l5,
        AuthState::HmacBound,
        Some(&k0),
    )
    .unwrap();
    std::fs::write(&l5_path, &sealed_l5.env_bytes).unwrap();
    vf_10.committed_ledger_env_sha256 = Some(sealed_l5.env_sha256);
    vf_10.committed_ledger_payload_sha256 = Some(sealed_l5.payload_sha256);
    store
        .floors
        .lock()
        .unwrap()
        .insert(ns.clone(), vf_10.encode_compact().unwrap());

    // Original key K0 disappears!
    store.keys.lock().unwrap().clear();

    let mgr_k0_lost = make_manager_with_store(
        &storage,
        "https://example.com",
        vec![],
        vec![],
        "2.0.0",
        1,
        store.clone(),
    );
    assert!(mgr_k0_lost.status().recovery_required);
    assert_eq!(
        mgr_k0_lost.status().anchor_protection_mode,
        "vault_corrupted"
    );

    // P1 authorization A arrives, but store_key fails -> K1 generated in memory, NEVER stored!
    *store.store_key_err.lock().unwrap() = Some("simulated crash before persisting K1".to_string());
    let mut f_p1 = HashMap::new();
    f_p1.insert("stable".to_string(), 60u64);
    let p1_err = mgr_k0_lost
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("auth-A".to_string()),
            expected_recovery_generation: Some(10),
            reason: "P1 recovery attempt".to_string(),
            minimum_sequence_by_channel: f_p1,
            ..Default::default()
        })
        .unwrap_err();
    assert!(p1_err.contains("remains consumed"));
    *store.store_key_err.lock().unwrap() = None;

    // Inspect vault: P1 is durably Prepared at target_gen=11, target_count=6, committed still 10/5!
    assert!(store.keys.lock().unwrap().is_empty());
    let vf_p1 =
        VaultFloorV2::decode_compact(store.floors.lock().unwrap().get(&ns).unwrap()).unwrap();
    assert_eq!(vf_p1.committed_recovery_generation, 10);
    assert_eq!(vf_p1.committed_consumed_recovery_count, 5);
    assert_eq!(vf_p1.key_state, VaultKeyState::MissingConfirmed);
    assert_eq!(vf_p1.committed_key_id, Some(k0_id));
    let tx1 = vf_p1.pending_tx.as_ref().expect("P1 must remain pending");
    assert_eq!(tx1.state, PendingTxState::Prepared);
    assert_eq!(tx1.target_gen, 11);
    assert_eq!(tx1.target_count, 6);
    assert_eq!(tx1.delta.active_seq, Some(60));
    let k1_id = tx1.target_key_id.expect("P1 recorded K1 id");

    // Restart after crash!
    let mgr_after_p1 = make_manager_with_store(
        &storage,
        "https://example.com",
        vec![],
        vec![],
        "2.0.0",
        1,
        store.clone(),
    );
    let st_p1 = mgr_after_p1.status();
    assert!(st_p1.state_corrupted);
    assert!(st_p1.recovery_required);
    assert_eq!(st_p1.pending_recovery_state.as_deref(), Some("prepared"));
    assert_eq!(st_p1.pending_recovery_target_generation, Some(11));

    // Replaying auth-A MUST be rejected while P1 is pending!
    let mut f_p2 = HashMap::new();
    f_p2.insert("stable".to_string(), 65u64);
    assert!(mgr_after_p1
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("auth-A".to_string()),
            reason: "try replaying A".to_string(),
            minimum_sequence_by_channel: f_p2.clone(),
            ..Default::default()
        })
        .unwrap_err()
        .contains("already been used"));

    // Old key K0 reappearing during incompatible pending re-key MUST fail closed!
    store.keys.lock().unwrap().insert(ns.clone(), k0);
    let old_k_err = mgr_after_p1
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("auth-B-oldk".to_string()),
            reason: "old key reappeared".to_string(),
            minimum_sequence_by_channel: f_p2.clone(),
            ..Default::default()
        })
        .unwrap_err();
    assert!(
        old_k_err.to_ascii_lowercase().contains("old os vault key"),
        "expected old-key reappearance rejection, got: {old_k_err}"
    );

    // Substituted rogue key MUST fail closed!
    store.keys.lock().unwrap().insert(ns.clone(), [0xEEu8; 32]);
    let rogue_err = mgr_after_p1
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("auth-B-rogue".to_string()),
            reason: "substituted key".to_string(),
            minimum_sequence_by_channel: f_p2.clone(),
            ..Default::default()
        })
        .unwrap_err();
    assert!(
        rogue_err.to_ascii_lowercase().contains("substituted"),
        "expected key substitution rejection, got: {rogue_err}"
    );
    store.keys.lock().unwrap().clear();

    // Double-crash test: fresh auth-B finalizes P1 as keyless (11/6), prepares P2 (12/7),
    // and crashes at store_key(K2) -> vault holds P2 in Prepared at 12/7!
    *store.store_key_err.lock().unwrap() = Some("simulated crash before persisting K2".to_string());
    let b_err = mgr_after_p1
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("auth-B".to_string()),
            expected_recovery_generation: Some(11),
            reason: "P2 attempt".to_string(),
            minimum_sequence_by_channel: f_p2,
            ..Default::default()
        })
        .unwrap_err();
    assert!(b_err.contains("remains consumed"));
    *store.store_key_err.lock().unwrap() = None;

    let vf_p2 =
        VaultFloorV2::decode_compact(store.floors.lock().unwrap().get(&ns).unwrap()).unwrap();
    assert_eq!(vf_p2.committed_recovery_generation, 11);
    assert_eq!(vf_p2.committed_consumed_recovery_count, 6);
    assert_eq!(vf_p2.committed_channels["stable"].seq, 60);
    assert_eq!(vf_p2.key_state, VaultKeyState::KeylessVaultPinned);
    assert!(vf_p2.committed_key_id.is_none());
    let tx2 = vf_p2.pending_tx.as_ref().expect("P2 must be pending");
    assert_eq!(tx2.target_gen, 12);
    assert_eq!(tx2.target_count, 7);
    assert_eq!(tx2.state, PendingTxState::Prepared);

    // Fresh auth-C arrives after restart: finalizes P2 as keyless (12/7), commits P3 (13/8) with K3!
    let mgr_after_p2 = make_manager_with_store(
        &storage,
        "https://example.com",
        vec![],
        vec![],
        "2.0.0",
        1,
        store.clone(),
    );
    let mut f_p3 = HashMap::new();
    f_p3.insert("stable".to_string(), 70u64);
    let snap_c = mgr_after_p2
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("auth-C".to_string()),
            expected_recovery_generation: Some(12),
            reason: "finalize P2 and complete P3".to_string(),
            minimum_sequence_by_channel: f_p3,
            ..Default::default()
        })
        .expect("fresh C must finalize P2 and complete P3");
    assert!(!snap_c.state_corrupted);
    assert!(!snap_c.recovery_required);
    assert_eq!(snap_c.recovery_generation, 13);
    assert_eq!(snap_c.anchor_protection_mode, "os_vault_hmac");
    assert!(snap_c.pending_recovery_state.is_none());

    let k3 = *store.keys.lock().unwrap().get(&ns).unwrap();
    let k3_id = compute_vault_key_id(&k3);
    assert_ne!(k3_id, k0_id);
    assert_ne!(k3_id, k1_id);

    // Verify ledger L8 (gen=13, count=8): A (gen=11, keyless), B (gen=12, keyless), C (gen=13, HmacBound K3)!
    let raw_l8 = std::fs::read(&l5_path).unwrap();
    let vf_final =
        VaultFloorV2::decode_compact(store.floors.lock().unwrap().get(&ns).unwrap()).unwrap();
    let verified_l8 = verify_recovery_ledger_v2_bytes(
        &raw_l8,
        Some(&k3),
        Some(&k3_id),
        vf_final.committed_ledger_env_sha256.as_ref(),
        vf_final.committed_ledger_payload_sha256.as_ref(),
        false,
        Some(8),
        8,
        Some(13),
    )
    .unwrap();
    let e_a = &verified_l8.ledger.entries[5];
    let e_b = &verified_l8.ledger.entries[6];
    let e_c = &verified_l8.ledger.entries[7];
    assert_eq!(e_a.id_hash, compute_recovery_id_hash("auth-A"));
    assert_eq!(e_a.generation, 11);
    assert_eq!(e_a.auth_state, AuthState::KeylessVaultPinned);
    assert!(e_a.target_key_id.is_none());
    assert_eq!(e_b.id_hash, compute_recovery_id_hash("auth-B"));
    assert_eq!(e_b.generation, 12);
    assert_eq!(e_b.auth_state, AuthState::KeylessVaultPinned);
    assert!(e_b.target_key_id.is_none());
    assert_eq!(e_c.id_hash, compute_recovery_id_hash("auth-C"));
    assert_eq!(e_c.generation, 13);
    assert_eq!(e_c.auth_state, AuthState::HmacBound);
    assert_eq!(
        e_c.target_key_id.as_deref(),
        Some(hex::encode(k3_id).as_str())
    );

    // Verify clean restart passes and A/B/C remain permanently consumed!
    let mgr_final = make_manager_with_store(
        &storage,
        "https://example.com",
        vec![],
        vec![],
        "2.0.0",
        1,
        store.clone(),
    );
    assert!(!mgr_final.status().state_corrupted);
    assert_eq!(mgr_final.status().recovery_generation, 13);
    for used in ["auth-A", "auth-B", "auth-C"] {
        let mut f = HashMap::new();
        f.insert("stable".to_string(), 80u64);
        assert!(mgr_final
            .authorize_state_recovery(&RecoveryAuthorization {
                explicit_acknowledge_quarantine: true,
                authorization_id: Some(used.to_string()),
                reason: "replay check".to_string(),
                minimum_sequence_by_channel: f,
                ..Default::default()
            })
            .unwrap_err()
            .contains("already been used"));
    }

    let _ = std::fs::remove_dir_all(&work);
}

#[test]
fn h2_staging_disambiguation_situations_a_b_and_all_intermediate_crash_points() {
    use celestial_mail_engine::updates::recovery_protocol::{PendingTxState, VaultFloorV2};

    // Helper: creates a base install with 1 committed recovery (gen=1, count=1), then corrupts state.
    let setup = |label: &str| {
        let work = temp_dir(label);
        let storage = work.join("storage");
        let updates_dir = storage.join("Updates");
        std::fs::create_dir_all(&updates_dir).unwrap();
        let store = Arc::new(ConfigurableMockTrustStore::new(
            "os_vault_hmac",
            "mock_vault",
        ));
        std::fs::write(updates_dir.join("state.json"), "{corrupt").unwrap();
        let mgr = make_manager_with_store(
            &storage,
            "https://example.com",
            vec![],
            vec![],
            "2.0.0",
            1,
            store.clone(),
        );
        let mut f1 = HashMap::new();
        f1.insert("stable".to_string(), 10u64);
        mgr.authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("base-1".to_string()),
            reason: "base".to_string(),
            minimum_sequence_by_channel: f1,
            ..Default::default()
        })
        .unwrap();
        let ns = store.floors.lock().unwrap().keys().next().cloned().unwrap();
        (work, storage, updates_dir, store, ns)
    };

    // 1. Situation A (LedgerStaged, rename NOT occurred) AND deleted `.staged` recovery!
    {
        let (work, storage, updates_dir, store, ns) = setup("h2-sit-a");
        let mgr = make_manager_with_store(
            &storage,
            "https://example.com",
            vec![],
            vec![],
            "2.0.0",
            1,
            store.clone(),
        );
        // NormalRecovery calls: #1 Prepared, #2 LedgerStaged, #3 LedgerPromoted, #4 VaultCommitted, #5 Clear.
        // Fail on #3 (LedgerPromoted) right after rename -> actually let's test Situation A directly
        // by rolling active back to L_prev while keeping `.staged` present (rename did NOT occur)!
        let l1_bytes = std::fs::read(updates_dir.join(".recovery_ledger.json")).unwrap();
        store.reset_store_floor_counter_and_fail_on(Some(3), Some("crash after staging"));
        let mut f2 = HashMap::new();
        f2.insert("stable".to_string(), 15u64);
        assert!(mgr
            .authorize_state_recovery(&RecoveryAuthorization {
                explicit_acknowledge_quarantine: true,
                authorization_id: Some("sit-a-id".to_string()),
                reason: "sit a".to_string(),
                minimum_sequence_by_channel: f2.clone(),
                ..Default::default()
            })
            .is_err());
        store.reset_store_floor_counter_and_fail_on(None, None);

        // Save L2 bytes as `.staged` and restore L1 as active, set vault state back to LedgerStaged!
        let l2_bytes = std::fs::read(updates_dir.join(".recovery_ledger.json")).unwrap();
        std::fs::write(updates_dir.join(".recovery_ledger.json.staged"), &l2_bytes).unwrap();
        std::fs::write(updates_dir.join(".recovery_ledger.json"), &l1_bytes).unwrap();
        let mut vf =
            VaultFloorV2::decode_compact(store.floors.lock().unwrap().get(&ns).unwrap()).unwrap();
        vf.pending_tx.as_mut().unwrap().state = PendingTxState::LedgerStaged;
        store
            .floors
            .lock()
            .unwrap()
            .insert(ns.clone(), vf.encode_compact().unwrap());

        // Delete `.staged` too to prove deterministic reconstruction from L1 + PendingTx works!
        std::fs::remove_file(updates_dir.join(".recovery_ledger.json.staged")).unwrap();
        let mgr_r = make_manager_with_store(
            &storage,
            "https://example.com",
            vec![],
            vec![],
            "2.0.0",
            1,
            store.clone(),
        );
        assert_eq!(
            mgr_r.status().pending_recovery_state.as_deref(),
            Some("ledger_staged")
        );
        let mut f3 = HashMap::new();
        f3.insert("stable".to_string(), 20u64);
        let snap = mgr_r
            .authorize_state_recovery(&RecoveryAuthorization {
                explicit_acknowledge_quarantine: true,
                authorization_id: Some("after-sit-a".to_string()),
                reason: "finalize sit A and run next".to_string(),
                minimum_sequence_by_channel: f3,
                ..Default::default()
            })
            .expect("Situation A with missing .staged reconstructs and completes cleanly");
        assert_eq!(snap.recovery_generation, 3);
        assert!(!snap.state_corrupted);
        let _ = std::fs::remove_dir_all(&work);
    }

    // 2. Situation B (LedgerStaged in vault, rename DID occur before crash; `.staged` gone!)
    {
        let (work, storage, updates_dir, store, ns) = setup("h2-sit-b");
        let mgr = make_manager_with_store(
            &storage,
            "https://example.com",
            vec![],
            vec![],
            "2.0.0",
            1,
            store.clone(),
        );
        store.reset_store_floor_counter_and_fail_on(Some(3), Some("crash after rename"));
        let mut f2 = HashMap::new();
        f2.insert("stable".to_string(), 15u64);
        assert!(mgr
            .authorize_state_recovery(&RecoveryAuthorization {
                explicit_acknowledge_quarantine: true,
                authorization_id: Some("sit-b-id".to_string()),
                reason: "sit b".to_string(),
                minimum_sequence_by_channel: f2,
                ..Default::default()
            })
            .is_err());
        store.reset_store_floor_counter_and_fail_on(None, None);
        assert!(!updates_dir.join(".recovery_ledger.json.staged").exists());
        let vf =
            VaultFloorV2::decode_compact(store.floors.lock().unwrap().get(&ns).unwrap()).unwrap();
        assert_eq!(
            vf.pending_tx.as_ref().unwrap().state,
            PendingTxState::LedgerStaged
        );

        let mgr_r = make_manager_with_store(
            &storage,
            "https://example.com",
            vec![],
            vec![],
            "2.0.0",
            1,
            store.clone(),
        );
        let mut f3 = HashMap::new();
        f3.insert("stable".to_string(), 20u64);
        let snap = mgr_r
            .authorize_state_recovery(&RecoveryAuthorization {
                explicit_acknowledge_quarantine: true,
                authorization_id: Some("after-sit-b".to_string()),
                reason: "finalize sit B and run next".to_string(),
                minimum_sequence_by_channel: f3,
                ..Default::default()
            })
            .expect("Situation B completes cleanly");
        assert_eq!(snap.recovery_generation, 3);
        let _ = std::fs::remove_dir_all(&work);
    }

    // 3. VaultCommitted crash (call #5 = clearing pending_tx fails) -> startup auto-finishes sync!
    {
        let (work, storage, _updates_dir, store, ns) = setup("h2-vault-committed");
        let mgr = make_manager_with_store(
            &storage,
            "https://example.com",
            vec![],
            vec![],
            "2.0.0",
            1,
            store.clone(),
        );
        store.reset_store_floor_counter_and_fail_on(
            Some(5),
            Some("crash before clearing pending_tx"),
        );
        let mut f2 = HashMap::new();
        f2.insert("stable".to_string(), 15u64);
        assert!(mgr
            .authorize_state_recovery(&RecoveryAuthorization {
                explicit_acknowledge_quarantine: true,
                authorization_id: Some("vc-id".to_string()),
                reason: "vc".to_string(),
                minimum_sequence_by_channel: f2,
                ..Default::default()
            })
            .is_err());
        store.reset_store_floor_counter_and_fail_on(None, None);
        let vf_before =
            VaultFloorV2::decode_compact(store.floors.lock().unwrap().get(&ns).unwrap()).unwrap();
        assert_eq!(
            vf_before.pending_tx.as_ref().unwrap().state,
            PendingTxState::VaultCommitted
        );

        let mgr_restarted = make_manager_with_store(
            &storage,
            "https://example.com",
            vec![],
            vec![],
            "2.0.0",
            1,
            store.clone(),
        );
        assert!(!mgr_restarted.status().state_corrupted);
        assert!(!mgr_restarted.status().recovery_required);
        assert_eq!(mgr_restarted.status().recovery_generation, 2);
        let vf_after =
            VaultFloorV2::decode_compact(store.floors.lock().unwrap().get(&ns).unwrap()).unwrap();
        assert!(vf_after.pending_tx.is_none());
        let _ = std::fs::remove_dir_all(&work);
    }

    // 4. Reverted active ledger while vault says LedgerPromoted MUST fail closed & preserve `.staged`!
    {
        let (work, storage, updates_dir, store, ns) = setup("h2-promoted-tamper");
        let l1_bytes = std::fs::read(updates_dir.join(".recovery_ledger.json")).unwrap();
        let mgr = make_manager_with_store(
            &storage,
            "https://example.com",
            vec![],
            vec![],
            "2.0.0",
            1,
            store.clone(),
        );
        store.reset_store_floor_counter_and_fail_on(Some(4), Some("crash at VaultCommitted"));
        let mut f2 = HashMap::new();
        f2.insert("stable".to_string(), 15u64);
        assert!(mgr
            .authorize_state_recovery(&RecoveryAuthorization {
                explicit_acknowledge_quarantine: true,
                authorization_id: Some("lp-id".to_string()),
                reason: "lp".to_string(),
                minimum_sequence_by_channel: f2,
                ..Default::default()
            })
            .is_err());
        store.reset_store_floor_counter_and_fail_on(None, None);
        let l2_bytes = std::fs::read(updates_dir.join(".recovery_ledger.json")).unwrap();
        std::fs::write(updates_dir.join(".recovery_ledger.json.staged"), &l2_bytes).unwrap();
        std::fs::write(updates_dir.join(".recovery_ledger.json"), &l1_bytes).unwrap();
        let vf =
            VaultFloorV2::decode_compact(store.floors.lock().unwrap().get(&ns).unwrap()).unwrap();
        assert_eq!(
            vf.pending_tx.as_ref().unwrap().state,
            PendingTxState::LedgerPromoted
        );
        let mgr_r = make_manager_with_store(
            &storage,
            "https://example.com",
            vec![],
            vec![],
            "2.0.0",
            1,
            store,
        );
        let mut f3 = HashMap::new();
        f3.insert("stable".to_string(), 20u64);
        assert!(mgr_r
            .authorize_state_recovery(&RecoveryAuthorization {
                explicit_acknowledge_quarantine: true,
                authorization_id: Some("after-lp-tamper".to_string()),
                reason: "must fail".to_string(),
                minimum_sequence_by_channel: f3,
                ..Default::default()
            })
            .is_err());
        assert!(
            updates_dir.join(".recovery_ledger.json.staged").exists(),
            ".staged must not be deleted while vault references it"
        );
        let _ = std::fs::remove_dir_all(&work);
    }
}

#[test]
fn h3_legacy_v1_to_v2_migrations_and_downgrade_latch() {
    use celestial_mail_engine::updates::crypto::{hmac_sha256_hex, sha256_bytes};
    use celestial_mail_engine::updates::recovery_protocol::{
        compute_recovery_id_hash, verify_recovery_ledger_v2_bytes, AuthState, MigrationOrigin,
        VaultFloorV2,
    };

    let ns_for = |updates_dir: &Path| {
        let norm =
            celestial_mail_engine::updates::cross_process_lock::canonicalize_for_lock_identity(
                updates_dir,
            );
        hex::encode(&sha256_bytes(norm.as_bytes())[..8])
    };

    let make_v1_ledger_env = |id: &str, key: Option<&[u8; 32]>| -> Vec<u8> {
        let payload = serde_json::json!({
            "entries": [{
                "id_hash": compute_recovery_id_hash(id),
                "generation": 1,
                "channel": "stable",
                "mode": "external_trusted_floor",
                "binding_hash": "ab".repeat(32),
                "committed_at_ms": 1000
            }]
        });
        let b64 = BASE64.encode(serde_json::to_string(&payload).unwrap().as_bytes());
        let mac = key.map(|k| hmac_sha256_hex(k, b64.as_bytes()).unwrap());
        serde_json::to_vec_pretty(&serde_json::json!({
            "format": "celestial-recovery-ledger-v1",
            "payload_b64": b64,
            "mac_hex": mac
        }))
        .unwrap()
    };

    let make_v1_anchor_env = |seq: u64, ledger_sha: &str, key: Option<&[u8; 32]>| -> Vec<u8> {
        let payload = serde_json::json!({
            "last_sequence_by_channel": { "stable": seq },
            "last_version_by_channel": { "stable": "2.1.0" },
            "last_build_by_channel": { "stable": 2 },
            "recovery_generation": 1,
            "consumed_recovery_count": 1,
            "consumed_recovery_ledger_sha256": ledger_sha,
            "consumed_recovery_ids": ["legacy-v1-id"],
            "updated_at_ms": 1000
        });
        let b64 = BASE64.encode(serde_json::to_string(&payload).unwrap().as_bytes());
        let mac = key.map(|k| hmac_sha256_hex(k, b64.as_bytes()).unwrap());
        serde_json::to_vec_pretty(&serde_json::json!({
            "format": "celestial-anchor-v1",
            "payload_b64": b64,
            "mac_hex": mac
        }))
        .unwrap()
    };

    // 1. Healthy authenticated v1 -> migrates cleanly on startup and permanently latches v2!
    {
        let work = temp_dir("h3-v1-auth");
        let storage = work.join("storage");
        let updates_dir = storage.join("Updates");
        std::fs::create_dir_all(&updates_dir).unwrap();
        let ns = ns_for(&updates_dir);
        let k0 = [0x42u8; 32];
        let l1 = make_v1_ledger_env("legacy-v1-id", Some(&k0));
        let l1_sha = hex::encode(sha256_bytes(&l1));
        let a1 = make_v1_anchor_env(20, &l1_sha, Some(&k0));
        std::fs::write(updates_dir.join(".recovery_ledger.json"), &l1).unwrap();
        std::fs::write(updates_dir.join(".replay_anchor.json"), &a1).unwrap();
        std::fs::write(
            updates_dir.join(".initialized"),
            "{\"initialized\":true,\"timestamp_ms\":1000}",
        )
        .unwrap();
        let state = PersistedUpdateState {
            last_sequence_by_channel: HashMap::from([("stable".to_string(), 20)]),
            last_version_by_channel: HashMap::from([("stable".to_string(), "2.1.0".to_string())]),
            last_build_by_channel: HashMap::from([("stable".to_string(), 2)]),
            recovery_generation: 1,
            consumed_recovery_count: 1,
            consumed_recovery_ledger_sha256: Some(l1_sha.clone()),
            consumed_recovery_ids: vec!["legacy-v1-id".to_string()],
            anchor_authenticated: true,
            ..Default::default()
        };
        std::fs::write(
            updates_dir.join("state.json"),
            serde_json::to_string_pretty(&state).unwrap(),
        )
        .unwrap();
        let store = Arc::new(ConfigurableMockTrustStore::new(
            "os_vault_hmac",
            "mock_vault",
        ));
        store.keys.lock().unwrap().insert(ns.clone(), k0);
        store.floors.lock().unwrap().insert(
            ns.clone(),
            serde_json::json!({
                "last_sequence_by_channel": { "stable": 20 },
                "last_version_by_channel": { "stable": "2.1.0" },
                "last_build_by_channel": { "stable": 2 },
                "recovery_generation": 1,
                "consumed_recovery_count": 1,
                "consumed_recovery_ledger_sha256": l1_sha,
                "updated_at_ms": 1000
            })
            .to_string(),
        );

        let mgr = make_manager_with_store(
            &storage,
            "https://example.com",
            vec![],
            vec![],
            "2.0.0",
            1,
            store.clone(),
        );
        assert!(
            !mgr.status().state_corrupted,
            "err: {:?}",
            mgr.status().last_error
        );
        assert_eq!(mgr.status().recovery_generation, 1);
        let raw_floor = store.floors.lock().unwrap().get(&ns).cloned().unwrap();
        assert!(VaultFloorV2::is_v2_encoded(&raw_floor));

        // Downgrade attempt: dropping v1 anchor back in MUST be rejected after v2 latch!
        std::fs::write(updates_dir.join(".replay_anchor.json"), &a1).unwrap();
        let mgr_dg = make_manager_with_store(
            &storage,
            "https://example.com",
            vec![],
            vec![],
            "2.0.0",
            1,
            store,
        );
        assert!(mgr_dg.status().state_corrupted);
        assert!(mgr_dg.status().recovery_required);
        let mut f2 = HashMap::new();
        f2.insert("stable".to_string(), 25u64);
        assert!(mgr_dg
            .authorize_state_recovery(&RecoveryAuthorization {
                explicit_acknowledge_quarantine: true,
                authorization_id: Some("legacy-v1-id".to_string()),
                reason: "replay migrated id".to_string(),
                minimum_sequence_by_channel: f2,
                ..Default::default()
            })
            .unwrap_err()
            .contains("already been used"));
        let _ = std::fs::remove_dir_all(&work);
    }

    // 2. Unauthenticated legacy v1 ledger (`mac_hex: None`) when OS vault becomes available:
    //    migrates cleanly without inventing HMAC for legacy entries, keeps old ID rejected!
    {
        let work = temp_dir("h3-v1-unauth");
        let storage = work.join("storage");
        let updates_dir = storage.join("Updates");
        std::fs::create_dir_all(&updates_dir).unwrap();
        let ns = ns_for(&updates_dir);
        let l1 = make_v1_ledger_env("unauth-legacy-id", None);
        let l1_sha = hex::encode(sha256_bytes(&l1));
        let a1 = make_v1_anchor_env(10, &l1_sha, None);
        std::fs::write(updates_dir.join(".recovery_ledger.json"), &l1).unwrap();
        std::fs::write(updates_dir.join(".replay_anchor.json"), &a1).unwrap();
        std::fs::write(
            updates_dir.join(".initialized"),
            "{\"initialized\":true,\"timestamp_ms\":1000}",
        )
        .unwrap();
        let state = PersistedUpdateState {
            last_sequence_by_channel: HashMap::from([("stable".to_string(), 10)]),
            last_version_by_channel: HashMap::from([("stable".to_string(), "2.1.0".to_string())]),
            last_build_by_channel: HashMap::from([("stable".to_string(), 2)]),
            recovery_generation: 1,
            consumed_recovery_count: 1,
            consumed_recovery_ledger_sha256: Some(l1_sha),
            consumed_recovery_ids: vec!["unauth-legacy-id".to_string()],
            anchor_authenticated: false,
            ..Default::default()
        };
        std::fs::write(
            updates_dir.join("state.json"),
            serde_json::to_string_pretty(&state).unwrap(),
        )
        .unwrap();
        let store = Arc::new(ConfigurableMockTrustStore::new(
            "os_vault_hmac",
            "mock_vault",
        ));
        let mgr = make_manager_with_store(
            &storage,
            "https://example.com",
            vec![],
            vec![],
            "2.0.0",
            1,
            store.clone(),
        );
        // Trigger normal persistence (e.g. switch channel) now that OS vault is available!
        let snap = mgr
            .set_channel(UpdateChannel::Beta)
            .expect("H-3 migration must succeed");
        assert!(!snap.state_corrupted);
        assert_eq!(snap.anchor_protection_mode, "os_vault_hmac");
        let new_k = *store.keys.lock().unwrap().get(&ns).unwrap();
        let l2_raw = std::fs::read(updates_dir.join(".recovery_ledger.json")).unwrap();
        let v_l2 = verify_recovery_ledger_v2_bytes(
            &l2_raw,
            Some(&new_k),
            None,
            None,
            None,
            false,
            Some(1),
            1,
            Some(1),
        )
        .unwrap();
        assert_eq!(
            v_l2.ledger.migration.as_ref().unwrap().origin,
            MigrationOrigin::UnauthenticatedLegacyV1
        );
        assert_eq!(
            v_l2.ledger.entries[0].auth_state,
            AuthState::LegacyUnauthenticated
        );
        assert!(v_l2.ledger.entries[0].target_key_id.is_none());
        let _ = std::fs::remove_dir_all(&work);
    }

    // 3. Vault-pinned legacy v1 `mac_hex: None` ledger WITH vault key missing AND WITH key present!
    for with_key in [false, true] {
        let work = temp_dir(if with_key {
            "h3-v1-pin-key"
        } else {
            "h3-v1-pin-nokey"
        });
        let storage = work.join("storage");
        let updates_dir = storage.join("Updates");
        std::fs::create_dir_all(&updates_dir).unwrap();
        let ns = ns_for(&updates_dir);
        let l1 = make_v1_ledger_env("pinned-v1-id", None);
        let l1_sha = hex::encode(sha256_bytes(&l1));
        std::fs::write(updates_dir.join(".recovery_ledger.json"), &l1).unwrap();
        let store = Arc::new(ConfigurableMockTrustStore::new(
            "os_vault_hmac",
            "mock_vault",
        ));
        if with_key {
            store.keys.lock().unwrap().insert(ns.clone(), [0x55u8; 32]);
        }
        store.floors.lock().unwrap().insert(
            ns.clone(),
            serde_json::json!({
                "last_sequence_by_channel": { "stable": 15 },
                "last_version_by_channel": { "stable": "2.1.0" },
                "last_build_by_channel": { "stable": 2 },
                "recovery_generation": 1,
                "consumed_recovery_count": 1,
                "consumed_recovery_ledger_sha256": l1_sha,
                "updated_at_ms": 1000
            })
            .to_string(),
        );
        let mgr = make_manager_with_store(
            &storage,
            "https://example.com",
            vec![],
            vec![],
            "2.0.0",
            1,
            store.clone(),
        );
        assert!(mgr.status().recovery_required);
        let mut f2 = HashMap::new();
        f2.insert("stable".to_string(), 20u64);
        // Replaying consumed v1 ID rejected!
        assert!(mgr
            .authorize_state_recovery(&RecoveryAuthorization {
                explicit_acknowledge_quarantine: true,
                authorization_id: Some("pinned-v1-id".to_string()),
                reason: "replay pinned".to_string(),
                minimum_sequence_by_channel: f2.clone(),
                ..Default::default()
            })
            .unwrap_err()
            .contains("already been used"));
        // Fresh recovery migrates preserving VaultPinned provenance and succeeds!
        let rec = mgr
            .authorize_state_recovery(&RecoveryAuthorization {
                explicit_acknowledge_quarantine: true,
                authorization_id: Some("fresh-after-v1-pin".to_string()),
                reason: "migrate and recover".to_string(),
                minimum_sequence_by_channel: f2,
                ..Default::default()
            })
            .expect("vault-pinned mac_hex:None v1 ledger must migrate cleanly");
        assert_eq!(rec.recovery_generation, 2);
        let final_k = *store.keys.lock().unwrap().get(&ns).unwrap();
        let l2_raw = std::fs::read(updates_dir.join(".recovery_ledger.json")).unwrap();
        let v_l2 = verify_recovery_ledger_v2_bytes(
            &l2_raw,
            Some(&final_k),
            None,
            None,
            None,
            false,
            Some(2),
            2,
            Some(2),
        )
        .unwrap();
        assert_eq!(
            v_l2.ledger.migration.as_ref().unwrap().origin,
            MigrationOrigin::VaultPinnedV1
        );
        assert_eq!(v_l2.ledger.entries[0].auth_state, AuthState::VaultPinned);
        assert_eq!(v_l2.ledger.entries[1].auth_state, AuthState::HmacBound);
        let _ = std::fs::remove_dir_all(&work);
    }
}

#[tokio::test]
async fn h4_m1_m2_m3_m4_bounds_build_replay_and_mid_session_install_block() {
    let work = temp_dir("h4-m1-m4");
    let kp = generate_ephemeral_keypair(&work, "keys");
    let assets_dir = work.join("assets");
    std::fs::create_dir_all(&assets_dir).unwrap();
    let asset_name = "CelestialMail-Setup-2.1.0.exe";
    let asset_bytes = vec![0x33u8; 32 * 1024];
    std::fs::write(assets_dir.join(asset_name), &asset_bytes).unwrap();
    let now_ms = chrono::Utc::now().timestamp_millis();

    let routes = Arc::new(tokio::sync::RwLock::new(HashMap::new()));
    let server = start_mock_server(routes.clone(), false, "\"m4\"", false).await;
    let env_20_b2 = sign_manifest(
        &kp.priv_pem_path,
        "stable",
        "2.1.0",
        2,
        20,
        "primary",
        &format!("{}/releases", server.base_url),
        &assets_dir,
        &work.join("m20_b2.json"),
        now_ms,
        30,
        None,
    );
    let env_25_b3 = sign_manifest(
        &kp.priv_pem_path,
        "stable",
        "2.2.0",
        3,
        25,
        "primary",
        &format!("{}/releases", server.base_url),
        &assets_dir,
        &work.join("m25_b3.json"),
        now_ms,
        30,
        None,
    );

    // M-1: verify_and_decode_manifest_ctx enforces same-seq build regression AND malformed
    // last_seen_version even when manifest.sequence > last_seen_sequence!
    let keys = vec![("primary".to_string(), kp.pub_key)];
    let build_reg_ctx = ManifestValidationContext {
        expected_channel: UpdateChannel::Stable,
        trusted_keys: &keys,
        revoked_key_ids: &[],
        installed_version: "2.0.0",
        installed_build: 1,
        installed_engine_version: "0.1.0",
        last_seen_sequence: 20,
        last_seen_version: Some("2.1.0"),
        last_seen_build: Some(3),
        now_ms,
        allow_insecure_loopback: true,
        require_asset_signature: false,
    };
    assert!(verify_and_decode_manifest_ctx(&env_20_b2, &build_reg_ctx)
        .unwrap_err()
        .contains("build 2 < 2.1.0 build 3"));

    let higher_seq_mal_ver_ctx = ManifestValidationContext {
        expected_channel: UpdateChannel::Stable,
        trusted_keys: &keys,
        revoked_key_ids: &[],
        installed_version: "2.0.0",
        installed_build: 1,
        installed_engine_version: "0.1.0",
        last_seen_sequence: 20,
        last_seen_version: Some("garbage-ver"),
        last_seen_build: Some(1),
        now_ms,
        allow_insecure_loopback: true,
        require_asset_signature: false,
    };
    assert!(
        verify_and_decode_manifest_ctx(&env_25_b3, &higher_seq_mal_ver_ctx)
            .unwrap_err()
            .to_ascii_lowercase()
            .contains("malformed")
    );

    // M-3: 64-byte ASCII SemVer accepted, 65-byte rejected!
    let ok_64 = format!("1.0.0-alpha.{}", "x".repeat(52));
    assert_eq!(ok_64.len(), 64);
    assert!(parse_semver_strict(&ok_64).is_ok());
    let bad_65 = format!("1.0.0-alpha.{}", "x".repeat(53));
    assert_eq!(bad_65.len(), 65);
    assert!(parse_semver_strict(&bad_65).is_err());

    // H-4: Recovery rejects invalid inputs with ZERO persistent side effects!
    let s_h4 = work.join("s_h4");
    let store_h4 = Arc::new(ConfigurableMockTrustStore::new(
        "os_vault_hmac",
        "mock_vault",
    ));
    std::fs::create_dir_all(s_h4.join("Updates")).unwrap();
    std::fs::write(s_h4.join("Updates/state.json"), "{corrupt").unwrap();
    let mgr_h4 = make_manager_with_store(
        &s_h4,
        &server.base_url,
        keys.clone(),
        vec![],
        "2.0.0",
        1,
        store_h4.clone(),
    );
    assert!(mgr_h4
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("h4-bad-reason".to_string()),
            reason: "bad\nreason".to_string(),
            minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 1u64)]),
            ..Default::default()
        })
        .is_err());
    assert!(mgr_h4
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("x".repeat(129)),
            reason: "too long id".to_string(),
            minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 1u64)]),
            ..Default::default()
        })
        .is_err());
    assert!(mgr_h4
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("h4-bad-ch".to_string()),
            reason: "bad channel".to_string(),
            minimum_sequence_by_channel: HashMap::from([("unknown".to_string(), 1u64)]),
            ..Default::default()
        })
        .is_err());
    assert!(store_h4.keys.lock().unwrap().is_empty());
    assert!(store_h4.floors.lock().unwrap().is_empty());

    // Bounded state.json consumed_recovery_ids (> 64 rejected on unauthenticated local recovery!).
    let s_65 = work.join("s_65");
    std::fs::create_dir_all(s_65.join("Updates")).unwrap();
    let too_many_ids: Vec<String> = (0..65).map(|i| format!("id-{i}")).collect();
    let st_65 = PersistedUpdateState {
        consumed_recovery_ids: too_many_ids,
        state_corrupted: true,
        recovery_required: true,
        ..Default::default()
    };
    std::fs::write(
        s_65.join("Updates/state.json"),
        serde_json::to_string(&st_65).unwrap(),
    )
    .unwrap();
    let mgr_65 = make_manager_with_store(
        &s_65,
        &server.base_url,
        keys.clone(),
        vec![],
        "2.0.0",
        1,
        Arc::new(FailingAnchorTrustStore),
    );
    assert!(mgr_65
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("id-fresh-66".to_string()),
            reason: "should reject > 64".to_string(),
            minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 1u64)]),
            ..Default::default()
        })
        .unwrap_err()
        .contains("maximum bound"));

    // M-4: Mid-session trust-store failure after download verification MUST block install_staged_update
    // while preserving the verified staged package file intact!
    let s_m4 = work.join("s_m4");
    let store_m4 = Arc::new(ConfigurableMockTrustStore::new(
        "os_vault_hmac",
        "mock_vault",
    ));
    {
        let mut r = routes.write().await;
        r.insert("/updates/stable.json".to_string(), env_20_b2);
        r.insert(format!("/releases/{asset_name}"), asset_bytes.clone());
    }
    let mgr_m4 = make_manager_with_store(
        &s_m4,
        &server.base_url,
        keys,
        vec![],
        "2.0.0",
        1,
        store_m4.clone(),
    );
    mgr_m4.check_for_updates().await.unwrap();
    let dl = mgr_m4.download_and_verify().await.unwrap();
    assert_eq!(dl.phase, "ready_to_install");
    let staged_file = s_m4.join("Updates/staged").join(asset_name);
    assert!(staged_file.is_file());

    // Simulate OS vault locking / failing mid-session AFTER download verification!
    *store_m4.load_key_err.lock().unwrap() = Some("OS vault locked mid-session".to_string());
    let inst_err = mgr_m4
        .install_staged_update(false)
        .expect_err("mid-session vault lock MUST block installer launch");
    assert!(
        inst_err
            .to_ascii_lowercase()
            .contains("live os trust-store"),
        "unexpected M-4 error: {inst_err}"
    );
    // Valid staged package MUST be preserved intact (not deleted!).
    assert!(staged_file.is_file());
    assert_eq!(std::fs::read(&staged_file).unwrap(), asset_bytes);

    let _ = std::fs::remove_dir_all(&work);
}

#[test]
fn release_key_rotation_revocation_verify_manifest_and_version_sync_suite() {
    let work = temp_dir("release-hardening");
    let kp1 = generate_ephemeral_keypair(&work, "kp1");
    let kp2 = generate_ephemeral_keypair(&work, "kp2");
    let kp1_hex = hex::encode(kp1.pub_key);
    let kp2_hex = hex::encode(kp2.pub_key);
    let assets_dir = work.join("assets");
    std::fs::create_dir_all(&assets_dir).unwrap();
    let asset_path = assets_dir.join("CelestialMail-Setup-2.0.0.exe");
    std::fs::write(&asset_path, b"signed-release-installer-payload").unwrap();
    let manifest_out = work.join("stable.json");

    let run_node = |script_path: &Path, args: &[&str]| {
        Command::new("node")
            .arg(script_path)
            .args(args)
            .output()
            .expect("node must be available")
    };

    // 1. sign_manifest.mjs validate-keypair MUST reject a revoked rotation key ID.
    let rev_rot = run_node(
        &signer_script(),
        &[
            "validate-keypair",
            "--public-only",
            "--key-id",
            "primary-2026",
            "--public-key-hex",
            &kp1_hex,
            "--rotation-key-id",
            "rot-old-2025",
            "--rotation-public-key-hex",
            &kp2_hex,
            "--revoked-key-ids",
            "other-id, rot-old-2025",
        ],
    );
    assert!(
        !rev_rot.status.success(),
        "validate-keypair must reject revoked OTA_ROTATION_KEY_ID"
    );
    assert!(
        String::from_utf8_lossy(&rev_rot.stderr)
            .to_ascii_lowercase()
            .contains("revoked"),
        "expected revoked rotation error, got: {}",
        String::from_utf8_lossy(&rev_rot.stderr)
    );

    // 2. sign_manifest.mjs sign MUST reject a revoked rotation key ID.
    let rev_rot_sign = run_node(
        &signer_script(),
        &[
            "sign",
            "--channel",
            "stable",
            "--version",
            "2.0.0",
            "--build",
            "1",
            "--engine-version",
            "0.1.0",
            "--sequence",
            "1",
            "--key-id",
            "primary-2026",
            "--expected-public-key-hex",
            &kp1_hex,
            "--rotation-key-id",
            "rot-old-2025",
            "--rotation-public-key-hex",
            &kp2_hex,
            "--revoked-key-ids",
            "rot-old-2025",
            "--require-key-match",
            "--base-url",
            "https://example.com/releases/download/v2.0.0",
            "--assets-dir",
            assets_dir.to_str().unwrap(),
            "--out",
            manifest_out.to_str().unwrap(),
            "--private-key-file",
            kp1.priv_pem_path.to_str().unwrap(),
        ],
    );
    assert!(
        !rev_rot_sign.status.success(),
        "sign must reject revoked rotation key ID"
    );

    // 3. Valid sign + verify-manifest round-trip passes; wrong version/build, wrong key, and
    //    tampered asset are all rejected.
    let ok_sign = run_node(
        &signer_script(),
        &[
            "sign",
            "--channel",
            "stable",
            "--version",
            "2.0.0",
            "--build",
            "1",
            "--engine-version",
            "0.1.0",
            "--sequence",
            "10",
            "--key-id",
            "primary-2026",
            "--expected-public-key-hex",
            &kp1_hex,
            "--rotation-key-id",
            "secondary-2026",
            "--rotation-public-key-hex",
            &kp2_hex,
            "--revoked-key-ids",
            "retired-2024",
            "--require-key-match",
            "--base-url",
            "https://example.com/releases/download/v2.0.0",
            "--assets-dir",
            assets_dir.to_str().unwrap(),
            "--out",
            manifest_out.to_str().unwrap(),
            "--private-key-file",
            kp1.priv_pem_path.to_str().unwrap(),
        ],
    );
    assert!(
        ok_sign.status.success(),
        "valid sign failed: {}",
        String::from_utf8_lossy(&ok_sign.stderr)
    );

    let ok_verify = run_node(
        &signer_script(),
        &[
            "verify-manifest",
            "--manifest",
            manifest_out.to_str().unwrap(),
            "--public-key-hex",
            &kp1_hex,
            "--key-id",
            "primary-2026",
            "--rotation-public-key-hex",
            &kp2_hex,
            "--rotation-key-id",
            "secondary-2026",
            "--revoked-key-ids",
            "retired-2024",
            "--expected-channel",
            "stable",
            "--expected-version",
            "2.0.0",
            "--expected-build",
            "1",
            "--assets-dir",
            assets_dir.to_str().unwrap(),
        ],
    );
    assert!(
        ok_verify.status.success(),
        "verify-manifest failed: {}",
        String::from_utf8_lossy(&ok_verify.stderr)
    );

    // Wrong expected build rejected.
    let bad_build = run_node(
        &signer_script(),
        &[
            "verify-manifest",
            "--manifest",
            manifest_out.to_str().unwrap(),
            "--public-key-hex",
            &kp1_hex,
            "--key-id",
            "primary-2026",
            "--expected-build",
            "2",
        ],
    );
    assert!(!bad_build.status.success());

    // Wrong public key rejected.
    let bad_key = run_node(
        &signer_script(),
        &[
            "verify-manifest",
            "--manifest",
            manifest_out.to_str().unwrap(),
            "--public-key-hex",
            &kp2_hex,
            "--key-id",
            "primary-2026",
        ],
    );
    assert!(!bad_key.status.success());

    // Tampered asset rejected.
    std::fs::write(&asset_path, b"tampered-installer-payload").unwrap();
    let bad_asset = run_node(
        &signer_script(),
        &[
            "verify-manifest",
            "--manifest",
            manifest_out.to_str().unwrap(),
            "--public-key-hex",
            &kp1_hex,
            "--key-id",
            "primary-2026",
            "--assets-dir",
            assets_dir.to_str().unwrap(),
        ],
    );
    assert!(!bad_asset.status.success());

    // 4. Authoritative version sync checker accepts 2.0.0+1 and rejects mismatches.
    let root = repo_root();
    let sync_script = root.join("scripts/ota/check_version_sync.mjs");
    let sync_ok = run_node(
        &sync_script,
        &[
            "--repo-root",
            root.to_str().unwrap(),
            "--tag",
            "v2.0.0",
            "--version",
            "2.0.0",
            "--build",
            "1",
        ],
    );
    assert!(
        sync_ok.status.success(),
        "check_version_sync failed: {}",
        String::from_utf8_lossy(&sync_ok.stderr)
    );
    for bad_args in [
        vec!["--repo-root", root.to_str().unwrap(), "--tag", "v2.1.0"],
        vec!["--repo-root", root.to_str().unwrap(), "--version", "2.0.1"],
        vec!["--repo-root", root.to_str().unwrap(), "--build", "2"],
        vec!["--repo-root", root.to_str().unwrap(), "--tag", "2.0.0"],
    ] {
        let out = run_node(&sync_script, &bad_args);
        assert!(
            !out.status.success(),
            "check_version_sync must reject {:?}",
            bad_args
        );
    }

    // 5. Release workflow must NOT derive app build_number from GITHUB_RUN_NUMBER and must run
    //    check_version_sync.mjs, verify-manifest, native_engine_inspector_test.dart, and keep
    //    mandatory Ed25519 signing under ota-production without requiring Windows Authenticode.
    let wf = std::fs::read_to_string(root.join(".github/workflows/ota-release.yml")).unwrap();
    assert!(!wf.contains("BUILD=\"$RUN_NUMBER\""));
    assert!(!wf.contains("BUILD=\"${INPUT_BUILD_NUMBER:-$RUN_NUMBER}\""));
    assert!(wf.contains("scripts/ota/check_version_sync.mjs"));
    assert!(wf.contains("sign_manifest.mjs verify-manifest"));
    assert!(wf.contains("native_engine_inspector_test.dart"));
    assert!(!wf.contains("WINDOWS_SIGNING_CERT_PFX_BASE64"));
    assert!(!wf.contains("WINDOWS_SIGNING_ALLOW_UNSIGNED"));
    assert!(wf.contains("environment: ota-production"));
    assert!(!wf.contains("environment: windows-signing"));

    let _ = std::fs::remove_dir_all(&work);
}
