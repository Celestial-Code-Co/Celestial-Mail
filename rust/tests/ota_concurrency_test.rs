//! Comprehensive cross-process concurrency, crash-safety, P1/P2 recovery, migration,
//! reconciliation, timeout, and lock-bypass regression tests for the OTA subsystem.
//!
//! Uses a shared file-backed `AnchorTrustStore` (strictly isolated in temp dirs, never touching
//! real OS user credentials) and real separate OS processes via `std::env::current_exe()`
//! self-re-exec (`--exact <helper_name>`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use celestial_mail_engine::updates::cross_process_lock::{
    acquire_download_lock, acquire_tx_lock, acquire_vault_lock, canonicalize_for_lock_identity,
    lock_id_for_dir, OtaLockScope, DEFAULT_TX_LOCK_TIMEOUT,
};
use celestial_mail_engine::updates::crypto::{hmac_sha256_hex, sha256_bytes};
use celestial_mail_engine::updates::installer::{write_install_status, InstallStatusRecord};
use celestial_mail_engine::updates::manager::{
    AnchorTrustStore, PersistedUpdateState, RecoveryAuthorization, UpdateManager,
    UpdateManagerConfig,
};
use celestial_mail_engine::updates::manifest::UpdateChannel;
use celestial_mail_engine::updates::recovery_protocol::{
    compute_recovery_id_hash, compute_vault_key_id, seal_recovery_ledger_v2,
    verify_recovery_ledger_v2_bytes, AuthState, MigrationOrigin, PendingTxKind, PendingTxState,
    VaultFloorV2, VaultKeyState, ANCHOR_ENVELOPE_FORMAT_V1, RECOVERY_LEDGER_FORMAT_V1,
};

fn temp_dir(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!(
        "celestial-ota-conc-{name}-{}",
        Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn ns_for(updates_dir: &Path) -> String {
    let canonical = canonicalize_for_lock_identity(updates_dir);
    let digest = sha256_bytes(canonical.as_bytes());
    hex::encode(&digest[..8])
}

fn base_config() -> UpdateManagerConfig {
    UpdateManagerConfig {
        manifest_base_url: "https://example.com/updates".to_string(),
        trusted_public_keys: vec![],
        revoked_key_ids: vec![],
        installed_version: "2.0.0".to_string(),
        installed_build: 1,
        installed_engine_version: "0.1.0".to_string(),
        target_os: if cfg!(windows) {
            "windows".to_string()
        } else {
            "linux".to_string()
        },
        target_arch: "x64".to_string(),
        running_as_appimage: false,
        allow_insecure_loopback: true,
        require_asset_signature: false,
        require_authenticated_trust_store: false,
    }
}

/// File-backed `AnchorTrustStore` shared across separate OS processes during tests.
/// Uses its own OS cross-process `OtaVaultLock` (matching `KeyringAnchorTrustStore`) so
/// cross-process vault reads/writes never lose updates due to the test harness itself.
#[derive(Clone)]
struct FileBackedTrustStore {
    vault_dir: PathBuf,
    pause_on_store_key_marker: Option<PathBuf>,
    pause_on_store_key_hold: Duration,
    fail_next_store_floor_after: Arc<std::sync::atomic::AtomicUsize>,
    key_stored_flag: Arc<AtomicBool>,
}

#[derive(Serialize, Deserialize, Default)]
struct VaultStateDisk {
    keys: HashMap<String, String>,
    floors: HashMap<String, String>,
}

impl FileBackedTrustStore {
    fn new(vault_dir: &Path) -> Self {
        std::fs::create_dir_all(vault_dir).unwrap();
        Self {
            vault_dir: vault_dir.to_path_buf(),
            pause_on_store_key_marker: None,
            pause_on_store_key_hold: Duration::ZERO,
            fail_next_store_floor_after: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            key_stored_flag: Arc::new(AtomicBool::new(false)),
        }
    }

    fn state_path(&self) -> PathBuf {
        self.vault_dir.join("vault.json")
    }

    fn read_disk(&self) -> VaultStateDisk {
        let p = self.state_path();
        if !p.exists() {
            return VaultStateDisk::default();
        }
        let raw = std::fs::read_to_string(&p).unwrap_or_default();
        serde_json::from_str(&raw).unwrap_or_default()
    }

    fn write_disk(&self, state: &VaultStateDisk) -> Result<(), String> {
        let tmp = self
            .vault_dir
            .join(format!("vault.{}.tmp", Uuid::new_v4().simple()));
        let bytes = serde_json::to_vec_pretty(state).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, &bytes).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, self.state_path()).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            e.to_string()
        })?;
        Ok(())
    }
}

impl AnchorTrustStore for FileBackedTrustStore {
    fn mode_label(&self) -> &'static str {
        "os_vault_hmac"
    }

    fn backend_label(&self) -> &'static str {
        "file_backed_test_vault"
    }

    fn load_key(&self, namespace: &str) -> Result<Option<[u8; 32]>, String> {
        let _g = acquire_vault_lock(namespace, DEFAULT_TX_LOCK_TIMEOUT)?;
        let st = self.read_disk();
        match st.keys.get(namespace) {
            Some(hex_s) => {
                let bytes = hex::decode(hex_s).map_err(|e| e.to_string())?;
                let arr: [u8; 32] = bytes.try_into().map_err(|_| "bad key len".to_string())?;
                Ok(Some(arr))
            }
            None => Ok(None),
        }
    }

    fn store_key(&self, namespace: &str, key: &[u8; 32]) -> Result<(), String> {
        if let Some(ref marker) = self.pause_on_store_key_marker {
            std::fs::write(marker, b"READY_TO_KILL_BEFORE_STORE_KEY").unwrap();
            std::thread::sleep(self.pause_on_store_key_hold);
        }
        let _g = acquire_vault_lock(namespace, DEFAULT_TX_LOCK_TIMEOUT)?;
        let mut st = self.read_disk();
        st.keys.insert(namespace.to_string(), hex::encode(key));
        self.write_disk(&st)?;
        self.key_stored_flag.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn load_floor(&self, namespace: &str) -> Result<Option<String>, String> {
        let _g = acquire_vault_lock(namespace, DEFAULT_TX_LOCK_TIMEOUT)?;
        Ok(self.read_disk().floors.get(namespace).cloned())
    }

    fn store_floor(&self, namespace: &str, floor_json: &str) -> Result<(), String> {
        let cur = self.fail_next_store_floor_after.load(Ordering::SeqCst);
        if cur > 0 {
            let prev = self
                .fail_next_store_floor_after
                .fetch_sub(1, Ordering::SeqCst);
            if prev == 1 {
                return Err("injected store_floor crash".to_string());
            }
        }
        let _g = acquire_vault_lock(namespace, DEFAULT_TX_LOCK_TIMEOUT)?;
        let mut st = self.read_disk();
        st.floors
            .insert(namespace.to_string(), floor_json.to_string());
        self.write_disk(&st)
    }
}

fn spawn_helper(test_fn: &str, envs: &[(&str, String)]) -> std::process::Child {
    let exe = std::env::current_exe().unwrap();
    let mut cmd = Command::new(exe);
    cmd.arg("--exact")
        .arg(test_fn)
        .arg("--nocapture")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.spawn().expect("failed spawning child test process")
}

fn wait_for_file(path: &Path, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if path.is_file() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("Timed out waiting for marker file '{}'", path.display());
}

fn make_v1_ledger_env(auth_id: &str, key: Option<&[u8; 32]>) -> Vec<u8> {
    let payload = serde_json::json!({
        "entries": [{
            "id_hash": compute_recovery_id_hash(auth_id),
            "generation": 1,
            "channel": "stable",
            "mode": "external_trusted_floor",
            "binding_hash": "11".repeat(32),
            "committed_at_ms": 1_700_000_000_000i64
        }]
    });
    let payload_b64 = BASE64.encode(serde_json::to_vec(&payload).unwrap());
    let mac_hex = key.map(|k| hmac_sha256_hex(k, payload_b64.as_bytes()).unwrap());
    serde_json::to_vec(&serde_json::json!({
        "format": RECOVERY_LEDGER_FORMAT_V1,
        "payload_b64": payload_b64,
        "mac_hex": mac_hex
    }))
    .unwrap()
}

fn make_v1_anchor_env(seq: u64, ledger_sha: &str, key: Option<&[u8; 32]>) -> Vec<u8> {
    let payload = serde_json::json!({
        "last_sequence_by_channel": { "stable": seq },
        "last_version_by_channel": { "stable": "2.1.0" },
        "last_build_by_channel": { "stable": 2 },
        "recovery_generation": 1,
        "consumed_recovery_count": 1,
        "consumed_recovery_ledger_sha256": ledger_sha,
        "consumed_recovery_ids": [],
        "updated_at_ms": 1_700_000_000_000i64
    });
    let payload_b64 = BASE64.encode(serde_json::to_vec(&payload).unwrap());
    let mac_hex = key.map(|k| hmac_sha256_hex(k, payload_b64.as_bytes()).unwrap());
    serde_json::to_vec(&serde_json::json!({
        "format": ANCHOR_ENVELOPE_FORMAT_V1,
        "payload_b64": payload_b64,
        "mac_hex": mac_hex
    }))
    .unwrap()
}

fn seed_healthy_v1(storage: &Path, vault: &FileBackedTrustStore) -> ([u8; 32], String) {
    let updates = storage.join("Updates");
    std::fs::create_dir_all(&updates).unwrap();
    let ns = ns_for(&updates);
    let key = [0x44u8; 32];
    let l1 = make_v1_ledger_env("legacy-v1-id-1", Some(&key));
    let l1_sha = hex::encode(sha256_bytes(&l1));
    let a1 = make_v1_anchor_env(10, &l1_sha, Some(&key));
    std::fs::write(updates.join(".recovery_ledger.json"), &l1).unwrap();
    std::fs::write(updates.join(".replay_anchor.json"), &a1).unwrap();
    std::fs::write(
        updates.join(".initialized"),
        "{\"initialized\":true,\"timestamp_ms\":1700000000000}",
    )
    .unwrap();
    let st = PersistedUpdateState {
        channel: UpdateChannel::Stable,
        auto_check: true,
        last_sequence_by_channel: HashMap::from([("stable".to_string(), 10)]),
        last_version_by_channel: HashMap::from([("stable".to_string(), "2.1.0".to_string())]),
        last_build_by_channel: HashMap::from([("stable".to_string(), 2)]),
        recovery_generation: 1,
        consumed_recovery_count: 1,
        consumed_recovery_ledger_sha256: Some(l1_sha.clone()),
        anchor_authenticated: true,
        ..Default::default()
    };
    std::fs::write(
        updates.join("state.json"),
        serde_json::to_string_pretty(&st).unwrap(),
    )
    .unwrap();
    vault.store_key(&ns, &key).unwrap();
    let floor_v1 = serde_json::json!({
        "last_sequence_by_channel": { "stable": 10 },
        "last_version_by_channel": { "stable": "2.1.0" },
        "last_build_by_channel": { "stable": 2 },
        "recovery_generation": 1,
        "consumed_recovery_count": 1,
        "consumed_recovery_ledger_sha256": l1_sha,
        "updated_at_ms": 1_700_000_000_000i64
    })
    .to_string();
    vault.store_floor(&ns, &floor_v1).unwrap();
    (key, ns)
}

// ===========================================================================
// Helper entrypoints invoked ONLY in child OS processes (no-op unless env set)
// ===========================================================================

#[test]
fn helper_hold_tx_lock_and_wait() {
    let Ok(storage_s) = std::env::var("CELESTIAL_TEST_LOCK_STORAGE") else {
        return;
    };
    let marker = PathBuf::from(std::env::var("CELESTIAL_TEST_MARKER").unwrap());
    let updates = PathBuf::from(storage_s).join("Updates");
    let _g = acquire_tx_lock(&updates, Duration::from_secs(5)).unwrap();
    std::fs::write(&marker, b"LOCKED").unwrap();
    std::thread::sleep(Duration::from_secs(30));
}

#[test]
fn helper_p1_prepare_and_pause_before_store_key() {
    let Ok(storage_s) = std::env::var("CELESTIAL_TEST_P1_STORAGE") else {
        return;
    };
    let vault_s = std::env::var("CELESTIAL_TEST_P1_VAULT").unwrap();
    let marker = PathBuf::from(std::env::var("CELESTIAL_TEST_P1_MARKER").unwrap());
    let auth_id = std::env::var("CELESTIAL_TEST_P1_AUTH_ID").unwrap();
    let floor_seq: u64 = std::env::var("CELESTIAL_TEST_P1_FLOOR")
        .unwrap()
        .parse()
        .unwrap();

    let mut store = FileBackedTrustStore::new(Path::new(&vault_s));
    store.pause_on_store_key_marker = Some(marker);
    store.pause_on_store_key_hold = Duration::from_secs(30);
    let mgr = UpdateManager::try_with_config_and_trust_store(
        Path::new(&storage_s),
        base_config(),
        Arc::new(store),
    )
    .unwrap();
    let _ = mgr.authorize_state_recovery(&RecoveryAuthorization {
        explicit_acknowledge_quarantine: true,
        authorization_id: Some(auth_id),
        reason: "p1 process prepare".to_string(),
        minimum_sequence_by_channel: HashMap::from([("stable".to_string(), floor_seq)]),
        ..Default::default()
    });
}

#[test]
fn helper_recover_or_init_worker() {
    let Ok(mode) = std::env::var("CELESTIAL_TEST_WORKER_MODE") else {
        return;
    };
    let storage = PathBuf::from(std::env::var("CELESTIAL_TEST_WORKER_STORAGE").unwrap());
    let vault_dir = PathBuf::from(std::env::var("CELESTIAL_TEST_WORKER_VAULT").unwrap());
    let go_file = PathBuf::from(std::env::var("CELESTIAL_TEST_WORKER_GO").unwrap());
    let ready_file = PathBuf::from(std::env::var("CELESTIAL_TEST_WORKER_READY").unwrap());
    let store = Arc::new(FileBackedTrustStore::new(&vault_dir));

    std::fs::write(&ready_file, b"READY").unwrap();
    wait_for_file(&go_file, Duration::from_secs(10));

    match mode.as_str() {
        "init" => {
            let mgr =
                UpdateManager::try_with_config_and_trust_store(&storage, base_config(), store)
                    .expect("concurrent init must succeed");
            assert!(!mgr.status().state_corrupted);
            assert!(mgr.status().persistence_error.is_none());
        }
        "recover" => {
            let auth_id = std::env::var("CELESTIAL_TEST_WORKER_AUTH_ID").unwrap();
            let seq: u64 = std::env::var("CELESTIAL_TEST_WORKER_SEQ")
                .unwrap()
                .parse()
                .unwrap();
            let mgr =
                UpdateManager::try_with_config_and_trust_store(&storage, base_config(), store)
                    .expect("init for recover");
            let snap = mgr
                .authorize_state_recovery(&RecoveryAuthorization {
                    explicit_acknowledge_quarantine: true,
                    authorization_id: Some(auth_id),
                    reason: "multi-process concurrent recovery".to_string(),
                    minimum_sequence_by_channel: HashMap::from([("stable".to_string(), seq)]),
                    ..Default::default()
                })
                .expect("distinct concurrent recovery must succeed cleanly");
            assert!(!snap.state_corrupted);
        }
        "set_channel" => {
            let ch = UpdateChannel::parse_strict(
                &std::env::var("CELESTIAL_TEST_WORKER_CHANNEL").unwrap(),
            )
            .unwrap();
            let mgr =
                UpdateManager::try_with_config_and_trust_store(&storage, base_config(), store)
                    .unwrap();
            mgr.set_channel(ch).expect("set_channel must succeed");
        }
        "set_auto_check" => {
            let val = std::env::var("CELESTIAL_TEST_WORKER_BOOL").unwrap() == "true";
            let mgr =
                UpdateManager::try_with_config_and_trust_store(&storage, base_config(), store)
                    .unwrap();
            mgr.set_auto_check(val)
                .expect("set_auto_check must succeed");
        }
        other => panic!("unknown helper mode {other}"),
    }
}

// ===========================================================================
// Scenario A + C: Two simultaneous OTA managers & concurrent vault-floor updates
// ===========================================================================

#[test]
fn scenario_a_and_c_two_managers_and_concurrent_vault_floor_updates_no_lost_updates() {
    let work = temp_dir("a-c");
    let storage = work.join("storage");
    let vault = Arc::new(FileBackedTrustStore::new(&work.join("vault")));
    let updates = storage.join("Updates");
    let ns = ns_for(&updates);

    // Seed initial healthy authenticated state on stable (seq 10).
    let init_mgr =
        UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone())
            .unwrap();
    init_mgr
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("seed-ac".to_string()),
            reason: "seed authenticated floor".to_string(),
            minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 10u64)]),
            ..Default::default()
        })
        .unwrap();

    // Open TWO independent managers that both cache the initial (Stable, auto_check=true, seq=10).
    let m1 = UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone())
        .unwrap();
    let m2 = UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone())
        .unwrap();
    assert_eq!(m1.status().channel, "stable");
    assert!(m2.status().auto_check);

    // Mutate concurrently on both stale managers -> neither update may be lost and floor stays >= 10!
    let b = Arc::new(Barrier::new(2));
    let b1 = b.clone();
    let b2 = b.clone();
    let t1 = std::thread::spawn(move || {
        b1.wait();
        m1.set_channel(UpdateChannel::Beta).unwrap();
    });
    let t2 = std::thread::spawn(move || {
        b2.wait();
        m2.set_auto_check(false).unwrap();
    });
    t1.join().unwrap();
    t2.join().unwrap();

    // Verify authoritative state on disk + vault floor has BOTH changes and zero regression.
    let verifier =
        UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone())
            .unwrap();
    let st = verifier.status();
    assert!(!st.state_corrupted);
    assert!(!st.recovery_required);
    assert_eq!(st.channel, "beta", "channel update was lost!");
    assert!(!st.auto_check, "auto_check update was lost!");

    let raw_floor = vault.load_floor(&ns).unwrap().unwrap();
    let vf = VaultFloorV2::decode_compact(&raw_floor).unwrap();
    assert_eq!(vf.committed_channels["stable"].seq, 10);
    assert_eq!(vf.committed_recovery_generation, 1);
    assert!(vf.pending_tx.is_none());

    // Now repeat across TWO SEPARATE OS PROCESSES (set_channel=Dev and set_auto_check=true).
    let go = work.join("go");
    let r1 = work.join("r1");
    let r2 = work.join("r2");
    let mut c1 = spawn_helper(
        "helper_recover_or_init_worker",
        &[
            ("CELESTIAL_TEST_WORKER_MODE", "set_channel".to_string()),
            (
                "CELESTIAL_TEST_WORKER_STORAGE",
                storage.to_string_lossy().into_owned(),
            ),
            (
                "CELESTIAL_TEST_WORKER_VAULT",
                work.join("vault").to_string_lossy().into_owned(),
            ),
            (
                "CELESTIAL_TEST_WORKER_GO",
                go.to_string_lossy().into_owned(),
            ),
            (
                "CELESTIAL_TEST_WORKER_READY",
                r1.to_string_lossy().into_owned(),
            ),
            ("CELESTIAL_TEST_WORKER_CHANNEL", "dev".to_string()),
        ],
    );
    let mut c2 = spawn_helper(
        "helper_recover_or_init_worker",
        &[
            ("CELESTIAL_TEST_WORKER_MODE", "set_auto_check".to_string()),
            (
                "CELESTIAL_TEST_WORKER_STORAGE",
                storage.to_string_lossy().into_owned(),
            ),
            (
                "CELESTIAL_TEST_WORKER_VAULT",
                work.join("vault").to_string_lossy().into_owned(),
            ),
            (
                "CELESTIAL_TEST_WORKER_GO",
                go.to_string_lossy().into_owned(),
            ),
            (
                "CELESTIAL_TEST_WORKER_READY",
                r2.to_string_lossy().into_owned(),
            ),
            ("CELESTIAL_TEST_WORKER_BOOL", "true".to_string()),
        ],
    );
    wait_for_file(&r1, Duration::from_secs(10));
    wait_for_file(&r2, Duration::from_secs(10));
    std::fs::write(&go, b"GO").unwrap();
    assert!(c1.wait().unwrap().success());
    assert!(c2.wait().unwrap().success());

    let final_mgr =
        UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone())
            .unwrap();
    assert_eq!(final_mgr.status().channel, "dev");
    assert!(final_mgr.status().auto_check);
    assert!(!final_mgr.status().state_corrupted);

    let _ = std::fs::remove_dir_all(&work);
}

// ===========================================================================
// Scenario B + D: Concurrent recovery authorization & ledger staging/promotion
// ===========================================================================

#[test]
fn scenario_b_and_d_concurrent_recovery_and_ledger_promotion_cross_process() {
    let work = temp_dir("b-d");
    let storage = work.join("storage");
    let vault_dir = work.join("vault");
    let vault = Arc::new(FileBackedTrustStore::new(&vault_dir));
    let updates = storage.join("Updates");
    std::fs::create_dir_all(&updates).unwrap();
    let ns = ns_for(&updates);

    std::fs::write(updates.join("state.json"), "{corrupt").unwrap();

    // 1. Same authorization_id concurrently across two managers -> EXACTLY ONE succeeds!
    let m1 = UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone())
        .unwrap();
    let m2 = UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone())
        .unwrap();
    let b = Arc::new(Barrier::new(2));
    let b1 = b.clone();
    let b2 = b.clone();
    let t1 = std::thread::spawn(move || {
        b1.wait();
        m1.authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("dup-auth-id".to_string()),
            reason: "dup 1".to_string(),
            minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 5u64)]),
            ..Default::default()
        })
    });
    let t2 = std::thread::spawn(move || {
        b2.wait();
        m2.authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("dup-auth-id".to_string()),
            reason: "dup 2".to_string(),
            minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 5u64)]),
            ..Default::default()
        })
    });
    let r1 = t1.join().unwrap();
    let r2 = t2.join().unwrap();
    assert_eq!(usize::from(r1.is_ok()) + usize::from(r2.is_ok()), 1);

    // 2. Two distinct OS processes concurrently recover with distinct IDs -> BOTH serialize
    //    cleanly to gen 2 and gen 3 with unbroken hash chain and no leftover .staged file!
    let go = work.join("go");
    let rd1 = work.join("rd1");
    let rd2 = work.join("rd2");
    let p1 = spawn_helper(
        "helper_recover_or_init_worker",
        &[
            ("CELESTIAL_TEST_WORKER_MODE", "recover".to_string()),
            (
                "CELESTIAL_TEST_WORKER_STORAGE",
                storage.to_string_lossy().into_owned(),
            ),
            (
                "CELESTIAL_TEST_WORKER_VAULT",
                vault_dir.to_string_lossy().into_owned(),
            ),
            (
                "CELESTIAL_TEST_WORKER_GO",
                go.to_string_lossy().into_owned(),
            ),
            (
                "CELESTIAL_TEST_WORKER_READY",
                rd1.to_string_lossy().into_owned(),
            ),
            ("CELESTIAL_TEST_WORKER_AUTH_ID", "proc-auth-1".to_string()),
            ("CELESTIAL_TEST_WORKER_SEQ", "10".to_string()),
        ],
    );
    let p2 = spawn_helper(
        "helper_recover_or_init_worker",
        &[
            ("CELESTIAL_TEST_WORKER_MODE", "recover".to_string()),
            (
                "CELESTIAL_TEST_WORKER_STORAGE",
                storage.to_string_lossy().into_owned(),
            ),
            (
                "CELESTIAL_TEST_WORKER_VAULT",
                vault_dir.to_string_lossy().into_owned(),
            ),
            (
                "CELESTIAL_TEST_WORKER_GO",
                go.to_string_lossy().into_owned(),
            ),
            (
                "CELESTIAL_TEST_WORKER_READY",
                rd2.to_string_lossy().into_owned(),
            ),
            ("CELESTIAL_TEST_WORKER_AUTH_ID", "proc-auth-2".to_string()),
            // Same non-regressing floor as p1 so both succeed regardless of OS scheduler order.
            ("CELESTIAL_TEST_WORKER_SEQ", "10".to_string()),
        ],
    );
    wait_for_file(&rd1, Duration::from_secs(10));
    wait_for_file(&rd2, Duration::from_secs(10));
    std::fs::write(&go, b"GO").unwrap();
    let o1 = p1.wait_with_output().unwrap();
    let o2 = p2.wait_with_output().unwrap();
    assert!(
        o1.status.success(),
        "p1 stderr: {}",
        String::from_utf8_lossy(&o1.stderr)
    );
    assert!(
        o2.status.success(),
        "p2 stderr: {}",
        String::from_utf8_lossy(&o2.stderr)
    );

    let key = vault.load_key(&ns).unwrap().unwrap();
    let vf = VaultFloorV2::decode_compact(&vault.load_floor(&ns).unwrap().unwrap()).unwrap();
    assert_eq!(vf.committed_recovery_generation, 3);
    assert_eq!(vf.committed_consumed_recovery_count, 3);
    assert!(vf.pending_tx.is_none());
    assert!(!updates.join(".recovery_ledger.json.staged").exists());

    let raw_ledger = std::fs::read(updates.join(".recovery_ledger.json")).unwrap();
    let verified = verify_recovery_ledger_v2_bytes(
        &raw_ledger,
        Some(&key),
        Some(&compute_vault_key_id(&key)),
        vf.committed_ledger_env_sha256.as_ref(),
        vf.committed_ledger_payload_sha256.as_ref(),
        false,
        Some(3),
        3,
        Some(3),
    )
    .expect("v2 ledger hash chain & HMAC must remain intact after concurrent promotions");
    assert_eq!(
        verified
            .ledger
            .entries
            .iter()
            .map(|e| e.generation)
            .collect::<Vec<_>>(),
        vec![1, 2, 3]
    );

    let _ = std::fs::remove_dir_all(&work);
}

// ===========================================================================
// Scenario E + F: Process termination holding lock + abandoned lock recovery
// ===========================================================================

#[test]
fn scenario_e_and_f_killed_process_abandons_lock_and_next_process_recovers_cleanly() {
    let work = temp_dir("e-f");
    let storage = work.join("storage");
    let updates = storage.join("Updates");
    std::fs::create_dir_all(&updates).unwrap();
    let marker = work.join("locked.marker");

    let mut child = spawn_helper(
        "helper_hold_tx_lock_and_wait",
        &[
            (
                "CELESTIAL_TEST_LOCK_STORAGE",
                storage.to_string_lossy().into_owned(),
            ),
            (
                "CELESTIAL_TEST_MARKER",
                marker.to_string_lossy().into_owned(),
            ),
        ],
    );
    wait_for_file(&marker, Duration::from_secs(10));

    // Confirm lock is genuinely held across OS processes (short timeout MUST fail closed!).
    let busy_err = acquire_tx_lock(&updates, Duration::from_millis(120))
        .err()
        .expect("lock held by child OS process must block parent");
    assert!(busy_err.contains("Timed out"), "got: {busy_err}");

    // 1. Contended abandonment: start a waiter BEFORE terminating the owning child process so
    //    the named kernel mutex refcount stays > 0 — Windows MUST wake the waiter with
    //    `WAIT_ABANDONED` (`was_abandoned() == true`) rather than blocking forever!
    let updates_wait = updates.clone();
    let waiter = std::thread::spawn(move || {
        let guard = acquire_tx_lock(&updates_wait, Duration::from_secs(10))?;
        let abandoned = guard.was_abandoned();
        drop(guard);
        Ok::<bool, String>(abandoned)
    });
    std::thread::sleep(Duration::from_millis(80));

    // Kill child abruptly while holding the OS lock (TerminateProcess on Windows / SIGKILL on Unix).
    child.kill().unwrap();
    let _ = child.wait();

    let was_abandoned = waiter
        .join()
        .unwrap()
        .expect("abandoned OS lock must wake waiter instead of permanently blocking OTA");
    assert!(
        was_abandoned,
        "expected OS lock abandonment detection when owner terminates while waiter is active"
    );

    // Subsequent clean acquisition must report NOT abandoned.
    let clean_guard = acquire_tx_lock(&updates, Duration::from_secs(5)).unwrap();
    assert!(!clean_guard.was_abandoned());
    drop(clean_guard);

    // Verify recovery after abandoned lock when a VaultCommitted tx was left pending:
    let vault = Arc::new(FileBackedTrustStore::new(&work.join("vault")));
    vault.fail_next_store_floor_after.store(0, Ordering::SeqCst);
    let mgr_seed =
        UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone())
            .unwrap();
    // Force a crash after VaultCommitted (fail store_floor #6 = clearing pending_tx).
    vault.fail_next_store_floor_after.store(6, Ordering::SeqCst);
    let _ = mgr_seed.authorize_state_recovery(&RecoveryAuthorization {
        explicit_acknowledge_quarantine: true,
        authorization_id: Some("vc-crash-1".to_string()),
        reason: "simulate crash after vault committed".to_string(),
        minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 7u64)]),
        ..Default::default()
    });
    vault.fail_next_store_floor_after.store(0, Ordering::SeqCst);
    let ns = ns_for(&updates);
    let vf_mid = VaultFloorV2::decode_compact(&vault.load_floor(&ns).unwrap().unwrap()).unwrap();
    assert_eq!(
        vf_mid.pending_tx.as_ref().map(|t| t.state),
        Some(PendingTxState::VaultCommitted)
    );

    // Kill another process while holding the lock, then start a fresh manager: it acquires the
    // abandoned lock, re-reads authoritative state, reconciles VaultCommitted, and becomes healthy!
    let marker2 = work.join("locked2.marker");
    let mut c2 = spawn_helper(
        "helper_hold_tx_lock_and_wait",
        &[
            (
                "CELESTIAL_TEST_LOCK_STORAGE",
                storage.to_string_lossy().into_owned(),
            ),
            (
                "CELESTIAL_TEST_MARKER",
                marker2.to_string_lossy().into_owned(),
            ),
        ],
    );
    wait_for_file(&marker2, Duration::from_secs(10));
    c2.kill().unwrap();
    let _ = c2.wait();

    let recovered =
        UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone())
            .expect("fresh manager must reconcile VaultCommitted after abandoned lock");
    assert!(!recovered.status().state_corrupted);
    assert!(recovered.status().pending_recovery_state.is_none());
    let vf_done = VaultFloorV2::decode_compact(&vault.load_floor(&ns).unwrap().unwrap()).unwrap();
    assert!(vf_done.pending_tx.is_none());
    assert_eq!(vf_done.committed_recovery_generation, 1);

    let _ = std::fs::remove_dir_all(&work);
}

// ===========================================================================
// Scenario G: Lock timeout on UpdateManager fails closed without touching disk
// ===========================================================================

#[test]
fn scenario_g_manager_lock_timeout_fails_closed() {
    let work = temp_dir("g-timeout");
    let storage = work.join("storage");
    let updates = storage.join("Updates");
    std::fs::create_dir_all(&updates).unwrap();
    let vault = Arc::new(FileBackedTrustStore::new(&work.join("vault")));

    let held = acquire_tx_lock(&updates, Duration::from_secs(2)).unwrap();

    // Separate thread tries to initialize UpdateManager with a short timeout -> MUST fail closed!
    let storage_c = storage.clone();
    let vault_c = vault.clone();
    let err = std::thread::spawn(move || {
        UpdateManager::try_with_config_and_trust_store_timeout(
            &storage_c,
            base_config(),
            vault_c,
            Duration::from_millis(120),
        )
        .err()
    })
    .join()
    .unwrap()
    .expect("startup must fail closed on lock timeout");
    assert!(err.contains("Timed out"), "unexpected error: {err}");
    assert!(
        !updates.join("state.json").exists(),
        "failed lock acquisition must not write state.json"
    );
    drop(held);

    let mgr = UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault)
        .unwrap()
        .with_lock_timeout(Duration::from_millis(120));
    let held2 = acquire_tx_lock(&updates, Duration::from_secs(2)).unwrap();
    let mgr_c = mgr.clone();
    let op_err = std::thread::spawn(move || mgr_c.set_channel(UpdateChannel::Beta))
        .join()
        .unwrap()
        .expect_err("set_channel must fail closed on lock timeout");
    assert!(op_err.contains("Timed out"), "unexpected error: {op_err}");
    drop(held2);

    // Download lock timeout across threads.
    let dl_held = acquire_download_lock(&updates, Duration::from_secs(2)).unwrap();
    let updates_c = updates.clone();
    let dl_err = std::thread::spawn(move || {
        acquire_download_lock(&updates_c, Duration::from_millis(100)).err()
    })
    .join()
    .unwrap()
    .expect("concurrent download lock must time out");
    assert!(dl_err.contains("Timed out"), "got: {dl_err}");
    drop(dl_held);

    let _ = std::fs::remove_dir_all(&work);
}

// ===========================================================================
// Scenario I: P1/P2 recovery across separate OS processes
// ===========================================================================

#[test]
fn scenario_i_p1_p2_recovery_across_separate_os_processes() {
    let work = temp_dir("i-p1-p2");
    let storage = work.join("storage");
    let vault_dir = work.join("vault");
    let vault = Arc::new(FileBackedTrustStore::new(&vault_dir));
    let updates = storage.join("Updates");
    std::fs::create_dir_all(&updates).unwrap();
    let ns = ns_for(&updates);

    // Seed initial healthy v2 recovery (gen=1, count=1, key=K0), then delete K0 so next recovery
    // MUST be a RekeyRecovery (Prepared -> store_key(K1) -> ...).
    let init_mgr =
        UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone())
            .unwrap();
    init_mgr
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("seed-gen1".to_string()),
            reason: "seed gen1".to_string(),
            minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 5u64)]),
            ..Default::default()
        })
        .unwrap();
    let mut disk = vault.read_disk();
    disk.keys.remove(&ns);
    vault.write_disk(&disk).unwrap();

    // Launch Process 1 (P1, auth ID "id-A") which persists `Prepared` and pauses right BEFORE
    // storing replacement key K1.
    let marker = work.join("p1-prepared.marker");
    let mut p1 = spawn_helper(
        "helper_p1_prepare_and_pause_before_store_key",
        &[
            (
                "CELESTIAL_TEST_P1_STORAGE",
                storage.to_string_lossy().into_owned(),
            ),
            (
                "CELESTIAL_TEST_P1_VAULT",
                vault_dir.to_string_lossy().into_owned(),
            ),
            (
                "CELESTIAL_TEST_P1_MARKER",
                marker.to_string_lossy().into_owned(),
            ),
            ("CELESTIAL_TEST_P1_AUTH_ID", "id-A".to_string()),
            ("CELESTIAL_TEST_P1_FLOOR", "8".to_string()),
        ],
    );
    wait_for_file(&marker, Duration::from_secs(15));

    // Terminate P1 abruptly BEFORE K1 is stored!
    p1.kill().unwrap();
    let _ = p1.wait();

    // Confirm vault state: pending_tx == Prepared (gen=2, count=2, id-A), NO key stored!
    assert!(vault.load_key(&ns).unwrap().is_none());
    let vf_p1 = VaultFloorV2::decode_compact(&vault.load_floor(&ns).unwrap().unwrap()).unwrap();
    let ptx = vf_p1.pending_tx.as_ref().expect("P1 must remain Prepared");
    assert_eq!(ptx.state, PendingTxState::Prepared);
    assert_eq!(ptx.target_gen, 2);
    assert_eq!(ptx.target_count, 2);
    assert_eq!(
        hex::encode(ptx.auth_id_hash),
        compute_recovery_id_hash("id-A")
    );

    // Process 2 (fresh manager in current process after P1 died): must stay fail-closed!
    let p2_mgr =
        UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone())
            .unwrap();
    assert!(p2_mgr.status().recovery_required);
    assert_eq!(
        p2_mgr.status().pending_recovery_state.as_deref(),
        Some("prepared")
    );

    // Replaying P1's auth ID "id-A" MUST be rejected!
    let replay_a = p2_mgr
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("id-A".to_string()),
            reason: "replay A".to_string(),
            minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 9u64)]),
            ..Default::default()
        })
        .expect_err("replaying pending P1 auth_id A must be rejected");
    assert!(replay_a.contains("already been used"), "got: {replay_a}");

    // Now request P2 with fresh auth ID "id-B".
    // P1 (id-A) MUST be finalized as KeylessVaultPinned (gen=2, count=2) BEFORE P2 (id-B) is
    // committed as HmacBound (gen=3, count=3)!
    let rec_b = p2_mgr
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("id-B".to_string()),
            reason: "finalize P1 then commit P2".to_string(),
            minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 9u64)]),
            ..Default::default()
        })
        .expect("P2 with fresh auth_id B must finalize P1 then succeed");
    assert!(!rec_b.state_corrupted);
    assert_eq!(rec_b.recovery_generation, 3);
    assert!(rec_b.pending_recovery_state.is_none());

    let final_key = vault.load_key(&ns).unwrap().expect("K2 must be stored");
    let vf_final = VaultFloorV2::decode_compact(&vault.load_floor(&ns).unwrap().unwrap()).unwrap();
    assert_eq!(vf_final.key_state, VaultKeyState::Bound);
    assert_eq!(vf_final.committed_recovery_generation, 3);
    assert_eq!(vf_final.committed_consumed_recovery_count, 3);
    assert!(vf_final.pending_tx.is_none());

    let ledger_raw = std::fs::read(updates.join(".recovery_ledger.json")).unwrap();
    let v_ledger = verify_recovery_ledger_v2_bytes(
        &ledger_raw,
        Some(&final_key),
        Some(&compute_vault_key_id(&final_key)),
        vf_final.committed_ledger_env_sha256.as_ref(),
        vf_final.committed_ledger_payload_sha256.as_ref(),
        false,
        Some(3),
        3,
        Some(3),
    )
    .expect("final v2 ledger must pass strict HMAC, hash-chain, and digest pin verification");

    assert_eq!(v_ledger.ledger.entries.len(), 3);
    assert_eq!(
        v_ledger.ledger.entries[1].id_hash,
        compute_recovery_id_hash("id-A")
    );
    assert_eq!(v_ledger.ledger.entries[1].generation, 2);
    assert_eq!(
        v_ledger.ledger.entries[1].auth_state,
        AuthState::KeylessVaultPinned
    );
    assert!(v_ledger.ledger.entries[1].target_key_id.is_none());

    assert_eq!(
        v_ledger.ledger.entries[2].id_hash,
        compute_recovery_id_hash("id-B")
    );
    assert_eq!(v_ledger.ledger.entries[2].generation, 3);
    assert_eq!(v_ledger.ledger.entries[2].auth_state, AuthState::HmacBound);
    assert_eq!(
        v_ledger.ledger.entries[2].target_key_id.as_deref(),
        Some(hex::encode(compute_vault_key_id(&final_key)).as_str())
    );

    // Neither A nor B may ever be consumed twice!
    for reused in ["id-A", "id-B"] {
        let err = p2_mgr
            .authorize_state_recovery(&RecoveryAuthorization {
                explicit_acknowledge_quarantine: true,
                authorization_id: Some(reused.to_string()),
                reason: "reuse check".to_string(),
                minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 10u64)]),
                ..Default::default()
            })
            .expect_err("reusing A or B must fail");
        assert!(err.contains("already been used"), "id={reused}, err={err}");
    }

    let _ = std::fs::remove_dir_all(&work);
}

// ===========================================================================
// Scenario J: Concurrent startup reconciliation across separate OS processes
// ===========================================================================

#[test]
fn scenario_j_concurrent_startup_reconciliation_cross_process() {
    let work = temp_dir("j-startup");
    let storage = work.join("storage");
    let vault_dir = work.join("vault");
    let vault = Arc::new(FileBackedTrustStore::new(&vault_dir));
    let updates = storage.join("Updates");
    std::fs::create_dir_all(updates.join("staged")).unwrap();
    let staged_file = updates.join("staged").join("CelestialMail-Setup-2.0.0.exe");
    std::fs::write(&staged_file, b"old-staged-installer").unwrap();

    // Seed pending_install_version = 2.0.0 with install_status = installer_succeeded;
    // base_config() reports running version = 2.0.0 so startup confirms installation.
    let state = PersistedUpdateState {
        pending_install_version: Some("2.0.0".to_string()),
        pending_install_build: Some(1),
        staged_path: Some(staged_file.to_string_lossy().to_string()),
        staged_version: Some("2.0.0".to_string()),
        staged_build: Some(1),
        ..Default::default()
    };
    std::fs::write(
        updates.join("state.json"),
        serde_json::to_string_pretty(&state).unwrap(),
    )
    .unwrap();
    write_install_status(
        &updates,
        &InstallStatusRecord {
            state: "installer_succeeded".to_string(),
            target_version: "2.0.0".to_string(),
            target_build: 1,
            exit_code: Some(0),
            error: None,
            restart_error: None,
            timestamp_ms: chrono::Utc::now().timestamp_millis(),
        },
    )
    .unwrap();

    let go = work.join("go");
    let mut children = Vec::new();
    let mut readies = Vec::new();
    for i in 0..3 {
        let rd = work.join(format!("ready-{i}"));
        readies.push(rd.clone());
        children.push(spawn_helper(
            "helper_recover_or_init_worker",
            &[
                ("CELESTIAL_TEST_WORKER_MODE", "init".to_string()),
                (
                    "CELESTIAL_TEST_WORKER_STORAGE",
                    storage.to_string_lossy().into_owned(),
                ),
                (
                    "CELESTIAL_TEST_WORKER_VAULT",
                    vault_dir.to_string_lossy().into_owned(),
                ),
                (
                    "CELESTIAL_TEST_WORKER_GO",
                    go.to_string_lossy().into_owned(),
                ),
                (
                    "CELESTIAL_TEST_WORKER_READY",
                    rd.to_string_lossy().into_owned(),
                ),
            ],
        ));
    }
    for rd in &readies {
        wait_for_file(rd, Duration::from_secs(10));
    }
    std::fs::write(&go, b"GO").unwrap();
    for c in children {
        let out = c.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "startup child failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    let check_mgr =
        UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault).unwrap();
    let snap = check_mgr.status();
    assert!(!snap.state_corrupted);
    assert!(snap.pending_install_version.is_none());
    assert_eq!(snap.install_outcome.as_deref(), Some("confirmed_installed"));
    assert!(!updates.join("install_status.json").exists());
    assert!(!staged_file.exists());

    let _ = std::fs::remove_dir_all(&work);
}

// ===========================================================================
// Scenario K: Concurrent v1-to-v2 migration attempts across OS processes
// ===========================================================================

#[test]
fn scenario_k_concurrent_v1_to_v2_migration_cross_process() {
    let work = temp_dir("k-migration");
    let storage = work.join("storage");
    let vault_dir = work.join("vault");
    let vault = Arc::new(FileBackedTrustStore::new(&vault_dir));
    let (key, ns) = seed_healthy_v1(&storage, &vault);

    let go = work.join("go");
    let mut children = Vec::new();
    let mut readies = Vec::new();
    for i in 0..3 {
        let rd = work.join(format!("ready-{i}"));
        readies.push(rd.clone());
        children.push(spawn_helper(
            "helper_recover_or_init_worker",
            &[
                ("CELESTIAL_TEST_WORKER_MODE", "init".to_string()),
                (
                    "CELESTIAL_TEST_WORKER_STORAGE",
                    storage.to_string_lossy().into_owned(),
                ),
                (
                    "CELESTIAL_TEST_WORKER_VAULT",
                    vault_dir.to_string_lossy().into_owned(),
                ),
                (
                    "CELESTIAL_TEST_WORKER_GO",
                    go.to_string_lossy().into_owned(),
                ),
                (
                    "CELESTIAL_TEST_WORKER_READY",
                    rd.to_string_lossy().into_owned(),
                ),
            ],
        ));
    }
    for rd in &readies {
        wait_for_file(rd, Duration::from_secs(10));
    }
    std::fs::write(&go, b"GO").unwrap();
    for c in children {
        let out = c.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "migration child failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    let vf = VaultFloorV2::decode_compact(&vault.load_floor(&ns).unwrap().unwrap()).unwrap();
    assert_eq!(vf.key_state, VaultKeyState::Bound);
    assert!(vf.pending_tx.is_none());
    assert_eq!(vf.committed_recovery_generation, 1);
    assert_eq!(vf.committed_consumed_recovery_count, 1);

    let updates = storage.join("Updates");
    let l2_raw = std::fs::read(updates.join(".recovery_ledger.json")).unwrap();
    let verified = verify_recovery_ledger_v2_bytes(
        &l2_raw,
        Some(&key),
        Some(&compute_vault_key_id(&key)),
        vf.committed_ledger_env_sha256.as_ref(),
        vf.committed_ledger_payload_sha256.as_ref(),
        false,
        Some(1),
        1,
        Some(1),
    )
    .expect("migrated v2 ledger must remain valid after concurrent startups");
    assert_eq!(
        verified.ledger.migration.as_ref().unwrap().origin,
        MigrationOrigin::HmacV1
    );
    assert_eq!(
        verified.ledger.entries[0].id_hash,
        compute_recovery_id_hash("legacy-v1-id-1")
    );

    // Exactly one v1 ledger backup must have been created by the winning migrator!
    let v1_backups: Vec<_> = std::fs::read_dir(&updates)
        .unwrap()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(".recovery_ledger.json.v1-migrated-")
        })
        .collect();
    assert_eq!(
        v1_backups.len(),
        1,
        "expected exactly 1 v1 ledger backup, found {}",
        v1_backups.len()
    );

    let _ = std::fs::remove_dir_all(&work);
}

// ===========================================================================
// Scenario L: Static detection of lock-bypass paths & lock-scope invariants
// ===========================================================================

#[test]
fn scenario_l_detect_lock_bypass_paths_and_verify_lock_witnesses() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let manager_src = std::fs::read_to_string(manifest_dir.join("src/updates/manager.rs")).unwrap();
    let lock_src =
        std::fs::read_to_string(manifest_dir.join("src/updates/cross_process_lock.rs")).unwrap();

    // Production portion of manager.rs (before `#[cfg(test)]`).
    let prod_manager = manager_src
        .split("#[cfg(test)]")
        .next()
        .expect("manager.rs split");

    // 1. Unlocked `save_persisted(` helper must not exist anywhere in production code.
    assert!(
        !prod_manager.contains("fn save_persisted("),
        "unlocked save_persisted() detected"
    );
    assert!(
        !prod_manager.contains("self.save_persisted("),
        "unlocked self.save_persisted() call detected"
    );

    // 2. Every low-level vault/ledger/package mutation helper must require `&OtaTxContext`.
    for required_sig in [
        "fn save_persisted_tx(",
        "fn write_vault_floor_tx(",
        "fn stage_ledger_file_tx(",
        "fn promote_staged_ledger_file_tx(",
        "fn promote_verified_package(",
        "fn revalidate_and_reload_tx(",
    ] {
        let pos = prod_manager
            .find(required_sig)
            .unwrap_or_else(|| panic!("missing {required_sig}"));
        let sig_slice = &prod_manager[pos..pos + 220.min(prod_manager.len() - pos)];
        assert!(
            sig_slice.contains("OtaTxContext"),
            "{required_sig} must require &OtaTxContext witness"
        );
    }

    // 3. KeyringAnchorTrustStore must acquire cross-process vault lock before process-local mutex.
    let kr_pos = prod_manager
        .find("fn run_keyring_op<")
        .expect("run_keyring_op present");
    let kr_body = &prod_manager[kr_pos..kr_pos + 700.min(prod_manager.len() - kr_pos)];
    let ipc_idx = kr_body
        .find("acquire_vault_lock(")
        .expect("run_keyring_op must acquire OtaVaultLock");
    let local_idx = kr_body
        .find("let _guard = global_keyring_mutex()")
        .or_else(|| kr_body.find("KEYRING_OP_LOCK.get_or_init"))
        .expect("run_keyring_op must acquire shared global_keyring_mutex");
    assert!(
        ipc_idx < local_idx,
        "OtaVaultLock (rank 4) must be acquired BEFORE global_keyring_mutex (rank 5)"
    );

    // 4. Every public mutating / security-sensitive entry point must acquire OtaTxLock.
    for entry_fn in [
        "pub fn check_operation_allowed(",
        "pub fn authorize_state_recovery(",
        "pub fn set_channel(",
        "pub fn set_auto_check(",
        "pub fn defer_update(",
        "pub async fn check_for_updates(",
        "pub async fn download_and_verify(",
        "fn install_staged_update_with_launcher<",
    ] {
        let pos = prod_manager
            .find(entry_fn)
            .unwrap_or_else(|| panic!("missing {entry_fn}"));
        let after = &prod_manager[pos..];
        let next_fn = after[entry_fn.len()..]
            .find("\n    pub ")
            .or_else(|| after[entry_fn.len()..].find("\n    fn "))
            .map(|i| entry_fn.len() + i)
            .unwrap_or(after.len());
        let body = &after[..next_fn];
        assert!(
            body.contains("acquire_tx_lock(") || body.contains("run_with_tx_lock_async("),
            "{entry_fn} bypasses cross-process OtaTxLock"
        );
    }

    // 5. Cross-process lock guard must remain `!Send` / `!Sync` (cannot cross `.await` or threads).
    assert!(
        lock_src.contains("PhantomData<*const ()>"),
        "CrossProcessLockGuard and OtaTxContext must stay !Send + !Sync"
    );

    // 6. Verify distinct scope lock IDs differ.
    let tmp = temp_dir("l-ids");
    assert_ne!(
        lock_id_for_dir(OtaLockScope::Tx, &tmp),
        lock_id_for_dir(OtaLockScope::Download, &tmp)
    );

    // 7. Verify canonical vault namespace helper, bounded reads, and absence of blanket lint allows.
    assert!(
        prod_manager.contains("canonicalize_for_lock_identity(updates_dir)"),
        "compute_vault_namespace must canonicalize updates_dir"
    );
    assert!(
        !prod_manager.contains("std::fs::read("),
        "unbounded std::fs::read() detected in manager.rs production code"
    );
    assert!(
        !prod_manager.contains("std::fs::read_to_string("),
        "unbounded std::fs::read_to_string() detected in manager.rs production code"
    );
    assert!(
        !prod_manager.contains(".last_mut().unwrap()"),
        "unchecked last_mut().unwrap() detected in manager.rs production code"
    );
    assert!(
        !prod_manager.contains("#![allow(") && !prod_manager.contains("allow(clippy::all)"),
        "blanket lint suppression detected in manager.rs"
    );
    let installer_src =
        std::fs::read_to_string(manifest_dir.join("src/updates/installer.rs")).unwrap();
    assert!(
        installer_src.contains("SystemRoot"),
        "installer.rs must resolve PowerShell via SystemRoot"
    );
    assert!(
        installer_src.contains("$updatesPrefix"),
        "installer.rs must guard script cleanup with trailing backslash prefix"
    );
    assert!(
        !installer_src.contains("std::fs::read_to_string("),
        "unbounded std::fs::read_to_string() detected in installer.rs"
    );

    let _ = std::fs::remove_dir_all(&tmp);
}

// ===========================================================================
// Scenario M: Missing-key pending NormalRecovery deadlock remediation
//             (Prepared, LedgerStaged Situation A, and VaultCommitted)
// ===========================================================================

#[test]
fn scenario_m_missing_key_normal_recovery_deadlocks_unlock_cleanly() {
    for crash_case in ["prepared", "ledger_staged", "vault_committed"] {
        let work = temp_dir(&format!("m-{crash_case}"));
        let storage = work.join("storage");
        let vault = Arc::new(FileBackedTrustStore::new(&work.join("vault")));
        let updates = storage.join("Updates");
        std::fs::create_dir_all(&updates).unwrap();
        let ns = ns_for(&updates);

        // Seed healthy gen=1 with key K0.
        let mgr =
            UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone())
                .unwrap();
        mgr.authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("seed-m1".to_string()),
            reason: "seed gen1".to_string(),
            minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 5u64)]),
            ..Default::default()
        })
        .unwrap();
        let k0 = vault.load_key(&ns).unwrap().unwrap();
        let k0_id = compute_vault_key_id(&k0);

        // Trigger a NormalRecovery (using live K0) that fails mid-transaction at the target state.
        let fail_step = match crash_case {
            "prepared" => 2,        // fail store_floor #2 (LedgerStaged) -> stays Prepared
            "ledger_staged" => 3, // fail store_floor #3 (LedgerPromoted) -> stays LedgerStaged (Sit A)
            "vault_committed" => 5, // fail store_floor #5 (clear pending_tx) -> stays VaultCommitted
            _ => unreachable!(),
        };
        vault
            .fail_next_store_floor_after
            .store(fail_step, Ordering::SeqCst);
        let _ = mgr.authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("norm-p1".to_string()),
            reason: "normal recovery interrupted".to_string(),
            minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 7u64)]),
            ..Default::default()
        });
        vault.fail_next_store_floor_after.store(0, Ordering::SeqCst);

        let vf_mid =
            VaultFloorV2::decode_compact(&vault.load_floor(&ns).unwrap().unwrap()).unwrap();
        let ptx = vf_mid.pending_tx.as_ref().expect("pending tx must exist");
        assert_eq!(ptx.tx_kind, PendingTxKind::NormalRecovery);
        let expected_state = match crash_case {
            "prepared" => PendingTxState::Prepared,
            "ledger_staged" => PendingTxState::LedgerStaged,
            "vault_committed" => PendingTxState::VaultCommitted,
            _ => unreachable!(),
        };
        assert_eq!(
            ptx.state, expected_state,
            "case={crash_case} expected {expected_state:?}, got {:?}",
            ptx.state
        );

        // Now delete K0 from the OS vault!
        let mut disk = vault.read_disk();
        disk.keys.remove(&ns);
        vault.write_disk(&disk).unwrap();

        // Fresh manager MUST remain fail-closed!
        let locked_mgr =
            UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone())
                .unwrap();
        assert!(locked_mgr.status().recovery_required);
        assert!(locked_mgr.status().pending_recovery_state.is_some());

        // Replaying norm-p1 MUST fail!
        let replay_err = locked_mgr
            .authorize_state_recovery(&RecoveryAuthorization {
                explicit_acknowledge_quarantine: true,
                authorization_id: Some("norm-p1".to_string()),
                reason: "replay p1".to_string(),
                minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 8u64)]),
                ..Default::default()
            })
            .expect_err("replaying norm-p1 must be rejected");
        assert!(
            replay_err.contains("already been used"),
            "got: {replay_err}"
        );

        // Fresh P2 MUST unlock the missing-key deadlock cleanly (finalizing P1 first, then re-keying to K1)!
        let recovered = locked_mgr
            .authorize_state_recovery(&RecoveryAuthorization {
                explicit_acknowledge_quarantine: true,
                authorization_id: Some("rekey-p2".to_string()),
                reason: "unlock missing-key normal recovery deadlock".to_string(),
                minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 8u64)]),
                ..Default::default()
            })
            .unwrap_or_else(|e| panic!("case={crash_case} deadlocked: {e}"));
        assert!(!recovered.state_corrupted);
        assert!(recovered.pending_recovery_state.is_none());
        assert_eq!(recovered.recovery_generation, 3);

        let k1 = vault.load_key(&ns).unwrap().expect("new key K1 must exist");
        let k1_id = compute_vault_key_id(&k1);
        assert_ne!(k0_id, k1_id);
        let vf_final =
            VaultFloorV2::decode_compact(&vault.load_floor(&ns).unwrap().unwrap()).unwrap();
        assert_eq!(vf_final.key_state, VaultKeyState::Bound);
        assert_eq!(vf_final.committed_key_id, Some(k1_id));
        assert_eq!(vf_final.committed_recovery_generation, 3);
        assert_eq!(vf_final.committed_consumed_recovery_count, 3);
        assert!(vf_final.pending_tx.is_none());

        let ledger_raw = std::fs::read(updates.join(".recovery_ledger.json")).unwrap();
        let v_ledger = verify_recovery_ledger_v2_bytes(
            &ledger_raw,
            Some(&k1),
            Some(&k1_id),
            vf_final.committed_ledger_env_sha256.as_ref(),
            vf_final.committed_ledger_payload_sha256.as_ref(),
            false,
            Some(3),
            3,
            Some(3),
        )
        .expect("final ledger must verify cleanly under K1");
        assert_eq!(
            v_ledger.ledger.entries[1].id_hash,
            compute_recovery_id_hash("norm-p1")
        );
        assert_eq!(
            v_ledger.ledger.entries[2].id_hash,
            compute_recovery_id_hash("rekey-p2")
        );
        if crash_case == "prepared" || crash_case == "ledger_staged" {
            assert_eq!(
                v_ledger.ledger.entries[1].auth_state,
                AuthState::KeylessVaultPinned
            );
        }

        let _ = std::fs::remove_dir_all(&work);
    }
}

// ===========================================================================
// Scenario N: Generation overflow (u64::MAX) rejected without wrap/duplicate
// ===========================================================================

#[test]
fn scenario_n_recovery_generation_overflow_rejected_fail_closed() {
    let work = temp_dir("n-gen-overflow");
    let storage = work.join("storage");
    let vault = Arc::new(FileBackedTrustStore::new(&work.join("vault")));
    let updates = storage.join("Updates");
    std::fs::create_dir_all(&updates).unwrap();
    let ns = ns_for(&updates);

    let key = [0x61u8; 32];
    let kid = compute_vault_key_id(&key);
    let e1 = celestial_mail_engine::updates::recovery_protocol::RecoveryLedgerEntryV2 {
        entry_version: 2,
        id_hash: compute_recovery_id_hash("seed-max"),
        generation: u64::MAX,
        channel: "stable".to_string(),
        mode: celestial_mail_engine::updates::recovery_protocol::RecoveryEntryMode::ExternalTrustedFloor,
        auth_state: AuthState::HmacBound,
        target_key_id: Some(hex::encode(kid)),
        binding_hash: "22".repeat(32),
        prev_entry_hash: celestial_mail_engine::updates::recovery_protocol::ZERO_HASH_HEX
            .to_string(),
        prev_ledger_sha256: None,
        committed_at_ms: 1_700_000_000_000,
    };
    let l1 = celestial_mail_engine::updates::recovery_protocol::RecoveryLedgerV2 {
        schema_version: 2,
        migration: None,
        entries: vec![e1],
    };
    let sealed = seal_recovery_ledger_v2(&l1, AuthState::HmacBound, Some(&key)).unwrap();
    std::fs::write(updates.join(".recovery_ledger.json"), &sealed.env_bytes).unwrap();
    vault.store_key(&ns, &key).unwrap();
    let vf = VaultFloorV2 {
        schema_version: 2,
        key_state: VaultKeyState::Bound,
        committed_recovery_generation: u64::MAX,
        committed_consumed_recovery_count: 1,
        committed_updated_at_ms: 1_700_000_000_000,
        committed_channels: std::collections::BTreeMap::new(),
        committed_ledger_env_sha256: Some(sealed.env_sha256),
        committed_ledger_payload_sha256: Some(sealed.payload_sha256),
        committed_key_id: Some(kid),
        committed_anchor_env_sha256: None,
        pending_tx: None,
    };
    vault
        .store_floor(&ns, &vf.encode_compact().unwrap())
        .unwrap();

    let mgr =
        UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone())
            .unwrap();
    let err = mgr
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("overflow-attempt".to_string()),
            reason: "should overflow fail closed".to_string(),
            minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 1u64)]),
            ..Default::default()
        })
        .expect_err("u64::MAX generation must fail closed on checked_add(1)");
    assert!(err.contains("overflow"), "got: {err}");

    let vf_after = VaultFloorV2::decode_compact(&vault.load_floor(&ns).unwrap().unwrap()).unwrap();
    assert_eq!(vf_after.committed_recovery_generation, u64::MAX);
    assert!(vf_after.pending_tx.is_none());

    let _ = std::fs::remove_dir_all(&work);
}

// ===========================================================================
// Scenario O: Canonical vault namespace prevents path-aliasing floor bypass
// ===========================================================================

#[test]
fn scenario_o_path_aliasing_shares_same_vault_namespace_and_floor() {
    let work = temp_dir("o-alias");
    let storage = work.join("storage");
    let sibling = work.join("other");
    std::fs::create_dir_all(&storage).unwrap();
    std::fs::create_dir_all(&sibling).unwrap();
    let aliased_storage = sibling.join("..").join("storage");
    let vault = Arc::new(FileBackedTrustStore::new(&work.join("vault")));

    let m1 = UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone())
        .unwrap();
    m1.authorize_state_recovery(&RecoveryAuthorization {
        explicit_acknowledge_quarantine: true,
        authorization_id: Some("alias-seed".to_string()),
        reason: "seed canonical floor".to_string(),
        minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 15u64)]),
        ..Default::default()
    })
    .unwrap();

    // Opening via `other/../storage` MUST see the exact same OS vault namespace & floor (cannot bypass!).
    let m2 = UpdateManager::try_with_config_and_trust_store(
        &aliased_storage,
        base_config(),
        vault.clone(),
    )
    .unwrap();
    assert_eq!(m2.status().recovery_generation, 1);
    let err = m2
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("alias-lower".to_string()),
            reason: "attempt rollback via path alias".to_string(),
            minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 14u64)]),
            ..Default::default()
        })
        .expect_err("path alias must not bypass OS vault floor");
    assert!(err.contains("cannot be lower"), "got: {err}");

    let _ = std::fs::remove_dir_all(&work);
}

// ===========================================================================
// Scenario P: Interrupted installer handoff cleanup & retryability
// ===========================================================================

#[test]
fn scenario_p_interrupted_installer_handoff_cleanup_and_retryability() {
    let work = temp_dir("p-handoff");
    let storage = work.join("storage");
    let updates = storage.join("Updates");
    let pending_dir = updates.join("pending_install");
    let staged_dir = updates.join("staged");
    std::fs::create_dir_all(&pending_dir).unwrap();
    std::fs::create_dir_all(&staged_dir).unwrap();
    let vault = Arc::new(FileBackedTrustStore::new(&work.join("vault")));

    let staged_pkg = staged_dir.join("CelestialMail-Setup-2.1.0.exe");
    let payload = b"verified-pkg-210";
    std::fs::write(&staged_pkg, payload).unwrap();
    let sha = hex::encode(sha256_bytes(payload));
    let snapshot = pending_dir.join("pkg-deadbeef.exe");
    let script = updates.join("apply_update_deadbeef.ps1");
    std::fs::write(&snapshot, payload).unwrap();
    std::fs::write(&script, b"# interrupted helper").unwrap();

    // Seed pending_install_version = 2.1.0 (running 2.0.0) with helper_error status.
    let state = PersistedUpdateState {
        pending_install_version: Some("2.1.0".to_string()),
        pending_install_build: Some(2),
        staged_version: Some("2.1.0".to_string()),
        staged_build: Some(2),
        staged_path: Some(staged_pkg.to_string_lossy().to_string()),
        staged_sha256: Some(sha),
        staged_package_kind: Some("inno_installer".to_string()),
        ..Default::default()
    };
    std::fs::write(
        updates.join("state.json"),
        serde_json::to_string_pretty(&state).unwrap(),
    )
    .unwrap();
    write_install_status(
        &updates,
        &InstallStatusRecord {
            state: "helper_error".to_string(),
            target_version: "2.1.0".to_string(),
            target_build: 2,
            exit_code: None,
            error: Some("simulated helper crash".to_string()),
            restart_error: None,
            timestamp_ms: chrono::Utc::now().timestamp_millis(),
        },
    )
    .unwrap();

    let mgr =
        UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault).unwrap();
    let st = mgr.status();
    assert_eq!(st.phase, "install_failed");
    assert!(st.pending_install_version.is_none());
    assert!(
        st.staged_ready,
        "verified staged package must remain retryable"
    );
    assert!(staged_pkg.is_file(), "staged package must be preserved");
    assert!(
        !snapshot.exists(),
        "stale pending_install snapshot must be cleaned up"
    );
    assert!(
        !script.exists(),
        "stale apply_update script must be cleaned up"
    );
    assert!(
        !updates.join("install_status.json").exists(),
        "handled install_status.json must be cleared"
    );

    let _ = std::fs::remove_dir_all(&work);
}

// ===========================================================================
// Scenario Q: V1ToV2Migration empty-ledger edge case & HmacBound missing-key
// ===========================================================================

#[test]
fn scenario_q_empty_v1_ledger_migration_succeeds_without_digest_invariant_error() {
    let work = temp_dir("q-empty-v1");
    let storage = work.join("storage");
    let updates = storage.join("Updates");
    std::fs::create_dir_all(&updates).unwrap();
    let vault = Arc::new(FileBackedTrustStore::new(&work.join("vault")));
    let ns = ns_for(&updates);

    let empty_payload = serde_json::json!({ "entries": [] });
    let b64 = BASE64.encode(serde_json::to_vec(&empty_payload).unwrap());
    let l1_env = serde_json::to_vec(&serde_json::json!({
        "format": RECOVERY_LEDGER_FORMAT_V1,
        "payload_b64": b64,
        "mac_hex": serde_json::Value::Null
    }))
    .unwrap();
    std::fs::write(updates.join(".recovery_ledger.json"), &l1_env).unwrap();
    // Seed matching unauthenticated v1 installation state (count=0, empty ledger, initialized).
    let a_payload = serde_json::json!({
        "last_sequence_by_channel": { "stable": 1 },
        "last_version_by_channel": { "stable": "2.0.0" },
        "last_build_by_channel": { "stable": 1 },
        "recovery_generation": 0,
        "consumed_recovery_count": 0,
        "consumed_recovery_ledger_sha256": serde_json::Value::Null,
        "consumed_recovery_ids": [],
        "updated_at_ms": 1_700_000_000_000i64
    });
    let a_b64 = BASE64.encode(serde_json::to_vec(&a_payload).unwrap());
    let a_env = serde_json::to_vec(&serde_json::json!({
        "format": ANCHOR_ENVELOPE_FORMAT_V1,
        "payload_b64": a_b64,
        "mac_hex": serde_json::Value::Null
    }))
    .unwrap();
    std::fs::write(updates.join(".replay_anchor.json"), &a_env).unwrap();
    std::fs::write(
        updates.join(".initialized"),
        "{\"initialized\":true,\"timestamp_ms\":1700000000000}",
    )
    .unwrap();
    let st = PersistedUpdateState {
        channel: UpdateChannel::Stable,
        auto_check: true,
        last_sequence_by_channel: HashMap::from([("stable".to_string(), 1)]),
        last_version_by_channel: HashMap::from([("stable".to_string(), "2.0.0".to_string())]),
        last_build_by_channel: HashMap::from([("stable".to_string(), 1)]),
        ..Default::default()
    };
    std::fs::write(
        updates.join("state.json"),
        serde_json::to_string_pretty(&st).unwrap(),
    )
    .unwrap();

    let mgr =
        UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone())
            .unwrap();
    mgr.set_channel(UpdateChannel::Beta)
        .expect("migrating empty unauthenticated v1 ledger must succeed");

    let vf = VaultFloorV2::decode_compact(&vault.load_floor(&ns).unwrap().unwrap()).unwrap();
    assert_eq!(vf.committed_consumed_recovery_count, 0);
    assert!(vf.committed_ledger_env_sha256.is_none());
    assert!(vf.committed_ledger_payload_sha256.is_none());
    assert_eq!(vf.key_state, VaultKeyState::Bound);
    assert!(vf.pending_tx.is_none());
    assert!(
        !updates.join(".recovery_ledger.json").exists(),
        "empty migrated v1 ledger must be removed after backup"
    );

    // Reopen manager and execute a follow-up operation to prove zero post-migration lockout!
    let reopened =
        UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone())
            .expect("reopening after empty v1 ledger migration must succeed");
    assert!(!reopened.status().state_corrupted);
    let snap = reopened
        .set_channel(UpdateChannel::Dev)
        .expect("follow-up set_channel must succeed after empty v1 ledger migration");
    assert_eq!(snap.channel, "dev");

    let _ = std::fs::remove_dir_all(&work);
}

// ===========================================================================
// Scenario R: Missing key at LedgerPromoted (NormalRecovery) & HmacV1 migration Prepared
// ===========================================================================

#[test]
fn scenario_r_missing_key_at_ledger_promoted_and_hmac_v1_migration_unlock() {
    // 1. NormalRecovery interrupted at LedgerPromoted + K0 vanished -> P2 unlocks cleanly.
    let work = temp_dir("r-ledger-promoted");
    let storage = work.join("storage");
    let vault = Arc::new(FileBackedTrustStore::new(&work.join("vault")));
    let updates = storage.join("Updates");
    std::fs::create_dir_all(&updates).unwrap();
    let ns = ns_for(&updates);

    let mgr =
        UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone())
            .unwrap();
    mgr.authorize_state_recovery(&RecoveryAuthorization {
        explicit_acknowledge_quarantine: true,
        authorization_id: Some("seed-r1".to_string()),
        reason: "seed gen1".to_string(),
        minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 5u64)]),
        ..Default::default()
    })
    .unwrap();
    // store_floor #1=Prepared, #2=LedgerStaged, #3=LedgerPromoted, #4=VaultCommitted -> fail #4!
    vault.fail_next_store_floor_after.store(4, Ordering::SeqCst);
    let _ = mgr.authorize_state_recovery(&RecoveryAuthorization {
        explicit_acknowledge_quarantine: true,
        authorization_id: Some("r1-promoted".to_string()),
        reason: "crash at LedgerPromoted".to_string(),
        minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 7u64)]),
        ..Default::default()
    });
    vault.fail_next_store_floor_after.store(0, Ordering::SeqCst);
    let vf_mid = VaultFloorV2::decode_compact(&vault.load_floor(&ns).unwrap().unwrap()).unwrap();
    assert_eq!(
        vf_mid.pending_tx.as_ref().map(|t| t.state),
        Some(PendingTxState::LedgerPromoted)
    );
    let mut disk = vault.read_disk();
    disk.keys.remove(&ns);
    vault.write_disk(&disk).unwrap();

    let locked =
        UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone())
            .unwrap();
    assert!(locked.status().recovery_required);
    let rec = locked
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("r2-unlock".to_string()),
            reason: "unlock LedgerPromoted missing key".to_string(),
            minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 8u64)]),
            ..Default::default()
        })
        .expect("fresh P2 must unlock LedgerPromoted missing-key deadlock");
    assert!(!rec.state_corrupted);
    assert_eq!(rec.recovery_generation, 3);
    let k1 = vault.load_key(&ns).unwrap().unwrap();
    let vf_done = VaultFloorV2::decode_compact(&vault.load_floor(&ns).unwrap().unwrap()).unwrap();
    let raw = std::fs::read(updates.join(".recovery_ledger.json")).unwrap();
    let verified = verify_recovery_ledger_v2_bytes(
        &raw,
        Some(&k1),
        Some(&compute_vault_key_id(&k1)),
        vf_done.committed_ledger_env_sha256.as_ref(),
        vf_done.committed_ledger_payload_sha256.as_ref(),
        false,
        Some(3),
        3,
        Some(3),
    )
    .unwrap();
    assert_eq!(
        verified.ledger.entries[1].auth_state,
        AuthState::KeylessVaultPinned
    );
    let _ = std::fs::remove_dir_all(&work);

    // 2. HmacV1 migration interrupted at Prepared + K0 vanished -> P2 unlocks cleanly.
    let work2 = temp_dir("r-hmac-v1-mig");
    let storage2 = work2.join("storage");
    let vault2 = Arc::new(FileBackedTrustStore::new(&work2.join("vault")));
    let (_k0, ns2) = seed_healthy_v1(&storage2, &vault2);
    // Force failure on store_floor #2 (LedgerStaged) inside migrate_healthy_v1_to_v2 so Prepared latches!
    vault2
        .fail_next_store_floor_after
        .store(2, Ordering::SeqCst);
    let _ =
        UpdateManager::try_with_config_and_trust_store(&storage2, base_config(), vault2.clone());
    vault2
        .fail_next_store_floor_after
        .store(0, Ordering::SeqCst);
    let vf_m = VaultFloorV2::decode_compact(&vault2.load_floor(&ns2).unwrap().unwrap()).unwrap();
    assert_eq!(
        vf_m.pending_tx.as_ref().map(|t| (t.tx_kind, t.state)),
        Some((PendingTxKind::V1ToV2Migration, PendingTxState::Prepared))
    );
    let mut disk2 = vault2.read_disk();
    disk2.keys.remove(&ns2);
    vault2.write_disk(&disk2).unwrap();

    let locked2 =
        UpdateManager::try_with_config_and_trust_store(&storage2, base_config(), vault2.clone())
            .unwrap();
    assert!(locked2.status().recovery_required);
    let rec2 = locked2
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("r2-mig-unlock".to_string()),
            reason: "unlock HmacV1 migration missing key".to_string(),
            minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 11u64)]),
            ..Default::default()
        })
        .expect("fresh P2 must unlock HmacV1 migration missing-key deadlock");
    assert!(!rec2.state_corrupted);
    assert_eq!(rec2.recovery_generation, 2);
    let k2 = vault2.load_key(&ns2).unwrap().unwrap();
    let vf_m2 = VaultFloorV2::decode_compact(&vault2.load_floor(&ns2).unwrap().unwrap()).unwrap();
    let raw2 = std::fs::read(storage2.join("Updates").join(".recovery_ledger.json")).unwrap();
    let v2 = verify_recovery_ledger_v2_bytes(
        &raw2,
        Some(&k2),
        Some(&compute_vault_key_id(&k2)),
        vf_m2.committed_ledger_env_sha256.as_ref(),
        vf_m2.committed_ledger_payload_sha256.as_ref(),
        false,
        Some(2),
        2,
        Some(2),
    )
    .unwrap();
    assert_eq!(v2.ledger.entries[0].auth_state, AuthState::VaultPinned);
    assert_eq!(v2.ledger.entries[1].auth_state, AuthState::HmacBound);
    let _ = std::fs::remove_dir_all(&work2);
}

// ===========================================================================
// Scenario S: Upgrade from healthy v1 with pending_install_version (did_mutate_state = true)
// ===========================================================================

#[test]
fn scenario_s_healthy_v1_upgrade_with_pending_install_migrates_cleanly() {
    let work = temp_dir("s-v1-upgrade");
    let storage = work.join("storage");
    let vault = Arc::new(FileBackedTrustStore::new(&work.join("vault")));
    let (key, ns) = seed_healthy_v1(&storage, &vault);
    let updates = storage.join("Updates");

    // Add pending_install_version = 2.0.0 so init_internal sets did_mutate_state = true!
    let mut st: PersistedUpdateState =
        serde_json::from_str(&std::fs::read_to_string(updates.join("state.json")).unwrap())
            .unwrap();
    st.pending_install_version = Some("2.0.0".to_string());
    st.pending_install_build = Some(1);
    std::fs::write(
        updates.join("state.json"),
        serde_json::to_string_pretty(&st).unwrap(),
    )
    .unwrap();

    let mgr =
        UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone())
            .expect("v1 upgrade with startup state mutation must succeed");
    let snap = mgr.status();
    assert!(!snap.state_corrupted, "msg={}", snap.message);
    assert!(snap.persistence_error.is_none());
    assert_eq!(snap.install_outcome.as_deref(), Some("confirmed_installed"));
    assert_eq!(snap.recovery_generation, 1);

    let vf = VaultFloorV2::decode_compact(&vault.load_floor(&ns).unwrap().unwrap()).unwrap();
    assert_eq!(vf.committed_recovery_generation, 1);
    assert_eq!(vf.committed_consumed_recovery_count, 1);
    assert!(vf.committed_ledger_payload_sha256.is_some());
    assert!(vf.pending_tx.is_none());
    let l2_raw = std::fs::read(updates.join(".recovery_ledger.json")).unwrap();
    verify_recovery_ledger_v2_bytes(
        &l2_raw,
        Some(&key),
        Some(&compute_vault_key_id(&key)),
        vf.committed_ledger_env_sha256.as_ref(),
        vf.committed_ledger_payload_sha256.as_ref(),
        false,
        Some(1),
        1,
        Some(1),
    )
    .expect("upgraded v2 ledger must be valid");

    let _ = std::fs::remove_dir_all(&work);
}

// ===========================================================================
// Scenario T: Untrusted state.json cannot deadlock recovery or inflate VaultFloorV2
// ===========================================================================

#[test]
fn scenario_t_untrusted_state_json_cannot_deadlock_recovery_or_inflate_vault_floor() {
    let work = temp_dir("t-untrusted-state");
    let storage = work.join("storage");
    let vault = Arc::new(FileBackedTrustStore::new(&work.join("vault")));
    let updates = storage.join("Updates");
    std::fs::create_dir_all(&updates).unwrap();
    let ns = ns_for(&updates);

    let mgr =
        UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone())
            .unwrap();
    mgr.authorize_state_recovery(&RecoveryAuthorization {
        explicit_acknowledge_quarantine: true,
        authorization_id: Some("seed-t1".to_string()),
        reason: "seed floor 5".to_string(),
        minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 5u64)]),
        ..Default::default()
    })
    .unwrap();

    // Tamper state.json with invalid SemVer, non-active channel metadata, and u64::MAX sequence!
    let mut evil_state: PersistedUpdateState =
        serde_json::from_str(&std::fs::read_to_string(updates.join("state.json")).unwrap())
            .unwrap();
    evil_state
        .last_sequence_by_channel
        .insert("stable".to_string(), u64::MAX);
    evil_state
        .last_version_by_channel
        .insert("stable".to_string(), "not-a-semver!!!".to_string());
    evil_state
        .last_sequence_by_channel
        .insert("beta".to_string(), 99);
    evil_state
        .last_version_by_channel
        .insert("beta".to_string(), "9.9.9".to_string());
    evil_state
        .last_build_by_channel
        .insert("beta".to_string(), 99);
    std::fs::write(
        updates.join("state.json"),
        serde_json::to_string_pretty(&evil_state).unwrap(),
    )
    .unwrap();

    let locked =
        UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone())
            .unwrap();
    assert!(locked.status().recovery_required);

    let rec = locked
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("recover-t2".to_string()),
            reason: "recover ignoring untrusted state.json inflation".to_string(),
            minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 6u64)]),
            ..Default::default()
        })
        .expect("untrusted state.json must not deadlock recovery");
    assert!(!rec.state_corrupted);
    let vf = VaultFloorV2::decode_compact(&vault.load_floor(&ns).unwrap().unwrap()).unwrap();
    assert_eq!(vf.committed_channels["stable"].seq, 6);
    assert!(!vf.committed_channels.contains_key("beta"));

    let _ = std::fs::remove_dir_all(&work);
}

// ===========================================================================
// Scenario U: Orphaned install_status.json reconciled even without pending_install_version
// ===========================================================================

#[test]
fn scenario_u_orphaned_install_status_reconciled_without_pending_install_version() {
    let work = temp_dir("u-orphan-status");
    let storage = work.join("storage");
    let updates = storage.join("Updates");
    std::fs::create_dir_all(&updates).unwrap();
    let vault = Arc::new(FileBackedTrustStore::new(&work.join("vault")));

    // Seed valid initialized installation whose state.json has NO pending_install_version,
    // yet install_status.json says scheduled for 2.0.0 (simulating crash between helper spawn
    // and persisting pending_install_version into state.json).
    let a_payload = serde_json::json!({
        "last_sequence_by_channel": { "stable": 1 },
        "last_version_by_channel": { "stable": "2.0.0" },
        "last_build_by_channel": { "stable": 1 },
        "recovery_generation": 0,
        "consumed_recovery_count": 0,
        "consumed_recovery_ledger_sha256": serde_json::Value::Null,
        "consumed_recovery_ids": [],
        "updated_at_ms": 1_700_000_000_000i64
    });
    let a_b64 = BASE64.encode(serde_json::to_vec(&a_payload).unwrap());
    let a_env = serde_json::to_vec(&serde_json::json!({
        "format": ANCHOR_ENVELOPE_FORMAT_V1,
        "payload_b64": a_b64,
        "mac_hex": serde_json::Value::Null
    }))
    .unwrap();
    std::fs::write(updates.join(".replay_anchor.json"), &a_env).unwrap();
    std::fs::write(
        updates.join(".initialized"),
        "{\"initialized\":true,\"timestamp_ms\":1700000000000}",
    )
    .unwrap();
    let st = PersistedUpdateState {
        channel: UpdateChannel::Stable,
        auto_check: true,
        last_sequence_by_channel: HashMap::from([("stable".to_string(), 1)]),
        last_version_by_channel: HashMap::from([("stable".to_string(), "2.0.0".to_string())]),
        last_build_by_channel: HashMap::from([("stable".to_string(), 1)]),
        ..Default::default()
    };
    std::fs::write(
        updates.join("state.json"),
        serde_json::to_string_pretty(&st).unwrap(),
    )
    .unwrap();
    write_install_status(
        &updates,
        &InstallStatusRecord {
            state: "scheduled".to_string(),
            target_version: "2.0.0".to_string(),
            target_build: 1,
            exit_code: None,
            error: None,
            restart_error: None,
            timestamp_ms: chrono::Utc::now().timestamp_millis(),
        },
    )
    .unwrap();
    let mgr =
        UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault).unwrap();
    assert_eq!(
        mgr.status().install_outcome.as_deref(),
        Some("confirmed_installed")
    );
    assert!(!updates.join("install_status.json").exists());

    let _ = std::fs::remove_dir_all(&work);
}

// ===========================================================================
// Scenario V: PowerShell smart-quote/SemVer/mutex/FileShare hardening, ETag bounds,
//             and reserved CredentialVault prefix guard
// ===========================================================================

#[test]
fn scenario_v_script_etag_and_credential_prefix_hardening() {
    use celestial_mail_engine::authentication::credentials::CredentialVault;
    use celestial_mail_engine::updates::http::is_strong_etag;
    use celestial_mail_engine::updates::installer::build_windows_updater_script;

    // 1. ETag strict validation blocks oversized/unquoted/control-char DoS inputs.
    assert!(is_strong_etag("\"abc123\""));
    assert!(!is_strong_etag("W/\"abc123\""));
    assert!(!is_strong_etag("unquoted-etag"));
    assert!(!is_strong_etag("\"a\"b\""));
    assert!(!is_strong_etag("\"bad\r\n\""));
    assert!(!is_strong_etag(&format!("\"{}\"", "x".repeat(300))));

    // 2. CredentialVault blocks reserved ota_anchor_ namespace (case-insensitively).
    assert!(CredentialVault::get_secret("ota_anchor_key_v1_0123456789abcdef").is_err());
    assert!(CredentialVault::store_secret("ota_anchor_floor_v1_0123456789abcdef", "x").is_err());
    assert!(CredentialVault::get_secret("OTA_ANCHOR_key_v1_0123456789abcdef").is_err());
    assert!(CredentialVault::store_secret("Ota_Anchor_floor_v1_0123456789abcdef", "x").is_err());

    // 3. Windows updater script rejects invalid SemVer, escapes Unicode smart quotes, acquires
    //    cross-process mutex, and holds FileShare.Read across hash + launch.
    let updates = Path::new(r"C:\Temp\User\u{2019}Name\Updates");
    assert!(build_windows_updater_script(
        10,
        &updates.join("pending_install").join("pkg-1.exe"),
        &"a".repeat(64),
        Path::new(r"C:\App\mail.exe"),
        updates,
        "2.1.0';evil",
        2,
        true
    )
    .is_err());

    let smart_dir = PathBuf::from("C:\\Temp\\Bob\u{2019}s\\Updates");
    let script = build_windows_updater_script(
        10,
        &smart_dir.join("pending_install").join("pkg-1.exe"),
        &"a".repeat(64),
        Path::new(r"C:\App\mail.exe"),
        &smart_dir,
        "2.1.0",
        2,
        true,
    )
    .unwrap();
    assert!(script.contains("Bob\u{2019}\u{2019}s"));
    assert!(script.contains("Local\\CelestialMail.OTA.v1.tx-"));
    assert!(script.contains("AbandonedMutexException"));
    assert!(script.contains("[System.IO.FileShare]::Read"));
    assert!(script.contains("$sha256.ComputeHash($pkgLockStream)"));
    assert!(script.contains(".LinkType"));
    assert!(script.contains("[System.IO.FileMode]::CreateNew"));
    assert!(script.contains("[System.IO.File]::Replace"));
}

// ===========================================================================
// Scenario W: HmacV1 migration -> K0 vanished -> crash at FinalizingPinPromoted
//             with missing `.staged` file must unlock cleanly (regression test)
// ===========================================================================

#[test]
fn scenario_w_hmac_v1_migration_finalizing_pin_missing_staged_unlocks_cleanly() {
    let work = temp_dir("w-hmac-v1-missing-staged");
    let storage = work.join("storage");
    let updates = storage.join("Updates");
    let vault = Arc::new(FileBackedTrustStore::new(&work.join("vault")));
    let (_k0, ns) = seed_healthy_v1(&storage, &vault);

    // 1. Fail store_floor #2 (LedgerStaged) inside migrate_healthy_v1_to_v2 so Prepared latches.
    vault.fail_next_store_floor_after.store(2, Ordering::SeqCst);
    let _ = UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone());
    vault.fail_next_store_floor_after.store(0, Ordering::SeqCst);
    let vf_prep = VaultFloorV2::decode_compact(&vault.load_floor(&ns).unwrap().unwrap()).unwrap();
    assert_eq!(
        vf_prep.pending_tx.as_ref().map(|t| (t.tx_kind, t.state)),
        Some((PendingTxKind::V1ToV2Migration, PendingTxState::Prepared))
    );

    // 2. Remove K0 from the vault so migration MUST transition to FinalizingPinPromoted
    //    with VaultPinnedV1 entries and KeylessVaultPinned envelope.
    let mut disk = vault.read_disk();
    disk.keys.remove(&ns);
    vault.write_disk(&disk).unwrap();

    // 3. Save original v1 ledger bytes, then call authorize_state_recovery while injecting a crash
    //    on store_floor #2 (LedgerPromoted) right after FinalizingPinPromoted was persisted.
    let v1_bytes = std::fs::read(updates.join(".recovery_ledger.json")).unwrap();
    let locked =
        UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone())
            .unwrap();
    vault.fail_next_store_floor_after.store(2, Ordering::SeqCst);
    let _ = locked.authorize_state_recovery(&RecoveryAuthorization {
        explicit_acknowledge_quarantine: true,
        authorization_id: Some("w-interrupt".to_string()),
        reason: "interrupt after FinalizingPinPromoted".to_string(),
        minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 11u64)]),
        ..Default::default()
    });
    vault.fail_next_store_floor_after.store(0, Ordering::SeqCst);

    let vf_fp = VaultFloorV2::decode_compact(&vault.load_floor(&ns).unwrap().unwrap()).unwrap();
    let ptx = vf_fp.pending_tx.as_ref().expect("pending tx must exist");
    assert_eq!(ptx.tx_kind, PendingTxKind::V1ToV2Migration);
    assert_eq!(ptx.state, PendingTxState::FinalizingPinPromoted);
    assert_eq!(ptx.migration_origin, Some(MigrationOrigin::HmacV1));
    assert_eq!(ptx.target_auth_state, AuthState::KeylessVaultPinned);

    // 4. Restore v1 active ledger and ensure `.staged` is absent to simulate Situation A
    //    (crash right after vault wrote FinalizingPinPromoted, before rename) with missing `.staged`!
    std::fs::write(updates.join(".recovery_ledger.json"), &v1_bytes).unwrap();
    let staged_path = updates.join(".recovery_ledger.json.staged");
    let _ = std::fs::remove_file(&staged_path);
    assert!(!staged_path.exists());

    // 5. Fresh P2 MUST deterministically rebuild keyless VaultPinnedV1 v2 ledger and succeed
    //    (previously failed with "Cannot finalize HmacV1 migration without original vault key").
    let locked2 =
        UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone())
            .unwrap();
    let rec = locked2
        .authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("w-unlock".to_string()),
            reason: "unlock HmacV1 FinalizingPinPromoted with missing .staged".to_string(),
            minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 12u64)]),
            ..Default::default()
        })
        .expect("HmacV1 FinalizingPinPromoted with missing .staged must not deadlock");
    assert!(!rec.state_corrupted);
    assert_eq!(rec.recovery_generation, 2);

    let k_new = vault.load_key(&ns).unwrap().unwrap();
    let vf_done = VaultFloorV2::decode_compact(&vault.load_floor(&ns).unwrap().unwrap()).unwrap();
    let raw = std::fs::read(updates.join(".recovery_ledger.json")).unwrap();
    let verified = verify_recovery_ledger_v2_bytes(
        &raw,
        Some(&k_new),
        Some(&compute_vault_key_id(&k_new)),
        vf_done.committed_ledger_env_sha256.as_ref(),
        vf_done.committed_ledger_payload_sha256.as_ref(),
        false,
        Some(2),
        2,
        Some(2),
    )
    .unwrap();
    assert_eq!(
        verified.ledger.migration.as_ref().unwrap().origin,
        MigrationOrigin::VaultPinnedV1
    );
    assert_eq!(
        verified.ledger.entries[0].auth_state,
        AuthState::VaultPinned
    );
    assert_eq!(verified.ledger.entries[1].auth_state, AuthState::HmacBound);

    let _ = std::fs::remove_dir_all(&work);
}

// ===========================================================================
// Scenario X: Real Windows PowerShell handle-bound SHA-256 + FileShare.Read
//             execution check (blocks write/delete while allowing launch)
// ===========================================================================

#[cfg(target_os = "windows")]
#[test]
fn scenario_x_windows_handle_bound_hash_blocks_mutation_and_allows_launch() {
    use celestial_mail_engine::updates::crypto::sha256_file_hex;

    let work = temp_dir("x-ps-handle");
    let pending_dir = work.join("Updates").join("pending_install");
    std::fs::create_dir_all(&pending_dir).unwrap();
    let sys_root = PathBuf::from(std::env::var("SystemRoot").unwrap());
    let src_exe = sys_root.join("System32").join("hostname.exe");
    let test_exe = pending_dir.join("pkg-test.exe");
    std::fs::copy(&src_exe, &test_exe).unwrap();
    let (expected_sha, _) = sha256_file_hex(&test_exe).unwrap();
    let ps_exe = sys_root
        .join("System32")
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe");

    let exe_lit = test_exe.to_string_lossy().replace('\'', "''");
    let ps_snippet = format!(
        "$ErrorActionPreference = 'Stop'\n\
         $installer = '{exe_lit}'\n\
         $expectedSha = '{expected_sha}'\n\
         $instItem = Get-Item -LiteralPath $installer -Force\n\
         if (-not [string]::IsNullOrEmpty($instItem.LinkType)) {{ throw 'Unexpected LinkType' }}\n\
         $pkgLockStream = [System.IO.File]::Open($installer, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::Read)\n\
         try {{\n\
           $sha256 = [System.Security.Cryptography.SHA256]::Create()\n\
           try {{\n\
             $pkgLockStream.Position = 0\n\
             $actualSha = ([System.BitConverter]::ToString($sha256.ComputeHash($pkgLockStream))).Replace('-', '').ToLowerInvariant()\n\
           }} finally {{\n\
             $sha256.Dispose()\n\
           }}\n\
           if ($actualSha -ne $expectedSha) {{ throw \"SHA mismatch: $actualSha\" }}\n\
           $blockedWrite = $false\n\
           try {{ [System.IO.File]::WriteAllText($installer, 'tamper') }} catch {{ $blockedWrite = $true }}\n\
           if (-not $blockedWrite) {{ throw 'FileShare.Read failed to block write' }}\n\
           $proc = Start-Process -FilePath $installer -Wait -PassThru -WindowStyle Hidden\n\
           if ($proc.ExitCode -ne 0) {{ throw \"Unexpected exit code: $($proc.ExitCode)\" }}\n\
         }} finally {{\n\
           $pkgLockStream.Dispose()\n\
         }}\n"
    );

    let out = Command::new(&ps_exe)
        .args(["-NoProfile", "-Command", &ps_snippet])
        .output()
        .expect("failed running PowerShell handle-lock check");
    assert!(
        out.status.success(),
        "PowerShell handle-bound check failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let _ = std::fs::remove_dir_all(&work);
}

// ===========================================================================
// Scenario Y: Independent security audit regressions (High #1-#4 + Medium #5)
// ===========================================================================

#[test]
fn scenario_y_audit_high_deadlocks_and_v1_floor_isolation() {
    // --- High #1: NormalRecovery LedgerPromoted -> K0 vanished -> crash right AFTER
    //     promote(E_keyless) before vault update -> fresh P2 verifies P_hmac and unlocks! ---
    {
        let work = temp_dir("y-high1-normal-promoted");
        let storage = work.join("storage");
        let updates = storage.join("Updates");
        let vault = Arc::new(FileBackedTrustStore::new(&work.join("vault")));
        let ns = ns_for(&updates);

        let mgr =
            UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone())
                .unwrap();
        mgr.authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("y1-seed".to_string()),
            reason: "seed gen1".to_string(),
            minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 5u64)]),
            ..Default::default()
        })
        .unwrap();

        // Interrupt NormalRecovery at LedgerPromoted (fail store_floor #4 = VaultCommitted).
        vault.fail_next_store_floor_after.store(4, Ordering::SeqCst);
        let _ = mgr.authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("y1-p1".to_string()),
            reason: "interrupt at LedgerPromoted".to_string(),
            minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 7u64)]),
            ..Default::default()
        });
        vault.fail_next_store_floor_after.store(0, Ordering::SeqCst);
        let mut disk = vault.read_disk();
        disk.keys.remove(&ns);
        vault.write_disk(&disk).unwrap();

        // Now crash strictly AFTER MissingConfirmed latch + promote(E_keyless) and BEFORE
        // the final LedgerPromoted(KeylessVaultPinned) vault write (fail store_floor #2!).
        let locked =
            UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone())
                .unwrap();
        vault.fail_next_store_floor_after.store(2, Ordering::SeqCst);
        let _ = locked.authorize_state_recovery(&RecoveryAuthorization {
            explicit_acknowledge_quarantine: true,
            authorization_id: Some("y1-mid".to_string()),
            reason: "crash after promote(E_keyless)".to_string(),
            minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 8u64)]),
            ..Default::default()
        });
        vault.fail_next_store_floor_after.store(0, Ordering::SeqCst);

        // Confirm vault still holds E_hmac/P_hmac (HmacBound) while active file holds E_keyless!
        let vf_mid =
            VaultFloorV2::decode_compact(&vault.load_floor(&ns).unwrap().unwrap()).unwrap();
        let ptx = vf_mid.pending_tx.as_ref().unwrap();
        assert_eq!(ptx.state, PendingTxState::LedgerPromoted);
        assert_eq!(ptx.target_auth_state, AuthState::HmacBound);
        let active_bytes = std::fs::read(updates.join(".recovery_ledger.json")).unwrap();
        assert_ne!(
            sha256_bytes(&active_bytes),
            ptx.target_ledger_env_sha256.unwrap()
        );

        // Fresh P2 MUST verify E_keyless against P_hmac and complete cleanly!
        let locked2 =
            UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone())
                .unwrap();
        let rec = locked2
            .authorize_state_recovery(&RecoveryAuthorization {
                explicit_acknowledge_quarantine: true,
                authorization_id: Some("y1-p2".to_string()),
                reason: "unlock post-promote E_keyless crash".to_string(),
                minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 9u64)]),
                ..Default::default()
            })
            .expect("High #1 crash after promote(E_keyless) must not deadlock");
        assert!(!rec.state_corrupted);
        assert_eq!(rec.recovery_generation, 3);
        let _ = std::fs::remove_dir_all(&work);
    }

    // --- High #2: V1ToV2Migration with VaultPinnedV1 + HmacBound when vault key vanishes ---
    {
        let work = temp_dir("y-high2-vaultpinned-v1");
        let storage = work.join("storage");
        let updates = storage.join("Updates");
        std::fs::create_dir_all(&updates).unwrap();
        let vault = Arc::new(FileBackedTrustStore::new(&work.join("vault")));
        let ns = ns_for(&updates);
        let key = [0x33u8; 32];
        // mac_hex: None v1 ledger pinned by SHA-256 in v1 vault floor alongside live key.
        let l1 = make_v1_ledger_env("vp-v1-id-1", None);
        let l1_sha = hex::encode(sha256_bytes(&l1));
        let a1 = make_v1_anchor_env(10, &l1_sha, Some(&key));
        std::fs::write(updates.join(".recovery_ledger.json"), &l1).unwrap();
        std::fs::write(updates.join(".replay_anchor.json"), &a1).unwrap();
        std::fs::write(
            updates.join(".initialized"),
            "{\"initialized\":true,\"timestamp_ms\":1700000000000}",
        )
        .unwrap();
        let st = PersistedUpdateState {
            channel: UpdateChannel::Stable,
            auto_check: true,
            last_sequence_by_channel: HashMap::from([("stable".to_string(), 10)]),
            last_version_by_channel: HashMap::from([("stable".to_string(), "2.1.0".to_string())]),
            last_build_by_channel: HashMap::from([("stable".to_string(), 2)]),
            recovery_generation: 1,
            consumed_recovery_count: 1,
            consumed_recovery_ledger_sha256: Some(l1_sha.clone()),
            anchor_authenticated: true,
            ..Default::default()
        };
        std::fs::write(
            updates.join("state.json"),
            serde_json::to_string_pretty(&st).unwrap(),
        )
        .unwrap();
        vault.store_key(&ns, &key).unwrap();
        let floor_v1 = serde_json::json!({
            "last_sequence_by_channel": { "stable": 10 },
            "last_version_by_channel": { "stable": "2.1.0" },
            "last_build_by_channel": { "stable": 2 },
            "recovery_generation": 1,
            "consumed_recovery_count": 1,
            "consumed_recovery_ledger_sha256": l1_sha,
            "updated_at_ms": 1_700_000_000_000i64
        })
        .to_string();
        vault.store_floor(&ns, &floor_v1).unwrap();

        // Fail store_floor #2 (LedgerStaged) inside migrate_healthy_v1_to_v2 so Prepared latches.
        vault.fail_next_store_floor_after.store(2, Ordering::SeqCst);
        let _ =
            UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone());
        vault.fail_next_store_floor_after.store(0, Ordering::SeqCst);
        let mut disk = vault.read_disk();
        disk.keys.remove(&ns);
        vault.write_disk(&disk).unwrap();

        let locked =
            UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone())
                .unwrap();
        let rec = locked
            .authorize_state_recovery(&RecoveryAuthorization {
                explicit_acknowledge_quarantine: true,
                authorization_id: Some("y2-unlock".to_string()),
                reason: "unlock VaultPinnedV1 missing key".to_string(),
                minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 11u64)]),
                ..Default::default()
            })
            .expect("High #2 VaultPinnedV1 missing key must not deadlock");
        assert!(!rec.state_corrupted);
        assert_eq!(rec.recovery_generation, 2);
        let _ = std::fs::remove_dir_all(&work);
    }

    // --- High #3: Zero-entry V1ToV2Migration with HmacBound when vault key vanishes ---
    {
        let work = temp_dir("y-high3-zero-entry-mig");
        let storage = work.join("storage");
        let updates = storage.join("Updates");
        std::fs::create_dir_all(&updates).unwrap();
        let vault = Arc::new(FileBackedTrustStore::new(&work.join("vault")));
        let ns = ns_for(&updates);
        let key = [0x55u8; 32];
        let payload = serde_json::json!({
            "last_sequence_by_channel": { "stable": 3 },
            "last_version_by_channel": { "stable": "2.0.0" },
            "last_build_by_channel": { "stable": 1 },
            "recovery_generation": 0,
            "consumed_recovery_count": 0,
            "consumed_recovery_ledger_sha256": serde_json::Value::Null,
            "consumed_recovery_ids": [],
            "updated_at_ms": 1_700_000_000_000i64
        });
        let b64 = BASE64.encode(serde_json::to_vec(&payload).unwrap());
        let mac = hmac_sha256_hex(&key, b64.as_bytes()).unwrap();
        std::fs::write(
            updates.join(".replay_anchor.json"),
            serde_json::to_vec(&serde_json::json!({
                "format": ANCHOR_ENVELOPE_FORMAT_V1,
                "payload_b64": b64,
                "mac_hex": mac
            }))
            .unwrap(),
        )
        .unwrap();
        std::fs::write(
            updates.join(".initialized"),
            "{\"initialized\":true,\"timestamp_ms\":1700000000000}",
        )
        .unwrap();
        let st = PersistedUpdateState {
            channel: UpdateChannel::Stable,
            auto_check: true,
            last_sequence_by_channel: HashMap::from([("stable".to_string(), 3)]),
            last_version_by_channel: HashMap::from([("stable".to_string(), "2.0.0".to_string())]),
            last_build_by_channel: HashMap::from([("stable".to_string(), 1)]),
            anchor_authenticated: true,
            ..Default::default()
        };
        std::fs::write(
            updates.join("state.json"),
            serde_json::to_string_pretty(&st).unwrap(),
        )
        .unwrap();
        vault.store_key(&ns, &key).unwrap();
        vault
            .store_floor(
                &ns,
                &serde_json::json!({
                    "last_sequence_by_channel": { "stable": 3 },
                    "last_version_by_channel": { "stable": "2.0.0" },
                    "last_build_by_channel": { "stable": 1 },
                    "recovery_generation": 0,
                    "consumed_recovery_count": 0,
                    "consumed_recovery_ledger_sha256": serde_json::Value::Null,
                    "updated_at_ms": 1_700_000_000_000i64
                })
                .to_string(),
            )
            .unwrap();

        // Fail store_floor #2 (VaultCommitted) so zero-entry Prepared latches, then delete key.
        vault.fail_next_store_floor_after.store(2, Ordering::SeqCst);
        let _ =
            UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone());
        vault.fail_next_store_floor_after.store(0, Ordering::SeqCst);
        let mut disk = vault.read_disk();
        disk.keys.remove(&ns);
        vault.write_disk(&disk).unwrap();

        let locked =
            UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone())
                .unwrap();
        let rec = locked
            .authorize_state_recovery(&RecoveryAuthorization {
                explicit_acknowledge_quarantine: true,
                authorization_id: Some("y3-unlock".to_string()),
                reason: "unlock zero-entry migration missing key".to_string(),
                minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 4u64)]),
                ..Default::default()
            })
            .expect("High #3 zero-entry V1ToV2Migration missing key must not deadlock");
        assert!(!rec.state_corrupted);
        assert_eq!(rec.recovery_generation, 1);
        let _ = std::fs::remove_dir_all(&work);
    }

    // --- High #4: V1ToV2Migration in VaultCommitted + Bound when vault key vanishes ---
    {
        let work = temp_dir("y-high4-mig-vaultcommitted");
        let storage = work.join("storage");
        let vault = Arc::new(FileBackedTrustStore::new(&work.join("vault")));
        let (_k0, ns) = seed_healthy_v1(&storage, &vault);
        // #1=Prepared, #2=LedgerStaged, #3=LedgerPromoted, #4=VaultCommitted, #5=Clear!
        vault.fail_next_store_floor_after.store(5, Ordering::SeqCst);
        let _ =
            UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone());
        vault.fail_next_store_floor_after.store(0, Ordering::SeqCst);
        let vf_vc = VaultFloorV2::decode_compact(&vault.load_floor(&ns).unwrap().unwrap()).unwrap();
        assert_eq!(
            vf_vc.pending_tx.as_ref().map(|t| (t.tx_kind, t.state)),
            Some((
                PendingTxKind::V1ToV2Migration,
                PendingTxState::VaultCommitted
            ))
        );
        let mut disk = vault.read_disk();
        disk.keys.remove(&ns);
        vault.write_disk(&disk).unwrap();

        let locked =
            UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone())
                .unwrap();
        let rec = locked
            .authorize_state_recovery(&RecoveryAuthorization {
                explicit_acknowledge_quarantine: true,
                authorization_id: Some("y4-unlock".to_string()),
                reason: "unlock VaultCommitted migration missing key".to_string(),
                minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 11u64)]),
                ..Default::default()
            })
            .expect("High #4 VaultCommitted V1ToV2Migration missing key must not deadlock");
        assert!(!rec.state_corrupted);
        assert_eq!(rec.recovery_generation, 2);
        let _ = std::fs::remove_dir_all(&work);
    }

    // --- Medium #5: Untrusted state.json sequence inflation cannot block v1->v2 recovery ---
    {
        let work = temp_dir("y-med5-v1-state-inflation");
        let storage = work.join("storage");
        let vault = Arc::new(FileBackedTrustStore::new(&work.join("vault")));
        let (k0, ns) = seed_healthy_v1(&storage, &vault);
        let updates = storage.join("Updates");
        let mut st: PersistedUpdateState =
            serde_json::from_str(&std::fs::read_to_string(updates.join("state.json")).unwrap())
                .unwrap();
        st.last_sequence_by_channel
            .insert("stable".to_string(), u64::MAX);
        std::fs::write(
            updates.join("state.json"),
            serde_json::to_string_pretty(&st).unwrap(),
        )
        .unwrap();
        // Remove K0 so startup cannot auto-migrate, forcing Phase 2 of authorize_state_recovery!
        let _ = k0;
        let mut disk = vault.read_disk();
        disk.keys.remove(&ns);
        vault.write_disk(&disk).unwrap();

        let locked =
            UpdateManager::try_with_config_and_trust_store(&storage, base_config(), vault.clone())
                .unwrap();
        let rec = locked
            .authorize_state_recovery(&RecoveryAuthorization {
                explicit_acknowledge_quarantine: true,
                authorization_id: Some("y5-unlock".to_string()),
                reason: "ignore untrusted state.json inflation during v1 migration".to_string(),
                minimum_sequence_by_channel: HashMap::from([("stable".to_string(), 12u64)]),
                ..Default::default()
            })
            .expect("Medium #5 untrusted state.json must not block v1->v2 migration");
        assert!(!rec.state_corrupted);
        let vf = VaultFloorV2::decode_compact(&vault.load_floor(&ns).unwrap().unwrap()).unwrap();
        assert_eq!(vf.committed_channels["stable"].seq, 12);
        let _ = std::fs::remove_dir_all(&work);
    }
}
