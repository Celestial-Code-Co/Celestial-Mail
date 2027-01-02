//! Cross-platform, handle-bound filesystem safety helpers for OTA storage.
//!
//! - **Windows**: Opens files and directories with `FILE_FLAG_OPEN_REPARSE_POINT`, inspects the
//!   live handle via `GetFileInformationByHandleEx(FileAttributeTagInfo)`, rejects NTFS junctions,
//!   symbolic links, name-surrogate reparse points, `APPEXECLINK`, and unknown reparse tags, while
//!   allowing legitimate non-redirection tags such as Windows Cloud Files / OneDrive placeholders,
//!   NTFS deduplication, and WOF (CompactOS) compression. When a safe cloud/storage-filter file
//!   must be read or written, it reopens without `FILE_FLAG_OPEN_REPARSE_POINT` and verifies both
//!   the reparse tag and `(volume_serial, file_index)` identity on the new handle to defeat TOCTOU.
//! - **Unix (Linux/macOS)**: Uses `O_NOFOLLOW` (and `O_DIRECTORY` for directory verification) and
//!   validates the opened file descriptor via `fstat` (`file.metadata()`).

use std::fs::{File, OpenOptions};
use std::path::Path;

/// Microsoft reparse tag bit marking name surrogates (symlinks, junctions, mount points, LX symlinks).
#[cfg(any(target_os = "windows", test))]
pub const IO_REPARSE_TAG_NAME_SURROGATE_BIT: u32 = 0x2000_0000;
/// NTFS junction / volume mount point (`IO_REPARSE_TAG_MOUNT_POINT`).
#[cfg(any(target_os = "windows", test))]
pub const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
/// NTFS symbolic link (`IO_REPARSE_TAG_SYMLINK`).
#[cfg(any(target_os = "windows", test))]
pub const IO_REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;
/// WSL symbolic link (`IO_REPARSE_TAG_LX_SYMLINK`).
#[cfg(any(target_os = "windows", test))]
pub const IO_REPARSE_TAG_LX_SYMLINK: u32 = 0xA000_001D;
/// Windows App Execution Alias (`IO_REPARSE_TAG_APPEXECLINK`).
#[cfg(any(target_os = "windows", test))]
pub const IO_REPARSE_TAG_APPEXECLINK: u32 = 0x8000_001B;
/// Windows Global Reparse (`IO_REPARSE_TAG_GLOBAL_REPARSE`).
#[cfg(any(target_os = "windows", test))]
pub const IO_REPARSE_TAG_GLOBAL_REPARSE: u32 = 0xA000_0019;
/// Windows Cloud Files / OneDrive placeholder base tag (`IO_REPARSE_TAG_CLOUD`..`CLOUD_F`).
#[cfg(any(target_os = "windows", test))]
pub const IO_REPARSE_TAG_CLOUD: u32 = 0x9000_001A;
/// Mask covering `IO_REPARSE_TAG_CLOUD_1`..`IO_REPARSE_TAG_CLOUD_F` nibble (`0x0000_F000`).
#[cfg(any(target_os = "windows", test))]
pub const IO_REPARSE_TAG_CLOUD_MASK: u32 = 0x0000_F000;
/// Legacy OneDrive placeholder tag (`IO_REPARSE_TAG_ONEDRIVE`).
#[cfg(any(target_os = "windows", test))]
pub const IO_REPARSE_TAG_ONEDRIVE: u32 = 0x8000_0021;
/// NTFS Data Deduplication tag (`IO_REPARSE_TAG_DEDUP`, same-file storage).
#[cfg(any(target_os = "windows", test))]
pub const IO_REPARSE_TAG_DEDUP: u32 = 0x8000_0013;
/// Windows Overlay Filter / CompactOS compression tag (`IO_REPARSE_TAG_WOF`, same-file storage).
#[cfg(any(target_os = "windows", test))]
pub const IO_REPARSE_TAG_WOF: u32 = 0x8000_0017;

/// Returns `true` for Windows reparse tags that represent legitimate in-place cloud placeholders
/// (OneDrive / Cloud Files API) rather than path redirections.
#[cfg(any(target_os = "windows", test))]
pub fn is_cloud_placeholder_reparse_tag(tag: u32) -> bool {
    if (tag & IO_REPARSE_TAG_NAME_SURROGATE_BIT) != 0 {
        return false;
    }
    (tag & !IO_REPARSE_TAG_CLOUD_MASK) == IO_REPARSE_TAG_CLOUD || tag == IO_REPARSE_TAG_ONEDRIVE
}

/// Returns `true` ONLY for known-safe non-redirection Windows reparse tags:
/// OneDrive / Cloud Files placeholders, NTFS deduplication, and WOF (CompactOS).
/// Rejects ALL name-surrogate tags (symlinks, junctions, mount points, LX symlinks),
/// `APPEXECLINK`, and any unknown reparse tag (fail-closed).
#[cfg(any(target_os = "windows", test))]
pub fn is_safe_windows_reparse_tag(tag: u32) -> bool {
    if (tag & IO_REPARSE_TAG_NAME_SURROGATE_BIT) != 0 {
        return false;
    }
    is_cloud_placeholder_reparse_tag(tag)
        || tag == IO_REPARSE_TAG_DEDUP
        || tag == IO_REPARSE_TAG_WOF
}

#[cfg(target_os = "windows")]
mod imp {
    use std::ffi::OsStr;
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, RawHandle};
    use std::path::Path;

    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FileAttributeTagInfo, GetFileInformationByHandle,
        GetFileInformationByHandleEx, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY,
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, OPEN_EXISTING,
    };

    use super::is_safe_windows_reparse_tag;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct FileIdentity {
        volume_serial: u32,
        index_high: u32,
        index_low: u32,
    }

    fn wide_nul(path: &Path) -> Vec<u16> {
        OsStr::new(path.as_os_str())
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn inspect_handle_tag(handle: RawHandle) -> Result<(u32, u32), String> {
        let mut info = FILE_ATTRIBUTE_TAG_INFO {
            FileAttributes: 0,
            ReparseTag: 0,
        };
        let ok = unsafe {
            GetFileInformationByHandleEx(
                handle as _,
                FileAttributeTagInfo,
                (&mut info as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
                std::mem::size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
            )
        };
        if ok == 0 {
            let err = io::Error::last_os_error();
            return Err(format!(
                "GetFileInformationByHandleEx(FileAttributeTagInfo) failed: {err}"
            ));
        }
        Ok((info.FileAttributes, info.ReparseTag))
    }

    fn inspect_handle_identity(handle: RawHandle) -> Result<FileIdentity, String> {
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        let ok = unsafe { GetFileInformationByHandle(handle as _, &mut info) };
        if ok == 0 {
            let err = io::Error::last_os_error();
            return Err(format!("GetFileInformationByHandle failed: {err}"));
        }
        Ok(FileIdentity {
            volume_serial: info.dwVolumeSerialNumber,
            index_high: info.nFileIndexHigh,
            index_low: info.nFileIndexLow,
        })
    }

    fn check_handle_attrs(
        attrs: u32,
        tag: u32,
        expect_dir: bool,
        path: &Path,
    ) -> Result<bool, String> {
        let is_reparse = (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0;
        if is_reparse && !is_safe_windows_reparse_tag(tag) {
            return Err(format!(
                "Refusing unsafe Windows reparse point (tag=0x{tag:08x}) at '{}'.",
                path.display()
            ));
        }
        let is_dir = (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0;
        if expect_dir && !is_dir {
            return Err(format!(
                "Expected directory, got non-directory path '{}'.",
                path.display()
            ));
        }
        if !expect_dir && is_dir {
            return Err(format!(
                "Expected regular file, got directory path '{}'.",
                path.display()
            ));
        }
        Ok(is_reparse)
    }

    struct OwnedRawHandle(RawHandle);

    impl Drop for OwnedRawHandle {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0 as _);
            }
        }
    }

    fn open_attrs_handle(path: &Path, backup_semantics: bool) -> Result<OwnedRawHandle, io::Error> {
        let wide = wide_nul(path);
        let mut flags = FILE_FLAG_OPEN_REPARSE_POINT;
        if backup_semantics {
            flags |= FILE_FLAG_BACKUP_SEMANTICS;
        }
        let raw = unsafe {
            CreateFileW(
                wide.as_ptr(),
                FILE_READ_ATTRIBUTES,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_EXISTING,
                flags,
                std::ptr::null_mut(),
            )
        };
        if raw == INVALID_HANDLE_VALUE || raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(OwnedRawHandle(raw as RawHandle))
    }

    pub fn verify_dir_no_reparse(path: &Path) -> Result<(), String> {
        let handle = open_attrs_handle(path, true).map_err(|e| {
            format!(
                "Failed opening directory '{}' for reparse-point check: {e}",
                path.display()
            )
        })?;
        let (attrs, tag) = inspect_handle_tag(handle.0)?;
        check_handle_attrs(attrs, tag, true, path)?;
        Ok(())
    }

    pub fn verify_file_no_reparse(path: &Path) -> Result<(), String> {
        let handle = open_attrs_handle(path, true).map_err(|e| {
            format!(
                "Failed opening file '{}' for reparse-point check: {e}",
                path.display()
            )
        })?;
        let (attrs, tag) = inspect_handle_tag(handle.0)?;
        check_handle_attrs(attrs, tag, false, path)?;
        Ok(())
    }

    pub fn open_regular_file_read_no_reparse(path: &Path) -> Result<File, String> {
        let mut opts = OpenOptions::new();
        opts.read(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        let file = opts
            .open(path)
            .map_err(|e| format!("Failed opening file '{}': {e}", path.display()))?;
        let (attrs, tag) = inspect_handle_tag(file.as_raw_handle())?;
        let is_safe_reparse = check_handle_attrs(attrs, tag, false, path)?;
        if is_safe_reparse {
            // Reopen without FILE_FLAG_OPEN_REPARSE_POINT so Cloud Files / OneDrive / WOF / Dedup
            // filters serve actual file contents, then verify identity & tag on the live handle.
            let expected_id = inspect_handle_identity(file.as_raw_handle())?;
            drop(file);
            let reopened = File::open(path).map_err(|e| {
                format!(
                    "Failed reopening safe reparse-tagged file '{}': {e}",
                    path.display()
                )
            })?;
            let (attrs2, tag2) = inspect_handle_tag(reopened.as_raw_handle())?;
            check_handle_attrs(attrs2, tag2, false, path)?;
            let actual_id = inspect_handle_identity(reopened.as_raw_handle())?;
            if actual_id != expected_id {
                return Err(format!(
                    "File identity changed while reopening '{}' (possible TOCTOU swap).",
                    path.display()
                ));
            }
            if !reopened
                .metadata()
                .map_err(|e| format!("Failed inspecting '{}': {e}", path.display()))?
                .is_file()
            {
                return Err(format!("Path '{}' is not a regular file.", path.display()));
            }
            return Ok(reopened);
        }
        if !file
            .metadata()
            .map_err(|e| format!("Failed inspecting '{}': {e}", path.display()))?
            .is_file()
        {
            return Err(format!("Path '{}' is not a regular file.", path.display()));
        }
        Ok(file)
    }

    pub fn open_regular_file_read_no_reparse_optional(path: &Path) -> Result<Option<File>, String> {
        let mut opts = OpenOptions::new();
        opts.read(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        let file = match opts.open(path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => {
                // If an existing directory/junction causes AccessDenied or similar, inspect it explicitly.
                if let Ok(h) = open_attrs_handle(path, true) {
                    if let Ok((attrs, tag)) = inspect_handle_tag(h.0) {
                        check_handle_attrs(attrs, tag, false, path)?;
                    }
                }
                return Err(format!("Failed opening file '{}': {e}", path.display()));
            }
        };
        let (attrs, tag) = inspect_handle_tag(file.as_raw_handle())?;
        let is_safe_reparse = check_handle_attrs(attrs, tag, false, path)?;
        if is_safe_reparse {
            let expected_id = inspect_handle_identity(file.as_raw_handle())?;
            drop(file);
            let reopened = match File::open(path) {
                Ok(f) => f,
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(e) => {
                    return Err(format!(
                        "Failed reopening safe reparse-tagged file '{}': {e}",
                        path.display()
                    ));
                }
            };
            let (attrs2, tag2) = inspect_handle_tag(reopened.as_raw_handle())?;
            check_handle_attrs(attrs2, tag2, false, path)?;
            let actual_id = inspect_handle_identity(reopened.as_raw_handle())?;
            if actual_id != expected_id {
                return Err(format!(
                    "File identity changed while reopening '{}' (possible TOCTOU swap).",
                    path.display()
                ));
            }
            if !reopened
                .metadata()
                .map_err(|e| format!("Failed inspecting '{}': {e}", path.display()))?
                .is_file()
            {
                return Err(format!("Path '{}' is not a regular file.", path.display()));
            }
            return Ok(Some(reopened));
        }
        if !file
            .metadata()
            .map_err(|e| format!("Failed inspecting '{}': {e}", path.display()))?
            .is_file()
        {
            return Err(format!("Path '{}' is not a regular file.", path.display()));
        }
        Ok(Some(file))
    }

    pub fn open_regular_file_write_no_reparse(
        path: &Path,
        append: bool,
        truncate: bool,
    ) -> Result<File, String> {
        let mut opts = OpenOptions::new();
        opts.write(true)
            .create(true)
            .append(append)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        let file = opts
            .open(path)
            .map_err(|e| format!("Failed opening file '{}' for write: {e}", path.display()))?;
        let (attrs, tag) = inspect_handle_tag(file.as_raw_handle())?;
        let is_safe_reparse = check_handle_attrs(attrs, tag, false, path)?;
        let out_file = if is_safe_reparse {
            let expected_id = inspect_handle_identity(file.as_raw_handle())?;
            drop(file);
            let mut reopen_opts = OpenOptions::new();
            reopen_opts.write(true).append(append);
            let reopened = reopen_opts.open(path).map_err(|e| {
                format!(
                    "Failed reopening safe reparse-tagged file '{}' for write: {e}",
                    path.display()
                )
            })?;
            let (attrs2, tag2) = inspect_handle_tag(reopened.as_raw_handle())?;
            check_handle_attrs(attrs2, tag2, false, path)?;
            let actual_id = inspect_handle_identity(reopened.as_raw_handle())?;
            if actual_id != expected_id {
                return Err(format!(
                    "File identity changed while reopening '{}' for write (possible TOCTOU swap).",
                    path.display()
                ));
            }
            reopened
        } else {
            file
        };
        if !out_file
            .metadata()
            .map_err(|e| format!("Failed inspecting '{}': {e}", path.display()))?
            .is_file()
        {
            return Err(format!("Path '{}' is not a regular file.", path.display()));
        }
        if truncate && !append {
            out_file
                .set_len(0)
                .map_err(|e| format!("Failed truncating '{}': {e}", path.display()))?;
        }
        Ok(out_file)
    }

    // Keep unused warning away in case future handle conversions are needed.
    #[allow(dead_code)]
    fn _raw_handle_to_file(raw: RawHandle) -> File {
        unsafe { File::from_raw_handle(raw) }
    }
}

#[cfg(unix)]
mod imp {
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::Path;

    pub fn verify_dir_no_reparse(path: &Path) -> Result<(), String> {
        let mut opts = OpenOptions::new();
        opts.read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY);
        let dir = opts.open(path).map_err(|e| {
            format!(
                "Refusing symlink or non-directory '{}': {e}",
                path.display()
            )
        })?;
        if !dir
            .metadata()
            .map_err(|e| format!("Failed inspecting directory '{}': {e}", path.display()))?
            .is_dir()
        {
            return Err(format!("Path '{}' is not a directory.", path.display()));
        }
        Ok(())
    }

    pub fn verify_file_no_reparse(path: &Path) -> Result<(), String> {
        let _ = open_regular_file_read_no_reparse(path)?;
        Ok(())
    }

    pub fn open_regular_file_read_no_reparse(path: &Path) -> Result<File, String> {
        let mut opts = OpenOptions::new();
        opts.read(true).custom_flags(libc::O_NOFOLLOW);
        let file = opts
            .open(path)
            .map_err(|e| format!("Failed opening file '{}': {e}", path.display()))?;
        if !file
            .metadata()
            .map_err(|e| format!("Failed inspecting '{}': {e}", path.display()))?
            .is_file()
        {
            return Err(format!("Path '{}' is not a regular file.", path.display()));
        }
        Ok(file)
    }

    pub fn open_regular_file_read_no_reparse_optional(path: &Path) -> Result<Option<File>, String> {
        let mut opts = OpenOptions::new();
        opts.read(true).custom_flags(libc::O_NOFOLLOW);
        let file = match opts.open(path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("Failed opening file '{}': {e}", path.display())),
        };
        if !file
            .metadata()
            .map_err(|e| format!("Failed inspecting '{}': {e}", path.display()))?
            .is_file()
        {
            return Err(format!("Path '{}' is not a regular file.", path.display()));
        }
        Ok(Some(file))
    }

    pub fn open_regular_file_write_no_reparse(
        path: &Path,
        append: bool,
        truncate: bool,
    ) -> Result<File, String> {
        let mut opts = OpenOptions::new();
        opts.write(true)
            .create(true)
            .append(append)
            .custom_flags(libc::O_NOFOLLOW);
        let file = opts
            .open(path)
            .map_err(|e| format!("Failed opening file '{}' for write: {e}", path.display()))?;
        if !file
            .metadata()
            .map_err(|e| format!("Failed inspecting '{}': {e}", path.display()))?
            .is_file()
        {
            return Err(format!("Path '{}' is not a regular file.", path.display()));
        }
        if truncate && !append {
            file.set_len(0)
                .map_err(|e| format!("Failed truncating '{}': {e}", path.display()))?;
        }
        Ok(file)
    }
}

pub use imp::{
    open_regular_file_read_no_reparse, open_regular_file_read_no_reparse_optional,
    open_regular_file_write_no_reparse, verify_dir_no_reparse, verify_file_no_reparse,
};

/// Creates `path` (if missing) and verifies via handle that it is a real directory and NOT a
/// symlink, NTFS junction, or unsafe reparse point.
pub fn ensure_dir_no_reparse(path: &Path) -> Result<(), String> {
    if path.exists() || std::fs::symlink_metadata(path).is_ok() {
        return verify_dir_no_reparse(path);
    }
    std::fs::create_dir_all(path)
        .map_err(|e| format!("Failed creating directory '{}': {e}", path.display()))?;
    verify_dir_no_reparse(path)
}

/// Checks that `candidate` is a regular file (no unsafe reparse point) contained strictly inside
/// `allowed_dir` (which also has no unsafe reparse point), and that no intermediate directory
/// between `allowed_dir` and `candidate` is a symlink, junction, or unsafe reparse point.
pub fn is_contained_file_no_reparse(candidate: &Path, allowed_dir: &Path) -> bool {
    if verify_dir_no_reparse(allowed_dir).is_err() {
        return false;
    }
    if verify_file_no_reparse(candidate).is_err() {
        return false;
    }
    let Ok(canon_dir) = std::fs::canonicalize(allowed_dir) else {
        return false;
    };
    let Ok(canon_file) = std::fs::canonicalize(candidate) else {
        return false;
    };
    if !canon_file.starts_with(&canon_dir) || canon_file == canon_dir {
        return false;
    }
    // Check intermediate lexical parent directories between candidate and allowed_dir.
    let mut cur = candidate.parent();
    while let Some(dir) = cur {
        if verify_dir_no_reparse(dir).is_err() {
            return false;
        }
        if let Ok(canon_cur) = std::fs::canonicalize(dir) {
            if canon_cur == canon_dir {
                return true;
            }
            if !canon_cur.starts_with(&canon_dir) {
                return false;
            }
        } else {
            return false;
        }
        cur = dir.parent();
    }
    false
}

/// Opens a verified regular file via `OpenOptions` (`create_new(true)` is safe on its own, so
/// this helper exists solely to keep callers consistent when verifying parent directories first).
#[allow(dead_code)]
pub fn open_new_file_in_verified_dir(dir: &Path, file_name: &str) -> Result<File, String> {
    verify_dir_no_reparse(dir)?;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dir.join(file_name))
        .map_err(|e| format!("Failed creating new file '{file_name}': {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_reparse_tag_classification_matches_policy() {
        // Unsafe redirection / name-surrogate / alias tags MUST be rejected.
        for unsafe_tag in [
            IO_REPARSE_TAG_MOUNT_POINT,
            IO_REPARSE_TAG_SYMLINK,
            IO_REPARSE_TAG_LX_SYMLINK,
            IO_REPARSE_TAG_GLOBAL_REPARSE,
            IO_REPARSE_TAG_APPEXECLINK,
            0xA000_FFFF, // arbitrary name surrogate
            0x8000_0099, // unknown Microsoft reparse tag
            0x0000_0042, // unknown third-party reparse tag
        ] {
            assert!(
                !is_safe_windows_reparse_tag(unsafe_tag),
                "Expected tag 0x{unsafe_tag:08x} to be REJECTED"
            );
            assert!(
                !is_cloud_placeholder_reparse_tag(unsafe_tag),
                "Expected tag 0x{unsafe_tag:08x} not to be classified as cloud placeholder"
            );
        }

        // Legitimate Cloud Files / OneDrive placeholder tags (CLOUD, CLOUD_1..CLOUD_F, ONEDRIVE).
        for nibble in 0u32..=0xF {
            let cloud_tag = IO_REPARSE_TAG_CLOUD | (nibble << 12);
            assert!(
                is_cloud_placeholder_reparse_tag(cloud_tag),
                "Expected CLOUD tag 0x{cloud_tag:08x} to be allowed"
            );
            assert!(is_safe_windows_reparse_tag(cloud_tag));
        }
        assert!(is_cloud_placeholder_reparse_tag(IO_REPARSE_TAG_ONEDRIVE));
        assert!(is_safe_windows_reparse_tag(IO_REPARSE_TAG_ONEDRIVE));

        // Same-file NTFS deduplication and WOF (CompactOS) compression tags.
        assert!(is_safe_windows_reparse_tag(IO_REPARSE_TAG_DEDUP));
        assert!(!is_cloud_placeholder_reparse_tag(IO_REPARSE_TAG_DEDUP));
        assert!(is_safe_windows_reparse_tag(IO_REPARSE_TAG_WOF));
        assert!(!is_cloud_placeholder_reparse_tag(IO_REPARSE_TAG_WOF));
    }

    #[test]
    fn normal_files_and_dirs_pass_handle_bound_checks() {
        let base = std::env::temp_dir().join(format!(
            "celestial-fs-safety-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let staged = base.join("staged");
        ensure_dir_no_reparse(&staged).expect("normal directory must pass");
        verify_dir_no_reparse(&staged).expect("verify_dir_no_reparse must pass");

        let pkg = staged.join("pkg.exe");
        {
            use std::io::Write;
            let mut wf = open_regular_file_write_no_reparse(&pkg, false, true).unwrap();
            wf.write_all(b"hello-ota").unwrap();
        }
        verify_file_no_reparse(&pkg).expect("normal file must pass");
        assert!(is_contained_file_no_reparse(&pkg, &staged));
        assert!(!is_contained_file_no_reparse(&staged, &staged));

        let mut rf = open_regular_file_read_no_reparse(&pkg).unwrap();
        let mut buf = Vec::new();
        std::io::Read::read_to_end(&mut rf, &mut buf).unwrap();
        assert_eq!(buf, b"hello-ota");
        assert!(verify_dir_no_reparse(&pkg).is_err());
        assert!(verify_file_no_reparse(&staged).is_err());

        // Truncation safety on normal file.
        {
            use std::io::Write;
            let mut wf = open_regular_file_write_no_reparse(&pkg, false, true).unwrap();
            wf.write_all(b"v2").unwrap();
        }
        let mut buf2 = Vec::new();
        std::io::Read::read_to_end(
            &mut open_regular_file_read_no_reparse(&pkg).unwrap(),
            &mut buf2,
        )
        .unwrap();
        assert_eq!(buf2, b"v2");

        // Optional missing file returns Ok(None).
        let missing = staged.join("does-not-exist.json");
        assert!(open_regular_file_read_no_reparse_optional(&missing)
            .unwrap()
            .is_none());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_junction_and_symlink_rejection() {
        let base = std::env::temp_dir().join(format!(
            "celestial-win-reparse-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let real_dir = base.join("real");
        let junc_dir = base.join("junc");
        let allowed_dir = base.join("allowed");
        std::fs::create_dir_all(&real_dir).unwrap();
        std::fs::create_dir_all(&allowed_dir).unwrap();
        let real_file = real_dir.join("payload.exe");
        std::fs::write(&real_file, b"payload").unwrap();

        // Attempt NTFS junction creation via PowerShell / cmd (may be denied inside restricted sandboxes).
        let status = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(&junc_dir)
            .arg(&real_dir)
            .output();
        match status {
            Ok(out) if out.status.success() => {
                let err = verify_dir_no_reparse(&junc_dir)
                    .expect_err("NTFS junction directory must be rejected");
                assert!(
                    err.contains("reparse point"),
                    "expected reparse point error, got: {err}"
                );
                assert!(ensure_dir_no_reparse(&junc_dir).is_err());
                assert!(!is_contained_file_no_reparse(
                    &junc_dir.join("payload.exe"),
                    &junc_dir
                ));
                assert!(!is_contained_file_no_reparse(
                    &junc_dir.join("payload.exe"),
                    &allowed_dir
                ));
                // Clean junction without touching target contents.
                let _ = std::process::Command::new("cmd")
                    .args(["/c", "rmdir"])
                    .arg(&junc_dir)
                    .output();
            }
            Ok(out) => {
                eprintln!(
                    "SKIPPED junction creation (environment denied mklink /J): {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                );
            }
            Err(e) => {
                eprintln!("SKIPPED junction creation (cmd unavailable): {e}");
            }
        }

        // Also attempt file symlink when developer mode / privilege permits.
        let sym_file = allowed_dir.join("sym.exe");
        match std::os::windows::fs::symlink_file(&real_file, &sym_file) {
            Ok(()) => {
                assert!(verify_file_no_reparse(&sym_file).is_err());
                assert!(open_regular_file_read_no_reparse(&sym_file).is_err());
                assert!(open_regular_file_write_no_reparse(&sym_file, false, true).is_err());
                assert!(!is_contained_file_no_reparse(&sym_file, &allowed_dir));
                let _ = std::fs::remove_file(&sym_file);
            }
            Err(e) => {
                eprintln!("SKIPPED file symlink creation (privilege unavailable): {e}");
            }
        }

        let _ = std::fs::remove_dir_all(&base);
    }
}
