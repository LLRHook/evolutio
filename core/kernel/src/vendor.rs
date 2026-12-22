use std::path::Path;
use std::time::Duration;

use futures_util::StreamExt;
use tokio_util::sync::CancellationToken;

use crate::paths::{normalize_genome_path, resolve_under_root_no_symlinks};
use crate::store::atomic_write;

pub const DEFAULT_JSDELIVR_BASE: &str = "https://cdn.jsdelivr.net/npm";
pub const MAX_VENDOR_BYTES: usize = 5 * 1024 * 1024; // 5 MiB
pub const DEFAULT_VENDOR_TIMEOUT: Duration = Duration::from_secs(30);

/// Validates a `package@exact_version` specification (supporting scoped `@org/pkg@1.2.3`).
/// Refuses `%` so encoded traversal can never escape `/npm/`.
pub fn validate_exact_package(package: &str) -> Result<(), String> {
    if package.is_empty()
        || package.contains("..")
        || package.contains('\\')
        || package.contains('%')
        || package.contains('?')
        || package.contains('#')
        || package.chars().any(char::is_whitespace)
    {
        return Err("Invalid package name.".to_string());
    }
    let at_pos = package.rfind('@').ok_or_else(|| {
        "Vendor package must include an exact version, e.g. three@0.170.0.".to_string()
    })?;
    if at_pos == 0 {
        return Err("Vendor package must include an exact version after @.".to_string());
    }
    let name = &package[..at_pos];
    let version = &package[at_pos + 1..];
    if name.is_empty() || version.is_empty() {
        return Err("Vendor package name and version must not be empty.".to_string());
    }
    let valid_name = name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'@' | b'/' | b'-' | b'_' | b'.'));
    if !valid_name || name.ends_with('/') {
        return Err("Invalid characters in vendor package name.".to_string());
    }
    if !version.as_bytes()[0].is_ascii_digit()
        || version.contains('*')
        || version.contains('^')
        || version.contains('~')
        || version.contains('x')
        || version.contains('X')
        || version.contains('/')
        || !version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'))
    {
        return Err(format!(
            "Vendor version '{version}' must be an exact version number like 0.170.0."
        ));
    }
    Ok(())
}

/// Fetches a single file from the jsDelivr npm mirror, honouring cancellation and timeout.
/// Refuses `%` in both `package` and `file` so encoded traversal cannot leave `/npm/`.
#[allow(clippy::too_many_arguments)]
pub async fn fetch_vendor_file(
    client: &reqwest::Client,
    mirror_base: &str,
    candidate_root: &Path,
    package: &str,
    file: &str,
    as_path: &str,
    cancel: CancellationToken,
    timeout: Duration,
) -> Result<usize, String> {
    validate_exact_package(package)?;
    if file.contains('%') || file.contains('?') || file.contains('#') {
        return Err(
            "Percent-encoding, query strings, and fragments are forbidden in vendor file paths."
                .to_string(),
        );
    }
    let clean_file =
        normalize_genome_path(file, false).map_err(|e| format!("Invalid vendor file path: {e}"))?;
    let clean_as = normalize_genome_path(as_path, false)
        .map_err(|e| format!("Invalid destination path: {e}"))?;
    let dest = resolve_under_root_no_symlinks(candidate_root, &clean_as)
        .map_err(|e| format!("Invalid destination path: {e}"))?;

    let url = format!(
        "{}/{}/{}",
        mirror_base.trim_end_matches('/'),
        package,
        clean_file
    );

    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);

    let resp = tokio::select! {
        _ = cancel.cancelled() => return Err("Stopped.".to_string()),
        _ = &mut deadline => return Err("Vendor download timed out.".to_string()),
        r = client.get(&url).send() => r.map_err(|e| format!("Failed to fetch vendor package: {e}"))?,
    };

    if !resp.status().is_success() {
        return Err(format!(
            "Vendor mirror returned HTTP {} for {package}/{clean_file}.",
            resp.status().as_u16()
        ));
    }
    if let Some(len) = resp.content_length()
        && len as usize > MAX_VENDOR_BYTES
    {
        return Err(format!(
            "Vendor file exceeds {} byte size limit.",
            MAX_VENDOR_BYTES
        ));
    }

    let mut buf = Vec::new();
    let mut stream = resp.bytes_stream();
    loop {
        let next = tokio::select! {
            _ = cancel.cancelled() => return Err("Stopped.".to_string()),
            _ = &mut deadline => return Err("Vendor download timed out.".to_string()),
            item = stream.next() => item,
        };
        let Some(chunk_res) = next else {
            break;
        };
        let chunk = chunk_res.map_err(|e| format!("Failed reading vendor stream: {e}"))?;
        if buf.len() + chunk.len() > MAX_VENDOR_BYTES {
            return Err(format!(
                "Vendor file exceeds {} byte size limit.",
                MAX_VENDOR_BYTES
            ));
        }
        buf.extend_from_slice(&chunk);
    }

    atomic_write(&dest, &buf)?;
    Ok(buf.len())
}
