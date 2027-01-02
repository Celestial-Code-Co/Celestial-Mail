//! Platform-specific safe installation, verified backup/rollback, and post-restart tracking.
//! Strictly validates OS/package compatibility, refuses unknown package types, re-verifies
//! SHA-256 immediately before launch, and writes structured install status for post-restart checks.

#[cfg(unix)]
use std::fs::File;
use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::updates::cross_process_lock::windows_tx_mutex_name_for_dir;
use crate::updates::crypto::{constant_time_eq, sha256_file_hex};
use crate::updates::fs_safety::{
    ensure_dir_no_reparse, open_regular_file_read_no_reparse, verify_dir_no_reparse,
    verify_file_no_reparse,
};
use crate::updates::manifest::parse_semver_strict;

pub struct InstallPlan {
    pub staged_path: PathBuf,
    pub package_kind: String,
    pub expected_sha256: String,
    pub version: String,
    pub build_number: u64,
    pub restart_after: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstallStatusRecord {
    /// "scheduled" | "installer_succeeded" | "installer_failed" | "helper_error"
    pub state: String,
    pub target_version: String,
    pub target_build: u64,
    pub exit_code: Option<i32>,
    pub error: Option<String>,
    pub restart_error: Option<String>,
    pub timestamp_ms: i64,
}

pub fn install_status_path(updates_dir: &Path) -> PathBuf {
    updates_dir.join("install_status.json")
}

/// Ensures the package type is strictly permitted for the given target OS.
pub fn validate_install_compatibility(target_os: &str, package_kind: &str) -> Result<(), String> {
    let os_l = target_os.trim().to_ascii_lowercase();
    let kind_l = package_kind.trim().to_ascii_lowercase();
    let ok = matches!(
        (os_l.as_str(), kind_l.as_str()),
        ("windows", "inno_installer") | ("linux", "appimage" | "deb" | "rpm")
    );
    if !ok {
        return Err(format!(
            "Refusing to install unsupported package kind '{package_kind}' on OS '{target_os}'."
        ));
    }
    Ok(())
}

/// Ensures a file path contains no control/newline characters before script interpolation.
pub fn validate_path_no_control_chars(path: &Path) -> Result<String, String> {
    let s = path.to_string_lossy().into_owned();
    if s.is_empty() || s.chars().any(char::is_control) {
        return Err("Refusing unsafe path containing control characters".to_string());
    }
    Ok(s)
}

/// Re-verifies the staged package checksum immediately prior to installation (prevents TOCTOU tampering).
pub fn verify_staged_package(path: &Path, expected_sha256: &str) -> Result<u64, String> {
    verify_file_no_reparse(path).map_err(|e| format!("Staged update package rejected: {e}"))?;
    let expected = expected_sha256.trim().to_ascii_lowercase();
    if expected.len() != 64 || hex::decode(&expected).is_err() {
        return Err("Staged update expected SHA-256 digest is malformed.".to_string());
    }
    let (actual_hex, size) = sha256_file_hex(path)?;
    if !constant_time_eq(
        actual_hex.to_ascii_lowercase().as_bytes(),
        expected.as_bytes(),
    ) {
        return Err(
            "Staged update package failed pre-install SHA-256 integrity check.".to_string(),
        );
    }
    Ok(size)
}

const MAX_INSTALL_STATUS_BYTES: u64 = 64 * 1024;
const MAX_BACKUP_SIDECAR_BYTES: u64 = 4096;
const PENDING_INSTALL_DIR_NAME: &str = "pending_install";

fn read_bounded_string(path: &Path, max_bytes: u64) -> Result<String, String> {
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
    String::from_utf8(buf).map_err(|_| format!("File '{}' is not valid UTF-8.", path.display()))
}

fn atomic_write_bytes(dir: &Path, target_name: &str, bytes: &[u8]) -> Result<(), String> {
    let target = dir.join(target_name);
    let tmp = dir.join(format!(
        ".{target_name}.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(|e| format!("Failed creating temp file '{target_name}': {e}"))?;
    let write_res = (|| -> Result<(), String> {
        f.write_all(bytes)
            .map_err(|e| format!("Failed writing temp file '{target_name}': {e}"))?;
        f.flush()
            .map_err(|e| format!("Failed flushing temp file '{target_name}': {e}"))?;
        f.sync_all()
            .map_err(|e| format!("Failed syncing temp file '{target_name}': {e}"))?;
        Ok(())
    })();
    drop(f);
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&tmp, &target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("Failed replacing '{target_name}': {e}"));
    }
    sync_parent_dir(dir)?;
    Ok(())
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

fn copy_and_sync_new(src: &Path, dst: &Path) -> Result<String, String> {
    let mut input = open_regular_file_read_no_reparse(src).map_err(|e| {
        format!(
            "Refusing unsafe source '{}' for immutable install snapshot: {e}",
            src.display()
        )
    })?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dst)
        .map_err(|e| {
            format!(
                "Failed creating unique install snapshot '{}': {e}",
                dst.display()
            )
        })?;
    let copy_res = (|| -> Result<(), String> {
        std::io::copy(&mut input, &mut output).map_err(|e| {
            format!(
                "Failed copying '{}' to '{}': {e}",
                src.display(),
                dst.display()
            )
        })?;
        output
            .flush()
            .map_err(|e| format!("Failed flushing '{}': {e}", dst.display()))?;
        output
            .sync_all()
            .map_err(|e| format!("Failed syncing '{}': {e}", dst.display()))?;
        Ok(())
    })();
    drop(output);
    drop(input);
    if let Err(e) = copy_res {
        let _ = std::fs::remove_file(dst);
        return Err(e);
    }
    let (hash, _) = sha256_file_hex(dst)?;
    Ok(hash)
}

/// Writes an install status record atomically using `create_new` temp file + `sync_all()` +
/// rename + parent-directory sync.
pub fn write_install_status(
    updates_dir: &Path,
    record: &InstallStatusRecord,
) -> Result<(), String> {
    ensure_dir_no_reparse(updates_dir).map_err(|e| format!("Failed verifying updates dir: {e}"))?;
    let target = install_status_path(updates_dir);
    let tmp = updates_dir.join(format!(
        ".install_status.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let json = serde_json::to_string_pretty(record)
        .map_err(|e| format!("Failed serializing install status: {e}"))?;
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(|e| format!("Failed creating temp install status file: {e}"))?;
    let write_res = (|| -> Result<(), String> {
        f.write_all(json.as_bytes())
            .map_err(|e| format!("Failed writing temp install status file: {e}"))?;
        f.flush()
            .map_err(|e| format!("Failed flushing temp install status file: {e}"))?;
        f.sync_all()
            .map_err(|e| format!("Failed syncing temp install status file: {e}"))?;
        Ok(())
    })();
    drop(f);
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&tmp, &target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("Failed replacing install_status.json: {e}"));
    }
    sync_parent_dir(updates_dir)?;
    Ok(())
}

pub fn read_install_status(updates_dir: &Path) -> Option<InstallStatusRecord> {
    let path = install_status_path(updates_dir);
    let raw = read_bounded_string(&path, MAX_INSTALL_STATUS_BYTES).ok()?;
    // Strip optional UTF-8 BOM (Windows PowerShell 5.1 writes BOM on `-Encoding utf8`).
    serde_json::from_str(raw.trim_start_matches('\u{feff}')).ok()
}

pub fn clear_install_status(updates_dir: &Path) {
    let _ = std::fs::remove_file(install_status_path(updates_dir));
    let _ = sync_parent_dir(updates_dir);
}

/// Replaces a Linux AppImage atomically with a verified `.bak` backup + `.bak.sha256` sidecar
/// and `0755` executable mode. Existing `.bak` is NOT removed until the new backup is verified.
pub fn replace_appimage_with_rollback(
    current_appimage: &Path,
    new_appimage: &Path,
    expected_sha256: &str,
) -> Result<PathBuf, String> {
    verify_staged_package(new_appimage, expected_sha256)?;
    let parent = current_appimage
        .parent()
        .ok_or("Invalid AppImage path (missing parent directory)")?;
    let name = current_appimage
        .file_name()
        .ok_or("Invalid AppImage filename")?
        .to_string_lossy();
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let backup_path = parent.join(format!("{name}.bak"));
    let backup_tmp = parent.join(format!(".{name}.bak.{nonce}.tmp"));
    let backup_sha_name = format!("{name}.bak.sha256");
    let staging_path = parent.join(format!(".{name}.new.{nonce}.tmp"));

    // 1. Copy and verify the new backup BEFORE touching existing `.bak` or live binary.
    if current_appimage.exists() {
        verify_file_no_reparse(current_appimage).map_err(|e| {
            format!("Refusing to replace symlink, reparse point, or non-regular AppImage path: {e}")
        })?;
        let (orig_sha, _) = sha256_file_hex(current_appimage)?;
        let bak_sha = match copy_and_sync_new(current_appimage, &backup_tmp) {
            Ok(h) => h,
            Err(e) => {
                let _ = std::fs::remove_file(&backup_tmp);
                return Err(format!("Failed creating AppImage rollback backup: {e}"));
            }
        };
        if !constant_time_eq(bak_sha.as_bytes(), orig_sha.as_bytes()) {
            let _ = std::fs::remove_file(&backup_tmp);
            return Err("AppImage backup integrity verification failed.".to_string());
        }
        std::fs::rename(&backup_tmp, &backup_path).map_err(|e| {
            let _ = std::fs::remove_file(&backup_tmp);
            format!("Failed finalizing AppImage rollback backup: {e}")
        })?;
        atomic_write_bytes(parent, &backup_sha_name, format!("{bak_sha}\n").as_bytes())
            .map_err(|e| format!("Failed writing AppImage backup checksum sidecar: {e}"))?;
    }

    // 2. Stage and verify the new AppImage on the same filesystem.
    let staged_sha = match copy_and_sync_new(new_appimage, &staging_path) {
        Ok(h) => h,
        Err(e) => {
            let _ = std::fs::remove_file(&staging_path);
            return Err(format!("Failed staging new AppImage: {e}"));
        }
    };
    if !constant_time_eq(
        staged_sha.to_ascii_lowercase().as_bytes(),
        expected_sha256.trim().to_ascii_lowercase().as_bytes(),
    ) {
        let _ = std::fs::remove_file(&staging_path);
        return Err("Staged AppImage copy failed SHA-256 verification.".to_string());
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&staging_path, std::fs::Permissions::from_mode(0o755)).map_err(
            |e| {
                let _ = std::fs::remove_file(&staging_path);
                format!("Failed marking new AppImage executable: {e}")
            },
        )?;
    }

    // 3. Atomic swap into place.
    if let Err(err) = std::fs::rename(&staging_path, current_appimage) {
        let _ = std::fs::remove_file(&staging_path);
        if !current_appimage.exists() && backup_path.is_file() {
            let _ = rollback_appimage(current_appimage, &backup_path);
        }
        return Err(format!("Failed swapping AppImage atomically: {err}"));
    }
    sync_parent_dir(parent)?;

    // 4. Post-swap verification; roll back immediately on mismatch or read error.
    match sha256_file_hex(current_appimage) {
        Ok((after_sha, _))
            if constant_time_eq(
                after_sha.to_ascii_lowercase().as_bytes(),
                expected_sha256.trim().to_ascii_lowercase().as_bytes(),
            ) => {}
        Ok(_) => {
            let _ = rollback_appimage(current_appimage, &backup_path);
            return Err("Installed AppImage failed post-swap integrity check; rolled back.".into());
        }
        Err(e) => {
            let _ = rollback_appimage(current_appimage, &backup_path);
            return Err(format!(
                "Installed AppImage post-swap read failed ({e}); rolled back."
            ));
        }
    }
    Ok(backup_path)
}

/// Restores the `.bak` rollback copy of an AppImage after verifying its `.bak.sha256` sidecar
/// when present. Uses atomic staging + rename rather than truncating the live binary directly.
pub fn rollback_appimage(current_appimage: &Path, backup_path: &Path) -> Result<(), String> {
    verify_file_no_reparse(backup_path)
        .map_err(|e| format!("AppImage rollback backup unavailable or unsafe: {e}"))?;
    let mut sha_os = backup_path.as_os_str().to_os_string();
    sha_os.push(".sha256");
    let backup_sha_path = PathBuf::from(sha_os);
    let (actual_bak_sha, _) = sha256_file_hex(backup_path)?;
    if backup_sha_path.exists() {
        let expected = read_bounded_string(&backup_sha_path, MAX_BACKUP_SIDECAR_BYTES)
            .map_err(|e| format!("Failed reading backup checksum sidecar: {e}"))?;
        if !constant_time_eq(
            actual_bak_sha.to_ascii_lowercase().as_bytes(),
            expected.trim().to_ascii_lowercase().as_bytes(),
        ) {
            return Err(
                "AppImage rollback backup failed SHA-256 verification; refusing unsafe restore."
                    .to_string(),
            );
        }
    } else {
        return Err(
            "AppImage rollback backup checksum sidecar is missing; refusing unverified restore."
                .to_string(),
        );
    }
    let parent = current_appimage
        .parent()
        .ok_or("Invalid AppImage path (missing parent directory)")?;
    let name = current_appimage
        .file_name()
        .ok_or("Invalid AppImage filename")?
        .to_string_lossy();
    let restore_tmp = parent.join(format!(
        ".{name}.restore.{}.tmp",
        uuid::Uuid::new_v4().simple()
    ));
    let restored_sha = copy_and_sync_new(backup_path, &restore_tmp)?;
    if !constant_time_eq(restored_sha.as_bytes(), actual_bak_sha.as_bytes()) {
        let _ = std::fs::remove_file(&restore_tmp);
        return Err("AppImage restore staging failed verification.".to_string());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&restore_tmp, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("Failed setting executable bit on restored AppImage: {e}"))?;
    }
    std::fs::rename(&restore_tmp, current_appimage).map_err(|e| {
        let _ = std::fs::remove_file(&restore_tmp);
        format!("Failed restoring AppImage backup atomically: {e}")
    })?;
    sync_parent_dir(parent)?;
    Ok(())
}

/// Safely single-quotes a path for POSIX shells so special characters cannot trigger injection.
fn posix_shell_quote(raw: &str) -> String {
    format!("'{}'", raw.replace('\'', "'\\''"))
}

/// Returns a safe manual native package-manager upgrade command for Linux `deb`/`rpm` packages.
/// Never executes unknown package types.
pub fn linux_package_install_command(
    staged_path: &Path,
    package_kind: &str,
) -> Result<String, String> {
    let p = validate_path_no_control_chars(staged_path)?;
    let quoted = posix_shell_quote(&p);
    match package_kind.trim().to_ascii_lowercase().as_str() {
        "deb" => Ok(format!("sudo apt install -y {quoted}")),
        "rpm" => Ok(format!("sudo dnf install -y {quoted}")),
        "appimage" => Ok(format!("chmod +x {quoted} && {quoted}")),
        other => Err(format!(
            "Unsupported Linux package kind '{other}'. Refusing to suggest or execute arbitrary commands."
        )),
    }
}

/// Escapes all ASCII and Unicode single-quote delimiters recognized by Windows PowerShell 5.1.
fn ps_single_quote_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' => {
                out.push(ch);
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

/// Builds the hardened Windows PowerShell detached updater script.
/// Exposed for unit testing without spawning the installer.
#[allow(clippy::too_many_arguments)]
pub fn build_windows_updater_script(
    target_pid: u32,
    installer_path: &Path,
    expected_sha256: &str,
    exe_path: &Path,
    updates_dir: &Path,
    target_version: &str,
    target_build: u64,
    restart_after: bool,
) -> Result<String, String> {
    let installer_s = ps_single_quote_escape(&validate_path_no_control_chars(installer_path)?);
    let exe_s = ps_single_quote_escape(&validate_path_no_control_chars(exe_path)?);
    let updates_prefix = format!(
        "{}\\",
        ps_single_quote_escape(
            validate_path_no_control_chars(updates_dir)?.trim_end_matches(['\\', '/'])
        )
    );
    let expected = expected_sha256.trim().to_ascii_lowercase();
    if expected.len() != 64 || hex::decode(&expected).is_err() {
        return Err("Invalid expected SHA-256 for Windows updater script".to_string());
    }
    // Strictly validate target_version as canonicalizable SemVer before script embedding.
    let parsed_ver = parse_semver_strict(target_version)?;
    let ver_s = ps_single_quote_escape(&parsed_ver.to_string());
    let log_path = updates_dir.join("last_install.log");
    let log_quoted =
        ps_single_quote_escape(&validate_path_no_control_chars(&log_path)?).replace('"', "");
    let status_path = install_status_path(updates_dir);
    let status_s = ps_single_quote_escape(&validate_path_no_control_chars(&status_path)?);
    let pending_dir_prefix = format!(
        "{}\\",
        ps_single_quote_escape(
            validate_path_no_control_chars(&updates_dir.join(PENDING_INSTALL_DIR_NAME))?
                .trim_end_matches(['\\', '/'])
        )
    );
    let tx_mutex_name = ps_single_quote_escape(&windows_tx_mutex_name_for_dir(updates_dir));
    let restart_flag = if restart_after { "$true" } else { "$false" };

    Ok(format!(
        "$ErrorActionPreference = 'Stop'\n\
         $targetPid = {target_pid}\n\
         $installer = '{installer_s}'\n\
         $expectedSha = '{expected}'\n\
         $exePath = '{exe_s}'\n\
         $statusPath = '{status_s}'\n\
         $updatesPrefix = '{updates_prefix}'\n\
         $pendingDirPrefix = '{pending_dir_prefix}'\n\
         $txMutexName = '{tx_mutex_name}'\n\
         $restartAfter = {restart_flag}\n\
         $scriptPath = $MyInvocation.MyCommand.Path\n\
         function Invoke-WithOtaTxLock([scriptblock]$Action) {{\n\
           $mutex = New-Object System.Threading.Mutex($false, $txMutexName)\n\
           $acquired = $false\n\
           try {{\n\
             try {{\n\
               $acquired = $mutex.WaitOne(15000)\n\
             }} catch [System.Threading.AbandonedMutexException] {{\n\
               $acquired = $true\n\
             }}\n\
             if (-not $acquired) {{ throw 'Timed out acquiring OTA cross-process mutex in updater helper' }}\n\
             & $Action\n\
           }} finally {{\n\
             if ($acquired) {{ try {{ $mutex.ReleaseMutex() }} catch {{}} }}\n\
             $mutex.Dispose()\n\
           }}\n\
         }}\n\
         function Test-UnsafeReparsePoint([string]$TargetPath) {{\n\
           $item = Get-Item -LiteralPath $TargetPath -Force\n\
           if (-not [string]::IsNullOrEmpty($item.LinkType)) {{ return $true }}\n\
           if (($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {{\n\
             $fsutil = Join-Path $env:SystemRoot 'System32\\fsutil.exe'\n\
             if (-not (Test-Path -LiteralPath $fsutil -PathType Leaf)) {{ return $true }}\n\
             $out = (& $fsutil reparsepoint query $TargetPath 2>$null | Out-String)\n\
             if ($LASTEXITCODE -ne 0 -or $out -notmatch '0x([0-9a-fA-F]{{8}})') {{ return $true }}\n\
             $tag = [Convert]::ToUInt32($Matches[1], 16)\n\
             if (($tag -band [uint32]0x20000000) -ne 0) {{ return $true }}\n\
             $isCloud = (($tag -band [uint32]0xFFFF0FFF) -eq [uint32]0x9000001A) -or ($tag -eq [uint32]0x80000021)\n\
             $isDedupOrWof = ($tag -eq [uint32]0x80000013) -or ($tag -eq [uint32]0x80000017)\n\
             if (-not ($isCloud -or $isDedupOrWof)) {{ return $true }}\n\
           }}\n\
           return $false\n\
         }}\n\
         function Write-InstallStatus([string]$state, $exitCode, [string]$errMsg, [string]$restartErr) {{\n\
           $obj = [ordered]@{{\n\
             state = $state\n\
             target_version = '{ver_s}'\n\
             target_build = {target_build}\n\
             exit_code = $exitCode\n\
             error = if ([string]::IsNullOrEmpty($errMsg)) {{ $null }} else {{ $errMsg }}\n\
             restart_error = if ([string]::IsNullOrEmpty($restartErr)) {{ $null }} else {{ $restartErr }}\n\
             timestamp_ms = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()\n\
           }}\n\
           $json = $obj | ConvertTo-Json -Depth 4\n\
           $utf8NoBom = New-Object System.Text.UTF8Encoding($false)\n\
           Invoke-WithOtaTxLock {{\n\
             $tmp = \"$statusPath.$([Guid]::NewGuid().ToString('N')).tmp\"\n\
             $bytes = $utf8NoBom.GetBytes($json)\n\
             $fs = New-Object System.IO.FileStream($tmp, [System.IO.FileMode]::CreateNew, [System.IO.FileAccess]::Write, [System.IO.FileShare]::None)\n\
             try {{ $fs.Write($bytes, 0, $bytes.Length); $fs.Flush($true) }} finally {{ $fs.Dispose() }}\n\
             if (Test-Path -LiteralPath $statusPath -PathType Leaf) {{\n\
               if (Test-UnsafeReparsePoint $statusPath) {{\n\
                 Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue\n\
                 throw 'Refusing to replace linked or unsafe reparse install_status.json path'\n\
               }}\n\
               [System.IO.File]::Replace($tmp, $statusPath, $null)\n\
             }} else {{\n\
               Move-Item -LiteralPath $tmp -Destination $statusPath\n\
             }}\n\
           }}\n\
         }}\n\
         $pkgLockStream = $null\n\
         try {{\n\
           for ($i = 0; $i -lt 300; $i++) {{\n\
             if (-not (Get-Process -Id $targetPid -ErrorAction SilentlyContinue)) {{ break }}\n\
             Start-Sleep -Milliseconds 250\n\
           }}\n\
           if (Get-Process -Id $targetPid -ErrorAction SilentlyContinue) {{\n\
             Write-InstallStatus 'helper_error' $null 'Celestial Mail is still running; close the application and retry installing the update' ''\n\
             exit 4\n\
           }}\n\
           $updatesDirPath = $updatesPrefix.TrimEnd('\\')\n\
           if (Test-Path -LiteralPath $updatesDirPath) {{\n\
             if (Test-UnsafeReparsePoint $updatesDirPath) {{\n\
               Write-InstallStatus 'helper_error' $null 'Refusing linked or unsafe reparse Updates directory' ''\n\
               exit 2\n\
             }}\n\
           }}\n\
           $pendingDirPath = $pendingDirPrefix.TrimEnd('\\')\n\
           if (Test-Path -LiteralPath $pendingDirPath) {{\n\
             if (Test-UnsafeReparsePoint $pendingDirPath) {{\n\
               Write-InstallStatus 'helper_error' $null 'Refusing linked or unsafe reparse pending_install directory' ''\n\
               exit 2\n\
             }}\n\
           }}\n\
           if (-not (Test-Path -LiteralPath $installer -PathType Leaf)) {{\n\
             Write-InstallStatus 'helper_error' $null 'Staged installer missing before launch' ''\n\
             exit 2\n\
           }}\n\
           if (Test-UnsafeReparsePoint $installer) {{\n\
             Write-InstallStatus 'helper_error' $null 'Refusing linked or unsafe reparse staged installer path' ''\n\
             exit 2\n\
           }}\n\
           # Hold FileShare.Read handle and compute SHA-256 directly from that open handle\n\
           # across verification and launch to bind verification to the launched file bytes.\n\
           $pkgLockStream = [System.IO.File]::Open($installer, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::Read)\n\
           $sha256 = [System.Security.Cryptography.SHA256]::Create()\n\
           try {{\n\
             $pkgLockStream.Position = 0\n\
             $actualSha = ([System.BitConverter]::ToString($sha256.ComputeHash($pkgLockStream))).Replace('-', '').ToLowerInvariant()\n\
           }} finally {{\n\
             $sha256.Dispose()\n\
           }}\n\
           if ($actualSha -ne $expectedSha) {{\n\
             $pkgLockStream.Dispose(); $pkgLockStream = $null\n\
             Invoke-WithOtaTxLock {{ Remove-Item -LiteralPath $installer -Force -ErrorAction SilentlyContinue }}\n\
             Write-InstallStatus 'helper_error' $null 'Pre-launch SHA-256 verification failed; installer deleted' ''\n\
             exit 3\n\
           }}\n\
           $argsLine = '/SILENT /CLOSEAPPLICATIONS /SUPPRESSMSGBOXES /NORESTART \"/LOG={log_quoted}\"'\n\
           $proc = Start-Process -FilePath $installer -ArgumentList $argsLine -Wait -PassThru\n\
           $code = $proc.ExitCode\n\
           if ($code -ne 0) {{\n\
             Write-InstallStatus 'installer_failed' $code \"Installer exited with code $code\" ''\n\
             if ($restartAfter) {{\n\
               try {{ Start-Process -FilePath $exePath -ErrorAction Stop }} catch {{\n\
                 $restartErr = $_.Exception.Message\n\
                 try {{ Write-InstallStatus 'installer_failed' $code \"Installer exited with code $code\" $restartErr }} catch {{}}\n\
               }}\n\
             }}\n\
             exit $code\n\
           }}\n\
           Write-InstallStatus 'installer_succeeded' 0 '' ''\n\
           if ($restartAfter) {{\n\
             try {{ Start-Process -FilePath $exePath -ErrorAction Stop }} catch {{\n\
               $restartErr = $_.Exception.Message\n\
               try {{ Write-InstallStatus 'installer_succeeded' 0 '' $restartErr }} catch {{}}\n\
             }}\n\
           }}\n\
         }} catch {{\n\
           $msg = $_.Exception.Message\n\
           try {{ Write-InstallStatus 'helper_error' $null $msg '' }} catch {{}}\n\
           if ($restartAfter -and (Test-Path -LiteralPath $exePath -PathType Leaf)) {{\n\
             try {{ Start-Process -FilePath $exePath }} catch {{}}\n\
           }}\n\
           exit 1\n\
         }} finally {{\n\
           if ($null -ne $pkgLockStream) {{ try {{ $pkgLockStream.Dispose() }} catch {{}} }}\n\
           try {{\n\
             Invoke-WithOtaTxLock {{\n\
               if (-not [string]::IsNullOrEmpty($installer) -and $installer.StartsWith($pendingDirPrefix, [System.StringComparison]::OrdinalIgnoreCase)) {{\n\
                 if (Test-Path -LiteralPath $installer -PathType Leaf) {{\n\
                   if (-not (Test-UnsafeReparsePoint $installer)) {{ Remove-Item -LiteralPath $installer -Force -ErrorAction SilentlyContinue }}\n\
                 }}\n\
               }}\n\
               if (-not [string]::IsNullOrEmpty($scriptPath) -and $scriptPath.StartsWith($updatesPrefix, [System.StringComparison]::OrdinalIgnoreCase)) {{\n\
                 if (Test-Path -LiteralPath $scriptPath -PathType Leaf) {{\n\
                   if (-not (Test-UnsafeReparsePoint $scriptPath)) {{ Remove-Item -LiteralPath $scriptPath -Force -ErrorAction SilentlyContinue }}\n\
                 }}\n\
               }}\n\
             }}\n\
           }} catch {{}}\n\
         }}\n"
    ))
}

/// Schedules or performs a verified update installation.
/// Returns a message describing the **actual** state (`scheduled` on Windows until post-restart
/// confirmation; never prematurely claims installation completed before exit/restart).
pub fn launch_verified_install(plan: &InstallPlan, updates_dir: &Path) -> Result<String, String> {
    let target_os = if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        "unsupported"
    };
    validate_install_compatibility(target_os, &plan.package_kind)?;
    verify_staged_package(&plan.staged_path, &plan.expected_sha256)?;

    #[cfg(target_os = "windows")]
    {
        let pid = std::process::id();
        let exe_path = std::env::current_exe()
            .map_err(|e| format!("Cannot resolve current executable path: {e}"))?;
        let attempt_id = uuid::Uuid::new_v4().simple().to_string();
        verify_dir_no_reparse(updates_dir)
            .map_err(|e| format!("Refusing unsafe Updates directory: {e}"))?;
        let pending_dir = updates_dir.join(PENDING_INSTALL_DIR_NAME);
        ensure_dir_no_reparse(&pending_dir)
            .map_err(|e| format!("Refusing unsafe pending_install directory: {e}"))?;
        // Bind the launched package identity to an immutable per-attempt copy inside
        // `Updates/pending_install/` so another process touching `Updates/staged/` after the
        // cross-process lock is released cannot substitute or delete the installer before launch.
        let snapshot_path = pending_dir.join(format!("pkg-{attempt_id}.exe"));
        let snapshot_sha = copy_and_sync_new(&plan.staged_path, &snapshot_path)?;
        let expected_lower = plan.expected_sha256.trim().to_ascii_lowercase();
        if !constant_time_eq(
            snapshot_sha.to_ascii_lowercase().as_bytes(),
            expected_lower.as_bytes(),
        ) {
            let _ = std::fs::remove_file(&snapshot_path);
            return Err(
                "Immutable install snapshot failed SHA-256 verification against expected digest."
                    .to_string(),
            );
        }

        let script_path = updates_dir.join(format!("apply_update_{attempt_id}.ps1"));
        let script = match build_windows_updater_script(
            pid,
            &snapshot_path,
            &expected_lower,
            &exe_path,
            updates_dir,
            &plan.version,
            plan.build_number,
            plan.restart_after,
        ) {
            Ok(s) => s,
            Err(e) => {
                let _ = std::fs::remove_file(&snapshot_path);
                return Err(e);
            }
        };
        let mut f = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&script_path)
        {
            Ok(f) => f,
            Err(e) => {
                let _ = std::fs::remove_file(&snapshot_path);
                return Err(format!("Failed creating updater helper script: {e}"));
            }
        };
        let write_res = (|| -> Result<(), String> {
            // Prepend UTF-8 BOM so Windows PowerShell 5.1 never decodes script literals via ANSI/CP1252.
            f.write_all(&[0xEF, 0xBB, 0xBF])
                .map_err(|e| format!("Failed writing updater helper script BOM: {e}"))?;
            f.write_all(script.as_bytes())
                .map_err(|e| format!("Failed writing updater helper script: {e}"))?;
            f.flush()
                .map_err(|e| format!("Failed flushing updater helper script: {e}"))?;
            f.sync_all()
                .map_err(|e| format!("Failed syncing updater helper script: {e}"))?;
            Ok(())
        })();
        drop(f);
        if let Err(e) = write_res {
            let _ = std::fs::remove_file(&script_path);
            let _ = std::fs::remove_file(&snapshot_path);
            return Err(e);
        }

        let now_ms = chrono::Utc::now().timestamp_millis();
        if let Err(e) = write_install_status(
            updates_dir,
            &InstallStatusRecord {
                state: "scheduled".to_string(),
                target_version: plan.version.clone(),
                target_build: plan.build_number,
                exit_code: None,
                error: None,
                restart_error: None,
                timestamp_ms: now_ms,
            },
        ) {
            let _ = std::fs::remove_file(&script_path);
            let _ = std::fs::remove_file(&snapshot_path);
            return Err(e);
        }

        // Resolve PowerShell strictly via SystemRoot (fail closed — never fall back to PATH).
        let powershell_exe = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .filter(|root| root.is_absolute())
            .map(|root| {
                root.join("System32")
                    .join("WindowsPowerShell")
                    .join("v1.0")
                    .join("powershell.exe")
            })
            .filter(|p| verify_file_no_reparse(p).is_ok())
            .ok_or_else(|| {
                let _ = std::fs::remove_file(&script_path);
                let _ = std::fs::remove_file(&snapshot_path);
                "Refusing to launch updater: could not resolve verified SystemRoot PowerShell executable."
                    .to_string()
            })?;

        if let Err(e) = std::process::Command::new(&powershell_exe)
            .args([
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-WindowStyle",
                "Hidden",
                "-File",
                &script_path.to_string_lossy(),
            ])
            .spawn()
        {
            let _ = std::fs::remove_file(&script_path);
            let _ = std::fs::remove_file(&snapshot_path);
            let _ = write_install_status(
                updates_dir,
                &InstallStatusRecord {
                    state: "helper_error".to_string(),
                    target_version: plan.version.clone(),
                    target_build: plan.build_number,
                    exit_code: None,
                    error: Some(format!("Failed spawning update helper: {e}")),
                    restart_error: None,
                    timestamp_ms: chrono::Utc::now().timestamp_millis(),
                },
            );
            return Err(format!("Failed launching update helper: {e}"));
        }

        Ok(format!(
            "Update {} verified and scheduled. Close Celestial Mail to finish installation; success will be confirmed after restart.",
            plan.version
        ))
    }

    #[cfg(target_os = "linux")]
    {
        if plan.package_kind == "appimage" {
            let Some(appimage_env) = std::env::var_os("APPIMAGE") else {
                let cmd = linux_package_install_command(&plan.staged_path, "appimage")?;
                return Ok(format!(
                    "AppImage {} verified at {} (not running from an AppImage). Install manually: {cmd}",
                    plan.version,
                    plan.staged_path.display()
                ));
            };
            let current_path = PathBuf::from(appimage_env);
            let bak = replace_appimage_with_rollback(
                &current_path,
                &plan.staged_path,
                &plan.expected_sha256,
            )?;
            write_install_status(
                updates_dir,
                &InstallStatusRecord {
                    state: "scheduled".to_string(),
                    target_version: plan.version.clone(),
                    target_build: plan.build_number,
                    exit_code: Some(0),
                    error: None,
                    restart_error: None,
                    timestamp_ms: chrono::Utc::now().timestamp_millis(),
                },
            )?;
            if plan.restart_after {
                if let Err(e) = std::process::Command::new(&current_path).spawn() {
                    let _ = write_install_status(
                        updates_dir,
                        &InstallStatusRecord {
                            state: "scheduled".to_string(),
                            target_version: plan.version.clone(),
                            target_build: plan.build_number,
                            exit_code: Some(0),
                            error: None,
                            restart_error: Some(format!("Failed restarting updated AppImage: {e}")),
                            timestamp_ms: chrono::Utc::now().timestamp_millis(),
                        },
                    );
                    return Ok(format!(
                        "AppImage {} replaced (backup at {}), but automatic restart failed: {e}. Launch the app manually to confirm.",
                        plan.version,
                        bak.display()
                    ));
                }
            }
            return Ok(format!(
                "AppImage {} replaced and verified (rollback backup saved at {}). Restart to confirm.",
                plan.version,
                bak.display()
            ));
        }

        let cmd = linux_package_install_command(&plan.staged_path, &plan.package_kind)?;
        Ok(format!(
            "Package {} verified at {}. Install via package manager: {cmd}",
            plan.version,
            plan.staged_path.display()
        ))
    }

    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        let _ = updates_dir;
        Err("Automated OTA installation is not supported on this operating system.".to_string())
    }
}
