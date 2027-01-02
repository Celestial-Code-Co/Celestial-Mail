//! Genuine OS-level cross-process synchronization for the OTA subsystem.
//!
//! # Global Lock Hierarchy (strictly ascending rank — enforced at runtime per thread)
//!
//! | Rank | Lock | Mechanism | Scope | Notes |
//! |------|------|-----------|-------|-------|
//! | 1 | `OperationGuard` (`active_op`) | Process-local `Mutex<Option<String>>` | Per `UpdateManager` | Held across full OTA operation (async or sync). |
//! | 2 | `OtaDownloadLock` (`DownloadLease`) | OS cross-process lock (owner thread) | Canonical `updates_dir` | Non-blocking / short timeout across async download; prevents concurrent `.part` corruption without blocking `OtaTxLock` callers. |
//! | 3 | `OtaTxLock` (`OtaTxContext`) | OS cross-process lock (`!Send + !Sync`) | Canonical `updates_dir` | Held across every complete `read -> validate -> modify -> persist` transaction (startup reconciliation, migrations, recovery, settings, pre/post-fetch, pre/etag/post-download, install verify+launch+persist). Never held across `.await`. |
//! | 4 | `OtaVaultLock` | OS cross-process lock (`!Send + !Sync`) | Vault namespace (`ota_anchor_*_<ns>`) | Acquired inside `KeyringAnchorTrustStore` around every OS keyring read/write. |
//! | 5 | `KEYRING_OP_LOCK` / `CredentialVault::VAULT_LOCK` | Process-local `Mutex<()>` | Process-global | Leaf serialization around OS keyring API calls (sibling leaf locks; never call each other). |
//! | 6 | `RuntimeState` (`runtime`) | Process-local `Mutex<RuntimeState>` | Per `UpdateManager` | Pure leaf lock for brief in-memory cache reads/updates. Never held across `.await`, filesystem I/O, trust-store I/O, or while acquiring ranks 1..=5. |
//!
//! # Platform-Specific Mechanisms
//!
//! - **Windows**: Named kernel mutex `Local\CelestialMail.OTA.v1.<scope>-<sha256-hex-64>`
//!   with `bInheritHandle = FALSE` and the process token's default DACL (`lpSecurityDescriptor = NULL`,
//!   NOT a permissive NULL DACL — Windows scopes it to the current user, logon SID, package/capability
//!   SID if sandboxed/AppContainer, and SYSTEM). Using `Local\` isolates per logon/terminal session
//!   and works for standard non-admin users without requiring `SeCreateGlobalPrivilege`.
//!   Uses bounded `WaitForSingleObject` (never `INFINITE`). Explicitly handles `WAIT_ABANDONED`
//!   by surfacing `was_abandoned() == true` so callers force authoritative re-read + reconciliation.
//!   Because Win32 mutexes are recursive on the owning thread, recursive and out-of-order
//!   acquisitions are explicitly rejected by thread-local tracking.
//! - **Linux**: Advisory `flock(fd, LOCK_EX | LOCK_NB)` on a user-owned `0600` lockfile inside
//!   a verified `0700` non-symlink directory (`$XDG_RUNTIME_DIR/celestial-mail/ota-locks`,
//!   fallback `$HOME/.local/state/celestial-mail/ota-locks`, fallback
//!   `/tmp/celestial-mail-ota-locks-<euid>` with strict owner/mode checks). Opens with
//!   `O_RDWR | O_CREAT | O_NOFOLLOW | O_CLOEXEC`, verifies `(st_dev, st_ino)` match between
//!   `fstat(fd)` and `lstat(path)` to defeat unlink/replace races, never unlinks the lockfile,
//!   and maintains a `DIRTY`/`CLEAN` crash marker (leaving `DIRTY` on crash, `SIGKILL`, or panic).
//! - **macOS**: Same `flock` + `O_NOFOLLOW | O_CLOEXEC` + inode check + `DIRTY`/`CLEAN` protocol
//!   rooted at `confstr(_CS_DARWIN_USER_TEMP_DIR)/celestial-mail/ota-locks`, fallback
//!   `$HOME/Library/Application Support/CelestialMail/ota-locks`, fallback
//!   `/tmp/celestial-mail-ota-locks-<euid>`.
//! - **Other platforms**: Fails closed with an error. Never silently falls back to a process-local
//!   mutex.

use std::cell::RefCell;
use std::marker::PhantomData;
use std::path::{Component, Path, PathBuf};
use std::sync::{mpsc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use crate::updates::crypto::sha256_bytes;

static GLOBAL_KEYRING_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

/// Shared process-global leaf mutex (rank 5) serializing all OS keyring IPC calls from both
/// `KeyringAnchorTrustStore` and `CredentialVault`. Always acquired strictly AFTER `OtaVaultLock`
/// (rank 4) when called from OTA code.
pub(crate) fn global_keyring_mutex() -> &'static Mutex<()> {
    GLOBAL_KEYRING_LOCK.get_or_init(|| Mutex::new(()))
}

pub const DEFAULT_TX_LOCK_TIMEOUT: Duration = Duration::from_secs(15);
pub const DEFAULT_VAULT_LOCK_TIMEOUT: Duration = Duration::from_secs(15);
pub const DEFAULT_DOWNLOAD_LOCK_TIMEOUT: Duration = Duration::from_millis(100);
pub const MAX_LOCK_TIMEOUT: Duration = Duration::from_secs(60);

const LOCK_IDENTITY_DOMAIN: &[u8] = b"celestial-mail-ota-lock-v1\0";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OtaLockScope {
    Download,
    Tx,
    Vault,
}

impl OtaLockScope {
    pub fn rank(self) -> u8 {
        match self {
            OtaLockScope::Download => 2,
            OtaLockScope::Tx => 3,
            OtaLockScope::Vault => 4,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            OtaLockScope::Download => "download",
            OtaLockScope::Tx => "tx",
            OtaLockScope::Vault => "vault",
        }
    }
}

/// Typed witness proving the current thread holds the cross-process `OtaTxLock` for the target
/// `updates_dir`. Passing `&OtaTxContext<'_>` into protected helpers prevents recursive locking
/// and guarantees persistence/vault/recovery helpers cannot run outside a locked transaction.
pub struct OtaTxContext<'a> {
    lock_id: &'a str,
    abandoned: bool,
    _not_send: PhantomData<*const ()>,
}

impl<'a> OtaTxContext<'a> {
    pub fn from_guard(guard: &'a CrossProcessLockGuard) -> Self {
        debug_assert_eq!(guard.scope, OtaLockScope::Tx);
        Self {
            lock_id: &guard.lock_id,
            abandoned: guard.abandoned,
            _not_send: PhantomData,
        }
    }

    pub fn was_abandoned(&self) -> bool {
        self.abandoned
    }

    pub fn lock_id(&self) -> &str {
        self.lock_id
    }
}

#[derive(Debug, Clone)]
struct HeldLockEntry {
    rank: u8,
    lock_id: String,
    scope: OtaLockScope,
}

thread_local! {
    static HELD_LOCKS: RefCell<Vec<HeldLockEntry>> = const { RefCell::new(Vec::new()) };
}

fn check_and_record_lock_entry(scope: OtaLockScope, lock_id: &str) -> Result<(), String> {
    let rank = scope.rank();
    HELD_LOCKS.with(|cell| {
        let mut held = cell.borrow_mut();
        if held.iter().any(|e| e.lock_id == lock_id) {
            return Err(format!(
                "Recursive acquisition rejected for cross-process OTA lock '{}' ({}).",
                scope.label(),
                lock_id
            ));
        }
        if let Some(conflict) = held.iter().find(|e| e.rank >= rank) {
            return Err(format!(
                "Lock-order inversion rejected: attempted to acquire OTA lock '{}' (rank {rank}) while holding '{}' (rank {}).",
                scope.label(),
                conflict.scope.label(),
                conflict.rank
            ));
        }
        held.push(HeldLockEntry {
            rank,
            lock_id: lock_id.to_string(),
            scope,
        });
        Ok(())
    })
}

fn remove_lock_entry(lock_id: &str) {
    HELD_LOCKS.with(|cell| {
        let mut held = cell.borrow_mut();
        if let Some(pos) = held.iter().rposition(|e| e.lock_id == lock_id) {
            held.remove(pos);
        }
    });
}

/// Ensures lock timeouts are strictly bounded (never unbounded/infinite).
pub fn clamp_lock_timeout(timeout: Duration) -> Duration {
    timeout.min(MAX_LOCK_TIMEOUT)
}

/// Canonicalizes a path for stable cross-process lock identity even when some trailing
/// directories do not exist yet (e.g. `foo/../bar/`, symlinks on existing ancestors, or
/// Windows `\\?\` extended-length prefixes).
pub fn canonicalize_for_lock_identity(path: &Path) -> String {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };

    // Walk upward until we find an existing ancestor that `fs::canonicalize` can resolve.
    // Also follow dangling symlinks (bounded hops) so symlink aliases share the same identity.
    let mut current = abs.clone();
    for _ in 0..16 {
        if let Ok(sym) = std::fs::symlink_metadata(&current) {
            if sym.file_type().is_symlink() {
                if let Ok(target) = std::fs::read_link(&current) {
                    current = if target.is_absolute() {
                        target
                    } else {
                        current.parent().map(|p| p.join(&target)).unwrap_or(target)
                    };
                    continue;
                }
            }
        }
        break;
    }

    let mut existing = current.as_path();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let resolved = loop {
        if existing.exists() {
            if let Ok(canon) = std::fs::canonicalize(existing) {
                break canon;
            }
        }
        if let Ok(sym) = std::fs::symlink_metadata(existing) {
            if sym.file_type().is_symlink() {
                if let Ok(target) = std::fs::read_link(existing) {
                    let next = if target.is_absolute() {
                        target
                    } else {
                        existing.parent().map(|p| p.join(&target)).unwrap_or(target)
                    };
                    if let Ok(canon) = std::fs::canonicalize(&next) {
                        break canon;
                    }
                    break next;
                }
            }
        }
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) if parent != existing => {
                tail.push(name.to_os_string());
                existing = parent;
            }
            _ => break current.clone(),
        }
    };

    let mut combined = resolved;
    // Lexically normalize only the non-existing tail.
    for part in tail.into_iter().rev() {
        for comp in Path::new(&part).components() {
            match comp {
                Component::CurDir => {}
                Component::ParentDir => {
                    combined.pop();
                }
                Component::Normal(s) => combined.push(s),
                _ => {}
            }
        }
    }

    let mut raw = combined.to_string_lossy().into_owned();
    #[cfg(windows)]
    {
        if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
            raw = format!(r"\\{unc}");
        } else if let Some(dos) = raw.strip_prefix(r"\\?\") {
            raw = dos.to_string();
        }
        raw = raw.replace('\\', "/");
        while raw.len() > 3 && raw.ends_with('/') {
            raw.pop();
        }
        raw = raw.to_ascii_lowercase();
    }
    #[cfg(not(windows))]
    {
        while raw.len() > 1 && raw.ends_with('/') {
            raw.pop();
        }
    }
    raw
}

/// Computes a domain-separated 64-lowercase-hex lock identity digest.
pub fn compute_lock_id(scope: OtaLockScope, canonical_target: &str) -> String {
    let mut input = Vec::with_capacity(
        LOCK_IDENTITY_DOMAIN.len() + scope.label().len() + 1 + canonical_target.len(),
    );
    input.extend_from_slice(LOCK_IDENTITY_DOMAIN);
    input.extend_from_slice(scope.label().as_bytes());
    input.push(0);
    input.extend_from_slice(canonical_target.as_bytes());
    let digest = sha256_bytes(&input);
    format!("{}-{}", scope.label(), hex::encode(digest))
}

pub fn lock_id_for_dir(scope: OtaLockScope, updates_dir: &Path) -> String {
    let canonical = canonicalize_for_lock_identity(updates_dir);
    compute_lock_id(scope, &canonical)
}

pub fn lock_id_for_vault_namespace(namespace: &str) -> String {
    compute_lock_id(OtaLockScope::Vault, namespace)
}

/// RAII guard representing an exclusive OS-level cross-process lock.
/// Intentionally `!Send + !Sync` so it cannot be held across `.await` or released on a different
/// thread than the acquiring thread (critical for Windows mutex ownership semantics).
pub struct CrossProcessLockGuard {
    scope: OtaLockScope,
    lock_id: String,
    abandoned: bool,
    inner: Option<PlatformLockHandle>,
    _not_send: PhantomData<*const ()>,
}

impl CrossProcessLockGuard {
    pub fn was_abandoned(&self) -> bool {
        self.abandoned
    }

    pub fn scope(&self) -> OtaLockScope {
        self.scope
    }

    pub fn lock_id(&self) -> &str {
        &self.lock_id
    }
}

impl Drop for CrossProcessLockGuard {
    fn drop(&mut self) {
        if let Some(handle) = self.inner.take() {
            handle.release();
        }
        remove_lock_entry(&self.lock_id);
    }
}

pub fn acquire_tx_lock(
    updates_dir: &Path,
    timeout: Duration,
) -> Result<CrossProcessLockGuard, String> {
    let lock_id = lock_id_for_dir(OtaLockScope::Tx, updates_dir);
    acquire_by_id(OtaLockScope::Tx, lock_id, timeout)
}

pub fn acquire_vault_lock(
    namespace: &str,
    timeout: Duration,
) -> Result<CrossProcessLockGuard, String> {
    let lock_id = lock_id_for_vault_namespace(namespace);
    acquire_by_id(OtaLockScope::Vault, lock_id, timeout)
}

pub fn acquire_download_lock(
    updates_dir: &Path,
    timeout: Duration,
) -> Result<CrossProcessLockGuard, String> {
    let lock_id = lock_id_for_dir(OtaLockScope::Download, updates_dir);
    acquire_by_id(OtaLockScope::Download, lock_id, timeout)
}

fn acquire_by_id(
    scope: OtaLockScope,
    lock_id: String,
    timeout: Duration,
) -> Result<CrossProcessLockGuard, String> {
    let bounded = clamp_lock_timeout(timeout);
    check_and_record_lock_entry(scope, &lock_id)?;
    match acquire_platform_lock(scope, &lock_id, bounded) {
        Ok((handle, abandoned)) => {
            if abandoned {
                tracing::warn!(
                    target: "celestial_ota",
                    "Acquired abandoned cross-process OTA lock '{}' ({lock_id}); previous owner terminated unexpectedly. Forcing authoritative state re-read and reconciliation.",
                    scope.label()
                );
            }
            Ok(CrossProcessLockGuard {
                scope,
                lock_id,
                abandoned,
                inner: Some(handle),
                _not_send: PhantomData,
            })
        }
        Err(err) => {
            remove_lock_entry(&lock_id);
            Err(err)
        }
    }
}

/// Executes a synchronous closure under `OtaTxLock` on a Tokio blocking worker thread so async
/// runtime threads never block waiting for OS locks, disk I/O, or keyring IPC.
pub async fn run_with_tx_lock_async<T, F>(
    updates_dir: PathBuf,
    timeout: Duration,
    f: F,
) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&OtaTxContext<'_>) -> Result<T, String> + Send + 'static,
{
    tokio::task::spawn_blocking(move || {
        let guard = acquire_tx_lock(&updates_dir, timeout)?;
        let ctx = OtaTxContext::from_guard(&guard);
        f(&ctx)
    })
    .await
    .map_err(|e| format!("OTA transaction worker task failed: {e}"))?
}

/// Channel-backed cross-process download lease (`Send + Sync`).
/// Holds `OtaDownloadLock` (rank 2) on a dedicated owner thread across an async download so:
/// 1. No `!Send` OS lock guard crosses `.await`.
/// 2. No Tokio worker thread blocks waiting for or holding the OS lock.
/// 3. Dropping the lease (including future cancellation) immediately releases the OS lock.
/// 4. Process termination causes the OS kernel to release the lock immediately.
pub struct DownloadLease {
    abandoned: bool,
    release_tx: Option<mpsc::Sender<()>>,
    join: Option<thread::JoinHandle<()>>,
}

impl DownloadLease {
    pub async fn try_acquire(updates_dir: PathBuf, timeout: Duration) -> Result<Self, String> {
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel::<Result<bool, String>>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let join = thread::Builder::new()
            .name("celestial-ota-dl-lock".to_string())
            .spawn(move || {
                match acquire_download_lock(&updates_dir, timeout) {
                    Ok(guard) => {
                        let abandoned = guard.was_abandoned();
                        if ready_tx.send(Ok(abandoned)).is_ok() {
                            // Wait until lease owner drops `release_tx` or explicitly releases.
                            let _ = release_rx.recv();
                        }
                        drop(guard);
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                    }
                }
            })
            .map_err(|e| format!("Failed spawning OTA download lock thread: {e}"))?;

        match ready_rx.await {
            Ok(Ok(abandoned)) => Ok(Self {
                abandoned,
                release_tx: Some(release_tx),
                join: Some(join),
            }),
            Ok(Err(e)) => {
                drop(release_tx);
                let _ = join.join();
                Err(e)
            }
            Err(_) => {
                drop(release_tx);
                let _ = join.join();
                Err("OTA download lock thread terminated before reporting status.".to_string())
            }
        }
    }

    pub fn was_abandoned(&self) -> bool {
        self.abandoned
    }

    pub fn release(mut self) {
        self.release_inner();
    }

    fn release_inner(&mut self) {
        drop(self.release_tx.take());
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for DownloadLease {
    fn drop(&mut self) {
        self.release_inner();
    }
}

pub fn windows_tx_mutex_name_for_dir(updates_dir: &Path) -> String {
    let lock_id = lock_id_for_dir(OtaLockScope::Tx, updates_dir);
    let safe_id = lock_id.replace(['\\', '/', ':'], "_");
    format!(r"Local\CelestialMail.OTA.v1.{safe_id}")
}

// ---------------------------------------------------------------------------
// Windows Implementation: Named Mutex with protected user+SYSTEM DACL
// ---------------------------------------------------------------------------

#[cfg(target_os = "windows")]
mod platform {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::null_mut;
    use std::time::Duration;

    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ACCESS_DENIED, ERROR_INVALID_NAME, WAIT_ABANDONED,
        WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

    use super::OtaLockScope;

    pub struct PlatformLockHandle {
        handle: isize,
        scope: OtaLockScope,
        lock_id: String,
    }

    impl PlatformLockHandle {
        pub fn release(self) {
            unsafe {
                let rel_ok = ReleaseMutex(self.handle as _);
                if rel_ok == 0 {
                    let err = GetLastError();
                    tracing::warn!(
                        target: "celestial_ota",
                        "ReleaseMutex failed for OTA lock '{}' ({}): Win32 error {err}",
                        self.scope.label(),
                        self.lock_id
                    );
                }
                let _ = CloseHandle(self.handle as _);
            }
        }
    }

    fn wide_nul(s: &str) -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    pub fn windows_mutex_name(scope: OtaLockScope, lock_id: &str) -> String {
        // `Local\` isolates objects per Windows logon/terminal session and works for standard
        // non-admin users without requiring SeCreateGlobalPrivilege.
        let safe_id = lock_id.replace(['\\', '/', ':'], "_");
        let _ = scope;
        format!(r"Local\CelestialMail.OTA.v1.{safe_id}")
    }

    pub fn acquire_platform_lock(
        scope: OtaLockScope,
        lock_id: &str,
        timeout: Duration,
    ) -> Result<(PlatformLockHandle, bool), String> {
        let mutex_name = windows_mutex_name(scope, lock_id);
        let wide_name = wide_nul(&mutex_name);
        if wide_name.len() > 260 {
            return Err(format!(
                "Windows OTA mutex name exceeds MAX_PATH ({} chars).",
                wide_name.len()
            ));
        }

        // `lpSecurityDescriptor = NULL` applies the OS process token's default DACL
        // (`TokenDefaultDacl`), NOT a permissive NULL DACL. This strictly limits access to the
        // current user, logon SID, package/capability SID (for AppContainer/sandboxed tokens),
        // and SYSTEM — working identically across standard desktop and restricted contexts.
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: null_mut(),
            // Never allow child processes (e.g., installer helpers) to inherit OTA mutex handles.
            bInheritHandle: 0,
        };

        let handle = unsafe { CreateMutexW(&sa, 0, wide_name.as_ptr()) };
        if handle.is_null() {
            let err = unsafe { GetLastError() };
            return match err {
                ERROR_ACCESS_DENIED => Err(format!(
                    "Permission denied creating/opening Windows OTA mutex '{}' ({mutex_name}; Win32 error {err}).",
                    scope.label()
                )),
                ERROR_INVALID_NAME => Err(format!(
                    "Invalid Windows OTA mutex name '{}' ({mutex_name}; Win32 error {err}).",
                    scope.label()
                )),
                _ => Err(format!(
                    "Failed creating/opening Windows OTA mutex '{}' ({mutex_name}; Win32 error {err}).",
                    scope.label()
                )),
            };
        }

        let timeout_ms: u32 = timeout.as_millis().min(u32::MAX as u128 - 1) as u32;
        let wait_res = unsafe { WaitForSingleObject(handle, timeout_ms) };
        match wait_res {
            WAIT_OBJECT_0 => Ok((
                PlatformLockHandle {
                    handle: handle as isize,
                    scope,
                    lock_id: lock_id.to_string(),
                },
                false,
            )),
            WAIT_ABANDONED => Ok((
                PlatformLockHandle {
                    handle: handle as isize,
                    scope,
                    lock_id: lock_id.to_string(),
                },
                true,
            )),
            WAIT_TIMEOUT => {
                unsafe {
                    let _ = CloseHandle(handle);
                }
                Err(format!(
                    "Timed out acquiring Windows cross-process OTA lock '{}' after {}ms.",
                    scope.label(),
                    timeout_ms
                ))
            }
            WAIT_FAILED => {
                let err = unsafe { GetLastError() };
                unsafe {
                    let _ = CloseHandle(handle);
                }
                Err(format!(
                    "Failed waiting for Windows cross-process OTA lock '{}' (Win32 error {err}).",
                    scope.label()
                ))
            }
            other => {
                unsafe {
                    let _ = CloseHandle(handle);
                }
                Err(format!(
                    "Unexpected wait result ({other}) for Windows cross-process OTA lock '{}'.",
                    scope.label()
                ))
            }
        }
    }

    /// Creates a mutex with a restrictive SYSTEM-only DACL strictly for permission-failure tests.
    #[cfg(test)]
    pub fn create_restricted_mutex_for_test(
        scope: OtaLockScope,
        lock_id: &str,
    ) -> Result<isize, String> {
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::Security::Authorization::{
            ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
        };
        use windows_sys::Win32::Security::PSECURITY_DESCRIPTOR;

        let mutex_name = windows_mutex_name(scope, lock_id);
        let wide_name = wide_nul(&mutex_name);
        let wide_sddl = wide_nul("D:P(A;;GA;;;SY)");
        let mut sd: PSECURITY_DESCRIPTOR = null_mut();
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide_sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                null_mut(),
            )
        };
        if ok == 0 || sd.is_null() {
            return Err(format!("SDDL failed: {}", unsafe { GetLastError() }));
        }
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        let handle = unsafe { CreateMutexW(&sa, 0, wide_name.as_ptr()) };
        unsafe {
            let _ = LocalFree(sd);
        }
        if handle.is_null() {
            return Err(format!("CreateMutexW failed: {}", unsafe {
                GetLastError()
            }));
        }
        Ok(handle as isize)
    }

    #[cfg(test)]
    pub fn close_raw_handle_for_test(handle: isize) {
        unsafe {
            let _ = CloseHandle(handle as _);
        }
    }
}

// ---------------------------------------------------------------------------
// Linux & macOS Implementation: `flock` + `O_NOFOLLOW | O_CLOEXEC` + inode check + DIRTY marker
// ---------------------------------------------------------------------------

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod platform {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use super::OtaLockScope;

    const DIRTY_PREFIX: &[u8] = b"DIRTY ";
    const CLEAN_MARKER: &[u8] = b"CLEAN\n";

    pub struct PlatformLockHandle {
        fd: libc::c_int,
        scope: OtaLockScope,
        lock_id: String,
    }

    impl PlatformLockHandle {
        pub fn release(self) {
            unsafe {
                // Intentionally leave DIRTY marker intact when unwinding from a panic so the
                // next acquirer treats the transaction as interrupted/abandoned.
                if !std::thread::panicking() {
                    let _ = write_marker_fd(self.fd, CLEAN_MARKER);
                }
                loop {
                    let rc = libc::flock(self.fd, libc::LOCK_UN);
                    if rc == 0 {
                        break;
                    }
                    let err = std::io::Error::last_os_error();
                    if err.raw_os_error() == Some(libc::EINTR) {
                        continue;
                    }
                    tracing::warn!(
                        target: "celestial_ota",
                        "flock(LOCK_UN) failed for OTA lock '{}' ({}): {err}",
                        self.scope.label(),
                        self.lock_id
                    );
                    break;
                }
                let _ = libc::close(self.fd);
            }
        }
    }

    fn path_to_cstr(path: &Path) -> Result<CString, String> {
        CString::new(path.as_os_str().as_bytes())
            .map_err(|_| format!("Lock path '{}' contains NUL byte.", path.display()))
    }

    fn lstat_path(path: &Path) -> Result<libc::stat, String> {
        let c = path_to_cstr(path)?;
        loop {
            let mut st = unsafe { std::mem::zeroed::<libc::stat>() };
            let rc = unsafe { libc::lstat(c.as_ptr(), &mut st) };
            if rc == 0 {
                return Ok(st);
            }
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            return Err(format!("lstat('{}') failed: {err}", path.display()));
        }
    }

    fn fstat_fd(fd: libc::c_int) -> Result<libc::stat, String> {
        loop {
            let mut st = unsafe { std::mem::zeroed::<libc::stat>() };
            let rc = unsafe { libc::fstat(fd, &mut st) };
            if rc == 0 {
                return Ok(st);
            }
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            return Err(format!("fstat(lock_fd) failed: {err}"));
        }
    }

    fn ensure_dir_chain_non_symlink(base: &Path, subdirs: &[&str]) -> Result<PathBuf, String> {
        let mut cur = base.to_path_buf();
        for sub in subdirs {
            cur.push(sub);
            let c = path_to_cstr(&cur)?;
            let mut st = unsafe { std::mem::zeroed::<libc::stat>() };
            let exists = unsafe { libc::lstat(c.as_ptr(), &mut st) } == 0;
            if !exists {
                let rc = unsafe { libc::mkdir(c.as_ptr(), 0o700) };
                if rc != 0 {
                    let err = std::io::Error::last_os_error();
                    if err.raw_os_error() != Some(libc::EEXIST) {
                        return Err(format!(
                            "Failed creating OTA lock parent dir '{}': {err}",
                            cur.display()
                        ));
                    }
                }
                st = lstat_path(&cur)?;
            }
            let ftype = st.st_mode & libc::S_IFMT;
            if ftype == libc::S_IFLNK || ftype != libc::S_IFDIR {
                return Err(format!(
                    "Refusing symlinked or non-directory OTA lock parent '{}'.",
                    cur.display()
                ));
            }
        }
        Ok(cur)
    }

    fn ensure_private_subdirs(
        base: &Path,
        private_subdirs: &[&str],
        euid: libc::uid_t,
    ) -> Result<PathBuf, String> {
        let mut cur = base.to_path_buf();
        for sub in private_subdirs {
            cur.push(sub);
            let c = path_to_cstr(&cur)?;
            let mut st = unsafe { std::mem::zeroed::<libc::stat>() };
            let exists = unsafe { libc::lstat(c.as_ptr(), &mut st) } == 0;
            if !exists {
                let rc = unsafe { libc::mkdir(c.as_ptr(), 0o700) };
                if rc != 0 {
                    let err = std::io::Error::last_os_error();
                    if err.raw_os_error() != Some(libc::EEXIST) {
                        return Err(format!(
                            "Failed creating private OTA lock dir '{}': {err}",
                            cur.display()
                        ));
                    }
                }
            }
            let st = lstat_path(&cur)?;
            if (st.st_mode & libc::S_IFMT) == libc::S_IFLNK {
                return Err(format!(
                    "Refusing symlinked OTA lock directory '{}'.",
                    cur.display()
                ));
            }
            if (st.st_mode & libc::S_IFMT) != libc::S_IFDIR {
                return Err(format!(
                    "OTA lock directory path '{}' is not a directory.",
                    cur.display()
                ));
            }
            if st.st_uid != euid {
                return Err(format!(
                    "OTA lock directory '{}' is owned by uid {}, expected uid {euid}.",
                    cur.display(),
                    st.st_uid
                ));
            }
            if (st.st_mode & 0o077) != 0 {
                return Err(format!(
                    "OTA lock directory '{}' has overly permissive mode {:o} (expected 0700).",
                    cur.display(),
                    st.st_mode & 0o777
                ));
            }
        }
        Ok(cur)
    }

    fn verify_existing_parent_dir(parent: &Path, euid: libc::uid_t) -> Result<(), String> {
        let st = lstat_path(parent)?;
        if (st.st_mode & libc::S_IFMT) == libc::S_IFLNK
            || (st.st_mode & libc::S_IFMT) != libc::S_IFDIR
        {
            return Err(format!(
                "OTA lock runtime root '{}' is not a real directory.",
                parent.display()
            ));
        }
        if st.st_uid != euid || (st.st_mode & 0o077) != 0 {
            return Err(format!(
                "OTA lock runtime root '{}' is not strictly private to uid {euid}.",
                parent.display()
            ));
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn darwin_user_temp_dir() -> Option<PathBuf> {
        let len = unsafe { libc::confstr(libc::_CS_DARWIN_USER_TEMP_DIR, std::ptr::null_mut(), 0) };
        if len == 0 || len > 4096 {
            return None;
        }
        let mut buf = vec![0u8; len];
        let written = unsafe {
            libc::confstr(
                libc::_CS_DARWIN_USER_TEMP_DIR,
                buf.as_mut_ptr().cast::<libc::c_char>(),
                buf.len(),
            )
        };
        if written == 0 || written > buf.len() {
            return None;
        }
        if let Some(nul) = buf.iter().position(|&b| b == 0) {
            buf.truncate(nul);
        }
        if buf.is_empty() {
            return None;
        }
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        Some(PathBuf::from(OsString::from_vec(buf)))
    }

    fn resolve_lock_dir(euid: libc::uid_t) -> Result<PathBuf, String> {
        let mut errors = Vec::new();

        #[cfg(target_os = "linux")]
        {
            if let Some(xdg) = std::env::var_os("XDG_RUNTIME_DIR") {
                let root = PathBuf::from(xdg);
                if root.is_absolute() {
                    match verify_existing_parent_dir(&root, euid) {
                        Ok(()) => {
                            match ensure_private_subdirs(
                                &root,
                                &["celestial-mail", "ota-locks"],
                                euid,
                            ) {
                                Ok(target) => return Ok(target),
                                Err(e) => errors.push(e),
                            }
                        }
                        Err(e) => errors.push(e),
                    }
                }
            }
            // Fallback to systemd's canonical per-user runtime directory when XDG_RUNTIME_DIR
            // is absent (e.g., cron/SSH/headless helper) to avoid split-brain lock directories.
            let run_user = PathBuf::from(format!("/run/user/{euid}"));
            if run_user.exists() {
                match verify_existing_parent_dir(&run_user, euid) {
                    Ok(()) => {
                        match ensure_private_subdirs(
                            &run_user,
                            &["celestial-mail", "ota-locks"],
                            euid,
                        ) {
                            Ok(target) => return Ok(target),
                            Err(e) => errors.push(e),
                        }
                    }
                    Err(e) => errors.push(e),
                }
            }
            if let Some(home) = std::env::var_os("HOME") {
                let home_p = PathBuf::from(home);
                if home_p.is_absolute() {
                    match ensure_dir_chain_non_symlink(&home_p, &[".local", "state"]) {
                        Ok(state_parent) => {
                            match ensure_private_subdirs(
                                &state_parent,
                                &["celestial-mail", "ota-locks"],
                                euid,
                            ) {
                                Ok(target) => return Ok(target),
                                Err(e) => errors.push(e),
                            }
                        }
                        Err(e) => errors.push(e),
                    }
                }
            }
        }

        #[cfg(target_os = "macos")]
        {
            if let Some(tmp_root) = darwin_user_temp_dir() {
                if tmp_root.is_absolute() {
                    match verify_existing_parent_dir(&tmp_root, euid) {
                        Ok(()) => {
                            match ensure_private_subdirs(
                                &tmp_root,
                                &["celestial-mail", "ota-locks"],
                                euid,
                            ) {
                                Ok(target) => return Ok(target),
                                Err(e) => errors.push(e),
                            }
                        }
                        Err(e) => errors.push(e),
                    }
                }
            }
            if let Some(home) = std::env::var_os("HOME") {
                let home_p = PathBuf::from(home);
                if home_p.is_absolute() {
                    match ensure_dir_chain_non_symlink(&home_p, &["Library", "Application Support"])
                    {
                        Ok(app_support) => {
                            match ensure_private_subdirs(
                                &app_support,
                                &["CelestialMail", "ota-locks"],
                                euid,
                            ) {
                                Ok(target) => return Ok(target),
                                Err(e) => errors.push(e),
                            }
                        }
                        Err(e) => errors.push(e),
                    }
                }
            }
        }

        let fallback_leaf = format!("celestial-mail-ota-locks-{euid}");
        match ensure_private_subdirs(Path::new("/tmp"), &[&fallback_leaf], euid) {
            Ok(fallback) => Ok(fallback),
            Err(e) => {
                errors.push(e);
                Err(format!(
                    "Unable to initialize private cross-process OTA lock directory (fail-closed): {}",
                    errors.join(" | ")
                ))
            }
        }
    }

    fn read_is_dirty_fd(fd: libc::c_int) -> Result<bool, String> {
        let off = unsafe { libc::lseek(fd, 0, libc::SEEK_SET) };
        if off < 0 {
            let err = std::io::Error::last_os_error();
            return Err(format!("lseek(lock_fd) failed: {err}"));
        }
        let mut buf = [0u8; 64];
        let n = loop {
            let rc = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
            if rc >= 0 {
                break rc as usize;
            }
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            return Err(format!("read(lock_fd) failed: {err}"));
        };
        Ok(buf[..n].starts_with(DIRTY_PREFIX))
    }

    fn write_marker_fd(fd: libc::c_int, data: &[u8]) -> Result<(), String> {
        // Write at offset 0 BEFORE truncating so a SIGKILL mid-update never leaves a 0-byte
        // marker that looks non-dirty.
        let off = unsafe { libc::lseek(fd, 0, libc::SEEK_SET) };
        if off < 0 {
            let err = std::io::Error::last_os_error();
            return Err(format!("lseek(lock_fd) failed: {err}"));
        }
        let mut written = 0usize;
        while written < data.len() {
            let rc =
                unsafe { libc::write(fd, data[written..].as_ptr().cast(), data.len() - written) };
            if rc > 0 {
                written += rc as usize;
                continue;
            }
            if rc < 0 {
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                return Err(format!("write(lock_fd) failed: {err}"));
            }
            return Err("Short write updating OTA lock marker.".to_string());
        }
        loop {
            let rc = unsafe { libc::ftruncate(fd, data.len() as libc::off_t) };
            if rc == 0 {
                break;
            }
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            return Err(format!("ftruncate(lock_fd) failed: {err}"));
        }
        Ok(())
    }

    pub fn acquire_platform_lock(
        scope: OtaLockScope,
        lock_id: &str,
        timeout: Duration,
    ) -> Result<(PlatformLockHandle, bool), String> {
        let euid = unsafe { libc::geteuid() };
        let lock_dir = resolve_lock_dir(euid)?;
        let safe_id = lock_id.replace(['/', '\\', ':', '\0'], "_");
        let lock_path = lock_dir.join(format!("{safe_id}.lock"));
        let c_path = path_to_cstr(&lock_path)?;
        let deadline = Instant::now() + timeout;
        let mut backoff = Duration::from_millis(2);

        loop {
            let fd = loop {
                let rc = unsafe {
                    libc::open(
                        c_path.as_ptr(),
                        libc::O_RDWR | libc::O_CREAT | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                        0o600 as libc::c_uint,
                    )
                };
                if rc >= 0 {
                    break rc;
                }
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() == Some(libc::EINTR) {
                    if Instant::now() >= deadline {
                        return Err(format!(
                            "Interrupted and timed out opening OTA lock '{}'.",
                            scope.label()
                        ));
                    }
                    continue;
                }
                return Err(format!(
                    "Failed opening cross-process OTA lockfile '{}': {err}",
                    lock_path.display()
                ));
            };

            let fst = match fstat_fd(fd) {
                Ok(s) => s,
                Err(e) => {
                    unsafe {
                        let _ = libc::close(fd);
                    }
                    return Err(e);
                }
            };
            if (fst.st_mode & libc::S_IFMT) != libc::S_IFREG {
                unsafe {
                    let _ = libc::close(fd);
                }
                return Err(format!(
                    "Refusing non-regular OTA lockfile '{}'.",
                    lock_path.display()
                ));
            }
            if fst.st_uid != euid || (fst.st_mode & 0o077) != 0 {
                unsafe {
                    let _ = libc::close(fd);
                }
                return Err(format!(
                    "OTA lockfile '{}' has unsafe ownership/permissions (uid={}, mode={:o}).",
                    lock_path.display(),
                    fst.st_uid,
                    fst.st_mode & 0o777
                ));
            }
            if fst.st_nlink > 1 {
                unsafe {
                    let _ = libc::close(fd);
                }
                return Err(format!(
                    "Refusing hardlinked OTA lockfile '{}' (nlink={}).",
                    lock_path.display(),
                    fst.st_nlink
                ));
            }

            let flock_rc = unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) };
            if flock_rc == 0 {
                // Verify the locked inode is still the path on disk (defeats unlink/replace races).
                match lstat_path(&lock_path) {
                    Ok(lst) if lst.st_dev == fst.st_dev && lst.st_ino == fst.st_ino => {
                        let abandoned = match read_is_dirty_fd(fd) {
                            Ok(dirty) => dirty,
                            Err(e) => {
                                unsafe {
                                    let _ = libc::flock(fd, libc::LOCK_UN);
                                    let _ = libc::close(fd);
                                }
                                return Err(e);
                            }
                        };
                        let dirty_marker = format!("DIRTY pid={}\n", std::process::id());
                        if let Err(e) = write_marker_fd(fd, dirty_marker.as_bytes()) {
                            unsafe {
                                let _ = libc::flock(fd, libc::LOCK_UN);
                                let _ = libc::close(fd);
                            }
                            return Err(e);
                        }
                        return Ok((
                            PlatformLockHandle {
                                fd,
                                scope,
                                lock_id: lock_id.to_string(),
                            },
                            abandoned,
                        ));
                    }
                    _ => {
                        unsafe {
                            let _ = libc::flock(fd, libc::LOCK_UN);
                            let _ = libc::close(fd);
                        }
                        if Instant::now() >= deadline {
                            return Err(format!(
                                "Timed out acquiring stable OTA lockfile '{}' after inode replacement.",
                                scope.label()
                            ));
                        }
                        continue;
                    }
                }
            }

            let err = std::io::Error::last_os_error();
            unsafe {
                let _ = libc::close(fd);
            }
            match err.raw_os_error() {
                Some(libc::EINTR) => {
                    if Instant::now() >= deadline {
                        return Err(format!(
                            "Interrupted and timed out acquiring cross-process OTA lock '{}'.",
                            scope.label()
                        ));
                    }
                }
                Some(libc::EWOULDBLOCK) | Some(libc::EAGAIN) => {
                    let now = Instant::now();
                    if now >= deadline {
                        return Err(format!(
                            "Timed out acquiring cross-process OTA lock '{}' after {}ms.",
                            scope.label(),
                            timeout.as_millis()
                        ));
                    }
                    let remaining = deadline.saturating_duration_since(now);
                    std::thread::sleep(backoff.min(remaining));
                    backoff = (backoff * 2).min(Duration::from_millis(25));
                }
                _ => {
                    return Err(format!(
                        "Failed acquiring cross-process OTA lock '{}' via flock: {err}",
                        scope.label()
                    ));
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Unsupported Platforms: strict fail-closed (no process-local mutex fallback)
// ---------------------------------------------------------------------------

#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
mod platform {
    use std::time::Duration;

    use super::OtaLockScope;

    pub struct PlatformLockHandle;

    impl PlatformLockHandle {
        pub fn release(self) {}
    }

    pub fn acquire_platform_lock(
        scope: OtaLockScope,
        _lock_id: &str,
        _timeout: Duration,
    ) -> Result<(PlatformLockHandle, bool), String> {
        Err(format!(
            "Cross-process OTA locking ('{}') is not supported on this operating system (fail-closed; no process-local fallback).",
            scope.label()
        ))
    }
}

use platform::{acquire_platform_lock, PlatformLockHandle};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_lock_identity_normalizes_aliasing_and_separates_scopes() {
        let tmp = std::env::temp_dir().join(format!(
            "celestial-lock-canon-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let updates = tmp.join("Updates");
        std::fs::create_dir_all(&updates).unwrap();

        let alias_nested = tmp.join("other").join("..").join("Updates");
        let id_tx_a = lock_id_for_dir(OtaLockScope::Tx, &updates);
        let id_tx_b = lock_id_for_dir(OtaLockScope::Tx, &alias_nested);
        let id_dl = lock_id_for_dir(OtaLockScope::Download, &updates);
        assert_eq!(id_tx_a, id_tx_b);
        assert_ne!(id_tx_a, id_dl);

        #[cfg(windows)]
        {
            let upper = PathBuf::from(updates.to_string_lossy().to_ascii_uppercase());
            assert_eq!(id_tx_a, lock_id_for_dir(OtaLockScope::Tx, &upper));
            let extended = PathBuf::from(format!(r"\\?\{}", updates.display()));
            assert_eq!(id_tx_a, lock_id_for_dir(OtaLockScope::Tx, &extended));
        }

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn lock_rejects_recursive_acquisition_and_order_inversions() {
        let tmp = std::env::temp_dir().join(format!(
            "celestial-lock-order-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let updates = tmp.join("Updates");
        std::fs::create_dir_all(&updates).unwrap();

        // Valid ascending order: Download (2) -> Tx (3) -> Vault (4).
        let dl = acquire_download_lock(&updates, Duration::from_secs(2)).unwrap();
        let tx = acquire_tx_lock(&updates, Duration::from_secs(2)).unwrap();
        let vault = acquire_vault_lock("testns0123456789", Duration::from_secs(2)).unwrap();

        // Recursive Tx rejected.
        let rec_err = acquire_tx_lock(&updates, Duration::from_millis(50))
            .err()
            .expect("recursive Tx lock must fail");
        assert!(rec_err.contains("Recursive"), "got: {rec_err}");

        // Inverted Vault (4) -> Tx (3) rejected.
        drop(tx);
        let inv_err = acquire_tx_lock(&updates, Duration::from_millis(50))
            .err()
            .expect("inverted lock order must fail");
        assert!(inv_err.contains("Lock-order inversion"), "got: {inv_err}");

        drop(vault);
        drop(dl);

        // After releasing all guards, acquisition succeeds again cleanly.
        let _tx2 = acquire_tx_lock(&updates, Duration::from_secs(2)).unwrap();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_mutex_timeout_and_permission_denied_fail_closed() {
        let tmp = std::env::temp_dir().join(format!(
            "celestial-lock-win-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let updates = tmp.join("Updates");
        std::fs::create_dir_all(&updates).unwrap();

        // Timeout test across two threads holding same Windows named mutex.
        let g = acquire_tx_lock(&updates, Duration::from_secs(2)).unwrap();
        let updates_c = updates.clone();
        let err =
            thread::spawn(move || acquire_tx_lock(&updates_c, Duration::from_millis(120)).err())
                .join()
                .unwrap()
                .expect("second thread must time out");
        assert!(err.contains("Timed out"), "got: {err}");
        drop(g);

        // Real OS ERROR_ACCESS_DENIED test via SYSTEM-only DACL mutex.
        let perm_id = format!("tx-perm-test-{}", uuid::Uuid::new_v4().simple());
        let h = platform::create_restricted_mutex_for_test(OtaLockScope::Tx, &perm_id)
            .expect("creating SYSTEM-only DACL test mutex must succeed");
        let err = acquire_by_id(OtaLockScope::Tx, perm_id, Duration::from_millis(100))
            .err()
            .expect("SYSTEM-only DACL mutex must fail with access denied");
        assert!(
            err.to_ascii_lowercase().contains("permission denied")
                || err.to_ascii_lowercase().contains("access denied"),
            "got: {err}"
        );
        platform::close_raw_handle_for_test(h);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn unix_flock_permissions_symlink_hardlink_and_dirty_recovery() {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::PermissionsExt;

        let euid = unsafe { libc::geteuid() };
        let base = std::env::temp_dir().join(format!(
            "celestial-lock-unix-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&base).unwrap();
        std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700)).unwrap();

        // 1. Symlinked lock directory rejected.
        let real_dir = base.join("real");
        std::fs::create_dir_all(&real_dir).unwrap();
        std::fs::set_permissions(&real_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let sym_dir = base.join("symdir");
        std::os::unix::fs::symlink(&real_dir, &sym_dir).unwrap();
        let sym_err = platform::ensure_private_subdirs(&base, &["symdir"], euid)
            .expect_err("symlinked lock dir must be rejected");
        assert!(sym_err.contains("symlink"), "got: {sym_err}");

        // 2. Overly permissive lock directory (0755) rejected.
        let open_dir = base.join("opendir");
        std::fs::create_dir_all(&open_dir).unwrap();
        std::fs::set_permissions(&open_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let perm_dir_err = platform::ensure_private_subdirs(&base, &["opendir"], euid)
            .expect_err("0755 lock dir must be rejected");
        assert!(perm_dir_err.contains("permissive"), "got: {perm_dir_err}");

        // 3. Symlinked lockfile rejected by O_NOFOLLOW.
        let updates = base.join("Updates");
        std::fs::create_dir_all(&updates).unwrap();
        let lock_dir = platform::resolve_lock_dir(euid).unwrap();
        let bad_sym_id = format!("tx-sym-{}", uuid::Uuid::new_v4().simple());
        let bad_sym_path = lock_dir.join(format!("{bad_sym_id}.lock"));
        let target_file = base.join("target");
        std::fs::write(&target_file, b"").unwrap();
        std::os::unix::fs::symlink(&target_file, &bad_sym_path).unwrap();
        assert!(acquire_by_id(OtaLockScope::Tx, bad_sym_id, Duration::from_millis(100)).is_err());
        let _ = std::fs::remove_file(&bad_sym_path);

        // 4. Unsafe 0644 lockfile permissions rejected.
        let bad_perm_id = format!("tx-perm-{}", uuid::Uuid::new_v4().simple());
        let bad_perm_path = lock_dir.join(format!("{bad_perm_id}.lock"));
        std::fs::write(&bad_perm_path, b"CLEAN\n").unwrap();
        std::fs::set_permissions(&bad_perm_path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let perm_err = acquire_by_id(OtaLockScope::Tx, bad_perm_id, Duration::from_millis(100))
            .err()
            .expect("0644 lockfile must be rejected");
        assert!(
            perm_err.contains("unsafe ownership/permissions"),
            "got: {perm_err}"
        );
        let _ = std::fs::remove_file(&bad_perm_path);

        // 5. Hardlinked lockfile rejected.
        let hard_id = format!("tx-hard-{}", uuid::Uuid::new_v4().simple());
        let hard_path = lock_dir.join(format!("{hard_id}.lock"));
        std::fs::write(&hard_path, b"CLEAN\n").unwrap();
        std::fs::set_permissions(&hard_path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let hard_alias = base.join("hard_alias");
        std::fs::hard_link(&hard_path, &hard_alias).unwrap();
        let hard_err = acquire_by_id(OtaLockScope::Tx, hard_id, Duration::from_millis(100))
            .err()
            .expect("hardlinked lockfile must be rejected");
        assert!(hard_err.contains("hardlinked"), "got: {hard_err}");
        let _ = std::fs::remove_file(&hard_alias);
        let _ = std::fs::remove_file(&hard_path);

        // 6. DIRTY marker triggers abandoned=true, clean drop resets to CLEAN.
        let dirty_id = format!("tx-dirty-{}", uuid::Uuid::new_v4().simple());
        let dirty_path = lock_dir.join(format!("{dirty_id}.lock"));
        let _ = std::ffi::CString::new(dirty_path.as_os_str().as_bytes()).unwrap();
        std::fs::write(&dirty_path, b"DIRTY pid=99999\n").unwrap();
        std::fs::set_permissions(&dirty_path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let g1 = acquire_by_id(OtaLockScope::Tx, dirty_id.clone(), Duration::from_secs(1)).unwrap();
        assert!(
            g1.was_abandoned(),
            "DIRTY lockfile must report abandoned=true"
        );
        drop(g1);
        let g2 = acquire_by_id(OtaLockScope::Tx, dirty_id, Duration::from_secs(1)).unwrap();
        assert!(
            !g2.was_abandoned(),
            "clean release must reset marker to CLEAN"
        );
        drop(g2);
        let _ = std::fs::remove_file(&dirty_path);

        let _ = std::fs::remove_dir_all(&base);
    }
}
