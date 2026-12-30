//! Platform-specific safe installation, verified backup/rollback, and post-restart tracking.
//! Strictly validates OS/package compatibility, refuses unknown package types, re-verifies
//! SHA-256 immediately before launch, and writes structured install status for post-restart checks.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::updates::crypto::{constant_time_eq, sha256_file_hex};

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
    if !path.is_file() {
        return Err("Staged update package is missing on disk.".to_string());
    }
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

fn copy_and_sync(src: &Path, dst: &Path) -> Result<String, String> {
    std::fs::copy(src, dst).map_err(|e| {
        format!(
            "Failed copying '{}' to '{}': {e}",
            src.display(),
            dst.display()
        )
    })?;
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .open(dst)
        .map_err(|e| format!("Failed opening '{}' for sync: {e}", dst.display()))?;
    f.sync_all()
        .map_err(|e| format!("Failed syncing '{}': {e}", dst.display()))?;
    drop(f);
    let (hash, _) = sha256_file_hex(dst)?;
    Ok(hash)
}

/// Writes an install status record atomically using temp file + `sync_all()` + rename.
pub fn write_install_status(
    updates_dir: &Path,
    record: &InstallStatusRecord,
) -> Result<(), String> {
    std::fs::create_dir_all(updates_dir)
        .map_err(|e| format!("Failed creating updates dir: {e}"))?;
    let target = install_status_path(updates_dir);
    let tmp = updates_dir.join(format!(
        ".install_status.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let json = serde_json::to_string_pretty(record)
        .map_err(|e| format!("Failed serializing install status: {e}"))?;
    let mut f =
        File::create(&tmp).map_err(|e| format!("Failed creating temp install status file: {e}"))?;
    f.write_all(json.as_bytes())
        .map_err(|e| format!("Failed writing temp install status file: {e}"))?;
    f.flush()
        .map_err(|e| format!("Failed flushing temp install status file: {e}"))?;
    f.sync_all()
        .map_err(|e| format!("Failed syncing temp install status file: {e}"))?;
    drop(f);
    if let Err(e) = std::fs::rename(&tmp, &target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("Failed replacing install_status.json: {e}"));
    }
    Ok(())
}

pub fn read_install_status(updates_dir: &Path) -> Option<InstallStatusRecord> {
    let raw = std::fs::read_to_string(install_status_path(updates_dir)).ok()?;
    // Strip optional UTF-8 BOM (Windows PowerShell 5.1 writes BOM on `-Encoding utf8`).
    serde_json::from_str(raw.trim_start_matches('\u{feff}')).ok()
}

pub fn clear_install_status(updates_dir: &Path) {
    let _ = std::fs::remove_file(install_status_path(updates_dir));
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
    let backup_path = parent.join(format!("{name}.bak"));
    let backup_tmp = parent.join(format!(".{name}.bak.tmp"));
    let backup_sha_path = parent.join(format!("{name}.bak.sha256"));
    let staging_path = parent.join(format!(".{name}.new"));

    // 1. Copy and verify the new backup BEFORE touching existing `.bak` or live binary.
    if current_appimage.exists() {
        let (orig_sha, _) = sha256_file_hex(current_appimage)?;
        let bak_sha = match copy_and_sync(current_appimage, &backup_tmp) {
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
        std::fs::write(&backup_sha_path, format!("{bak_sha}\n"))
            .map_err(|e| format!("Failed writing AppImage backup checksum sidecar: {e}"))?;
    }

    // 2. Stage and verify the new AppImage on the same filesystem.
    let staged_sha = match copy_and_sync(new_appimage, &staging_path) {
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
            let _ = std::fs::copy(&backup_path, current_appimage);
        }
        return Err(format!("Failed swapping AppImage atomically: {err}"));
    }

    // 4. Post-swap verification; roll back immediately on mismatch.
    if let Ok((after_sha, _)) = sha256_file_hex(current_appimage) {
        if !constant_time_eq(
            after_sha.to_ascii_lowercase().as_bytes(),
            expected_sha256.trim().to_ascii_lowercase().as_bytes(),
        ) {
            let _ = rollback_appimage(current_appimage, &backup_path);
            return Err("Installed AppImage failed post-swap integrity check; rolled back.".into());
        }
    }
    Ok(backup_path)
}

/// Restores the `.bak` rollback copy of an AppImage after verifying its `.bak.sha256` sidecar
/// when present. Uses atomic staging + rename rather than truncating the live binary directly.
pub fn rollback_appimage(current_appimage: &Path, backup_path: &Path) -> Result<(), String> {
    if !backup_path.is_file() {
        return Err("No AppImage rollback backup is available.".to_string());
    }
    let mut sha_os = backup_path.as_os_str().to_os_string();
    sha_os.push(".sha256");
    let backup_sha_path = PathBuf::from(sha_os);
    let (actual_bak_sha, _) = sha256_file_hex(backup_path)?;
    if backup_sha_path.is_file() {
        let expected = std::fs::read_to_string(&backup_sha_path)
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
    }
    let parent = current_appimage
        .parent()
        .ok_or("Invalid AppImage path (missing parent directory)")?;
    let name = current_appimage
        .file_name()
        .ok_or("Invalid AppImage filename")?
        .to_string_lossy();
    let restore_tmp = parent.join(format!(".{name}.restore"));
    let restored_sha = copy_and_sync(backup_path, &restore_tmp)?;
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
    let installer_s = validate_path_no_control_chars(installer_path)?.replace('\'', "''");
    let exe_s = validate_path_no_control_chars(exe_path)?.replace('\'', "''");
    let updates_s = validate_path_no_control_chars(updates_dir)?.replace('\'', "''");
    let expected = expected_sha256.trim().to_ascii_lowercase();
    if expected.len() != 64 || hex::decode(&expected).is_err() {
        return Err("Invalid expected SHA-256 for Windows updater script".to_string());
    }
    let ver_s = target_version.replace('\'', "''");
    let log_path = updates_dir.join("last_install.log");
    let log_quoted = validate_path_no_control_chars(&log_path)?
        .replace('\'', "''")
        .replace('"', "");
    let status_path = install_status_path(updates_dir);
    let status_s = validate_path_no_control_chars(&status_path)?.replace('\'', "''");
    let restart_flag = if restart_after { "$true" } else { "$false" };

    Ok(format!(
        "$ErrorActionPreference = 'Stop'\n\
         $targetPid = {target_pid}\n\
         $installer = '{installer_s}'\n\
         $expectedSha = '{expected}'\n\
         $exePath = '{exe_s}'\n\
         $statusPath = '{status_s}'\n\
         $restartAfter = {restart_flag}\n\
         $scriptPath = $MyInvocation.MyCommand.Path\n\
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
           $tmp = \"$statusPath.tmp\"\n\
           $utf8NoBom = New-Object System.Text.UTF8Encoding($false)\n\
           [System.IO.File]::WriteAllText($tmp, ($obj | ConvertTo-Json -Depth 4), $utf8NoBom)\n\
           Move-Item -LiteralPath $tmp -Destination $statusPath -Force\n\
         }}\n\
         try {{\n\
           for ($i = 0; $i -lt 300; $i++) {{\n\
             if (-not (Get-Process -Id $targetPid -ErrorAction SilentlyContinue)) {{ break }}\n\
             Start-Sleep -Milliseconds 250\n\
           }}\n\
           if (-not (Test-Path -LiteralPath $installer -PathType Leaf)) {{\n\
             Write-InstallStatus 'helper_error' $null 'Staged installer missing before launch' ''\n\
             exit 2\n\
           }}\n\
           $actualSha = (Get-FileHash -LiteralPath $installer -Algorithm SHA256).Hash.ToLowerInvariant()\n\
           if ($actualSha -ne $expectedSha) {{\n\
             Remove-Item -LiteralPath $installer -Force -ErrorAction SilentlyContinue\n\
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
           if (-not [string]::IsNullOrEmpty($scriptPath) -and $scriptPath.StartsWith('{updates_s}', [System.StringComparison]::OrdinalIgnoreCase)) {{\n\
             Remove-Item -LiteralPath $scriptPath -Force -ErrorAction SilentlyContinue\n\
           }}\n\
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
        let script_path = updates_dir.join(format!(
            "apply_update_{}.ps1",
            uuid::Uuid::new_v4().simple()
        ));
        let script = build_windows_updater_script(
            pid,
            &plan.staged_path,
            &plan.expected_sha256,
            &exe_path,
            updates_dir,
            &plan.version,
            plan.build_number,
            plan.restart_after,
        )?;
        let mut f = File::create(&script_path)
            .map_err(|e| format!("Failed creating updater helper script: {e}"))?;
        f.write_all(script.as_bytes())
            .map_err(|e| format!("Failed writing updater helper script: {e}"))?;
        f.flush()
            .map_err(|e| format!("Failed flushing updater helper script: {e}"))?;
        f.sync_all()
            .map_err(|e| format!("Failed syncing updater helper script: {e}"))?;
        drop(f);

        let now_ms = chrono::Utc::now().timestamp_millis();
        write_install_status(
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
        )?;

        if let Err(e) = std::process::Command::new("powershell.exe")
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
