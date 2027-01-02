//! Maintained HTTPS/HTTP client for OTA manifests and resumable package downloads.
//! Powered by `reqwest` (`hyper` + `native-tls`) with TLS 1.2+ minimum, strict OS certificate
//! and hostname verification, HTTPS-downgrade-blocking redirect policy, strict `Content-Range`
//! and strong `ETag` identity validation on resume, size caps, cancellation, and `sync_all()`.

use std::fs::File;
use std::future::Future;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use futures::StreamExt;
use reqwest::header::{CONTENT_LENGTH, CONTENT_RANGE, ETAG, IF_RANGE, RANGE};
use reqwest::{redirect, tls, Client, StatusCode};

use crate::updates::manifest::{validate_update_url, MAX_PACKAGE_BYTES};

const MAX_REDIRECTS: usize = 5;
const MAX_MANIFEST_BYTES: u64 = 2 * 1024 * 1024;
const MAX_ETAG_BYTES: usize = 256;
const MAX_DOWNLOAD_DURATION: Duration = Duration::from_secs(30 * 60);
const CANCEL_POLL_INTERVAL: Duration = Duration::from_secs(1);

fn build_client(allow_insecure_loopback: bool) -> Result<Client, String> {
    let policy = redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= MAX_REDIRECTS {
            return attempt.error("Too many redirects during OTA request");
        }
        let next = attempt.url();
        if let Some(prev) = attempt.previous().last() {
            if prev.scheme() == "https" && next.scheme() == "http" {
                return attempt.error("Refusing insecure HTTPS-to-HTTP redirect during OTA update");
            }
        }
        if let Err(reason) = validate_update_url(next.as_str(), allow_insecure_loopback) {
            return attempt.error(reason);
        }
        attempt.follow()
    });

    Client::builder()
        .min_tls_version(tls::Version::TLS_1_2)
        .danger_accept_invalid_certs(false)
        .danger_accept_invalid_hostnames(false)
        .redirect(policy)
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(30))
        .user_agent("CelestialMail-OTA/2.0")
        .build()
        .map_err(|e| format!("Failed initializing OTA HTTP client: {e}"))
}

pub fn is_strong_etag(raw: &str) -> bool {
    let t = raw.trim();
    if t.len() < 2 || t.len() > MAX_ETAG_BYTES || !t.is_ascii() {
        return false;
    }
    if t.bytes().any(|b| b.is_ascii_control()) {
        return false;
    }
    let Some(inner) = t.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return false;
    };
    !inner.contains('"')
}

/// Strictly parses `Content-Range: bytes START-END/TOTAL` (rejects wildcards and invalid ranges).
pub fn parse_content_range(header_val: &str) -> Result<(u64, u64, u64), String> {
    let trimmed = header_val.trim();
    let rest = trimmed
        .strip_prefix("bytes ")
        .ok_or_else(|| format!("Invalid Content-Range unit: '{trimmed}'"))?;
    let (range_part, total_part) = rest
        .split_once('/')
        .ok_or_else(|| format!("Malformed Content-Range header: '{trimmed}'"))?;
    let (start_s, end_s) = range_part
        .split_once('-')
        .ok_or_else(|| format!("Malformed Content-Range span: '{trimmed}'"))?;
    let start = start_s
        .trim()
        .parse::<u64>()
        .map_err(|_| format!("Invalid Content-Range start: '{trimmed}'"))?;
    let end = end_s
        .trim()
        .parse::<u64>()
        .map_err(|_| format!("Invalid Content-Range end: '{trimmed}'"))?;
    let total = total_part
        .trim()
        .parse::<u64>()
        .map_err(|_| format!("Invalid Content-Range total: '{trimmed}'"))?;
    if total == 0 || start > end || end >= total {
        return Err(format!("Inconsistent Content-Range bounds: '{trimmed}'"));
    }
    Ok((start, end, total))
}

/// Fetches a signed update manifest JSON envelope (strictly bounded to 2 MiB).
pub async fn fetch_manifest_bytes(
    url: &str,
    allow_insecure_loopback: bool,
) -> Result<Vec<u8>, String> {
    validate_update_url(url, allow_insecure_loopback)?;
    let client = build_client(allow_insecure_loopback)?;
    let resp = client
        .get(url)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| format!("Failed fetching update manifest: {e}"))?;

    if !resp.status().is_success() {
        return Err(format!("Update server returned HTTP {}", resp.status()));
    }

    let declared_len = resp.content_length();
    if let Some(len) = declared_len {
        if len > MAX_MANIFEST_BYTES {
            return Err(format!(
                "Update manifest exceeded maximum allowed size ({MAX_MANIFEST_BYTES} bytes)"
            ));
        }
    }

    let mut out = Vec::with_capacity(declared_len.unwrap_or(8192).min(MAX_MANIFEST_BYTES) as usize);
    let mut stream = resp.bytes_stream();
    while let Some(item) = stream.next().await {
        let chunk = item.map_err(|e| format!("Network error reading update manifest: {e}"))?;
        let next_len = (out.len() as u64).saturating_add(chunk.len() as u64);
        if next_len > MAX_MANIFEST_BYTES {
            return Err(format!(
                "Update manifest exceeded maximum allowed size ({MAX_MANIFEST_BYTES} bytes)"
            ));
        }
        out.extend_from_slice(&chunk);
    }

    if let Some(len) = declared_len {
        if out.len() as u64 != len {
            return Err(format!(
                "Incomplete manifest response (declared {len} bytes, received {} bytes)",
                out.len()
            ));
        }
    }
    Ok(out)
}

pub struct DownloadOutcome {
    pub total_bytes: u64,
    pub resumed: bool,
    pub etag: Option<String>,
}

/// Downloads an update asset into `part_path` with strictly verified HTTP `Range` resume.
/// - Resume is attempted ONLY when `allow_resume` is true, a partial file exists, and a strong
///   `ETag` validator was saved for the exact same asset.
/// - A `206 Partial Content` response is accepted ONLY if `Content-Range` starts at `resume_offset`,
///   reports the exact `expected_size`, and carries the identical strong `ETag`. Otherwise the
///   partial file is discarded and a clean download from byte 0 is performed so bytes from two
///   versions can NEVER be mixed.
#[allow(clippy::too_many_arguments)]
pub async fn download_file_resumable<P>(
    url: &str,
    part_path: &Path,
    expected_size: u64,
    saved_etag: Option<&str>,
    allow_resume: bool,
    allow_insecure_loopback: bool,
    cancel_flag: Option<&AtomicBool>,
    on_progress: P,
) -> Result<DownloadOutcome, String>
where
    P: FnMut(u64, Option<u64>) + Send,
{
    download_file_resumable_with_etag(
        url,
        part_path,
        expected_size,
        saved_etag,
        allow_resume,
        allow_insecure_loopback,
        cancel_flag,
        |_| {},
        on_progress,
    )
    .await
}

/// Like [`download_file_resumable`], but invokes `on_strong_etag` as soon as a strong `ETag`
/// header arrives on the HTTP response — so even an interrupted first download can resume via
/// verified `Range` + `If-Range` on retry.
#[allow(clippy::too_many_arguments)]
pub async fn download_file_resumable_with_etag<E, P>(
    url: &str,
    part_path: &Path,
    expected_size: u64,
    saved_etag: Option<&str>,
    allow_resume: bool,
    allow_insecure_loopback: bool,
    cancel_flag: Option<&AtomicBool>,
    mut on_strong_etag: E,
    on_progress: P,
) -> Result<DownloadOutcome, String>
where
    E: FnMut(&str) + Send,
    P: FnMut(u64, Option<u64>) + Send,
{
    download_file_resumable_with_async_etag(
        url,
        part_path,
        expected_size,
        saved_etag,
        allow_resume,
        allow_insecure_loopback,
        cancel_flag,
        |etag| {
            on_strong_etag(&etag);
            async { Ok(()) }
        },
        on_progress,
    )
    .await
}

/// Like [`download_file_resumable_with_etag`], but awaits `on_strong_etag` so callers can persist
/// the strong `ETag` under `OtaTxLock` on a blocking worker without stalling an async runtime thread.
#[allow(clippy::too_many_arguments)]
pub async fn download_file_resumable_with_async_etag<E, EFut, P>(
    url: &str,
    part_path: &Path,
    expected_size: u64,
    saved_etag: Option<&str>,
    allow_resume: bool,
    allow_insecure_loopback: bool,
    cancel_flag: Option<&AtomicBool>,
    mut on_strong_etag: E,
    mut on_progress: P,
) -> Result<DownloadOutcome, String>
where
    E: FnMut(String) -> EFut + Send,
    EFut: Future<Output = Result<(), String>> + Send,
    P: FnMut(u64, Option<u64>) + Send,
{
    validate_update_url(url, allow_insecure_loopback)?;
    if expected_size == 0 || expected_size > MAX_PACKAGE_BYTES {
        return Err(format!(
            "Invalid expected update package size ({expected_size} bytes; allowed 1..={MAX_PACKAGE_BYTES})"
        ));
    }

    if let Some(parent) = part_path.parent() {
        crate::updates::fs_safety::ensure_dir_no_reparse(parent)
            .map_err(|e| format!("Failed verifying update download dir: {e}"))?;
    }

    let client = build_client(allow_insecure_loopback)?;
    let existing_len = if allow_resume {
        std::fs::metadata(part_path).map(|m| m.len()).unwrap_or(0)
    } else {
        0
    };
    let strong_saved_etag = saved_etag.filter(|s| is_strong_etag(s));

    // Only attempt resume when partial exists, is strictly smaller than target, and has strong ETag.
    let mut resume_offset = if allow_resume
        && existing_len > 0
        && existing_len < expected_size
        && strong_saved_etag.is_some()
    {
        Some(existing_len)
    } else {
        None
    };

    for attempt in 0..2 {
        let mut req = client.get(url);
        if let (Some(offset), Some(etag)) = (resume_offset, strong_saved_etag) {
            req = req
                .header(RANGE, format!("bytes={offset}-"))
                .header(IF_RANGE, etag);
        }

        let resp = req
            .send()
            .await
            .map_err(|e| format!("Failed starting update download: {e}"))?;

        let status = resp.status();
        let resp_etag = resp
            .headers()
            .get(ETAG)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);

        // If 416 Range Not Satisfiable on a resume attempt, discard partial and restart once cleanly.
        if status == StatusCode::RANGE_NOT_SATISFIABLE && resume_offset.is_some() && attempt == 0 {
            let _ = std::fs::remove_file(part_path);
            resume_offset = None;
            continue;
        }

        if !status.is_success() {
            return Err(format!("Asset download failed with HTTP {status}"));
        }

        let is_resumed = if status == StatusCode::PARTIAL_CONTENT {
            let Some(offset) = resume_offset else {
                if attempt == 0 {
                    let _ = std::fs::remove_file(part_path);
                    continue;
                }
                return Err("Server returned unexpected HTTP 206 without Range request".to_string());
            };
            let cr_header = resp
                .headers()
                .get(CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            let parsed_cr = parse_content_range(cr_header);
            let etag_matches = match (strong_saved_etag, resp_etag.as_deref()) {
                (Some(saved), Some(got)) => is_strong_etag(got) && got.trim() == saved.trim(),
                _ => false,
            };
            match parsed_cr {
                Ok((start, end, total))
                    if start == offset && total == expected_size && etag_matches =>
                {
                    if let Some(cl) = resp.content_length() {
                        let span_len = end - start + 1;
                        if cl != span_len {
                            let _ = std::fs::remove_file(part_path);
                            if attempt == 0 {
                                resume_offset = None;
                                continue;
                            }
                            return Err(
                                "HTTP 206 Content-Length does not match Content-Range span".into(),
                            );
                        }
                    }
                    true
                }
                _ => {
                    // Reject untrusted or mismatched partial response; discard and restart fresh.
                    let _ = std::fs::remove_file(part_path);
                    if attempt == 0 {
                        resume_offset = None;
                        continue;
                    }
                    return Err(
                        "Server returned invalid Content-Range or mismatched ETag on resume"
                            .to_string(),
                    );
                }
            }
        } else {
            // HTTP 200 OK full download — verify declared length if provided.
            if let Some(cl) = resp
                .headers()
                .get(CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.parse::<u64>().ok())
            {
                if cl != expected_size {
                    return Err(format!(
                        "Asset Content-Length mismatch (manifest expects {expected_size} bytes, server declared {cl} bytes)"
                    ));
                }
            }
            false
        };

        let (mut file, mut total_so_far): (File, u64) = if is_resumed {
            let f = crate::updates::fs_safety::open_regular_file_write_no_reparse(
                part_path, true, false,
            )
            .map_err(|e| format!("Failed opening partial download for resume: {e}"))?;
            (f, resume_offset.unwrap_or(0))
        } else {
            let f = crate::updates::fs_safety::open_regular_file_write_no_reparse(
                part_path, false, true,
            )
            .map_err(|e| format!("Failed creating update download file: {e}"))?;
            (f, 0)
        };

        if let Some(strong_etag) = resp_etag.as_deref().filter(|e| is_strong_etag(e)) {
            if let Err(err) = on_strong_etag(strong_etag.to_string()).await {
                let _ = file.flush();
                let _ = file.sync_all();
                return Err(err);
            }
        }

        let download_deadline = Instant::now() + MAX_DOWNLOAD_DURATION;
        let mut stream = resp.bytes_stream();
        loop {
            if cancel_flag.is_some_and(|f| f.load(Ordering::Relaxed)) {
                file.flush()
                    .map_err(|e| format!("Failed flushing partial update file: {e}"))?;
                file.sync_all()
                    .map_err(|e| format!("Failed syncing partial update file: {e}"))?;
                return Err("OTA_CANCELLED".to_string());
            }
            if Instant::now() >= download_deadline {
                let _ = file.flush();
                let _ = file.sync_all();
                return Err("Update download exceeded maximum allowed duration.".to_string());
            }
            let next_item = match tokio::time::timeout(CANCEL_POLL_INTERVAL, stream.next()).await {
                Ok(item) => item,
                Err(_) => continue,
            };
            let Some(item) = next_item else {
                break;
            };
            let chunk = item.map_err(|e| {
                let _ = file.flush();
                let _ = file.sync_all();
                format!("Network error reading update package: {e}")
            })?;
            let next_total = total_so_far
                .checked_add(chunk.len() as u64)
                .ok_or_else(|| "Download byte counter overflow".to_string())?;
            if next_total > expected_size || next_total > MAX_PACKAGE_BYTES {
                let _ = std::fs::remove_file(part_path);
                return Err(format!(
                    "Update download exceeded expected size ({expected_size} bytes). Partial file discarded."
                ));
            }
            file.write_all(&chunk)
                .map_err(|e| format!("Failed writing update chunk: {e}"))?;
            total_so_far = next_total;
            on_progress(total_so_far, Some(expected_size));
        }

        file.flush()
            .map_err(|e| format!("Failed flushing downloaded update file: {e}"))?;
        file.sync_all()
            .map_err(|e| format!("Failed syncing downloaded update file: {e}"))?;

        if total_so_far != expected_size {
            return Err(format!(
                "Incomplete update download (expected {expected_size} bytes, received {total_so_far} bytes)"
            ));
        }

        return Ok(DownloadOutcome {
            total_bytes: total_so_far,
            resumed: is_resumed,
            etag: resp_etag.filter(|e| is_strong_etag(e)),
        });
    }

    Err("Update download failed after safe resume fallback".to_string())
}
