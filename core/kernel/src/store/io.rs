use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

use crate::paths::is_ignored_worktree_name;
use crate::security::random_hex;

/// Atomically writes `bytes` to `path` via a temp file in the same directory,
/// syncing to disk and retrying transient rename failures (e.g. antivirus/editor locks on Windows).
/// Always removes the temp file if any step fails.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("path has no parent: {}", path.display()))?;
    fs::create_dir_all(parent).map_err(|e| format!("create parent dir: {e}"))?;

    // Not named after the file: a long name plus this ending would be too long for the disk.
    let tmp_path = parent.join(format!(".evolutio.tmp.{}", random_hex(6)));

    let write_res: Result<(), String> = (|| {
        let mut f = File::create(&tmp_path)
            .map_err(|e| format!("create temp file {}: {e}", tmp_path.display()))?;
        f.write_all(bytes)
            .map_err(|e| format!("write temp file {}: {e}", tmp_path.display()))?;
        f.sync_all()
            .map_err(|e| format!("sync temp file {}: {e}", tmp_path.display()))?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    let backoffs = [10u64, 30, 60, 120];
    let mut last_err = None;
    for attempt in 0..=backoffs.len() {
        match fs::rename(&tmp_path, path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = Some(e);
                if attempt < backoffs.len() {
                    std::thread::sleep(Duration::from_millis(backoffs[attempt]));
                }
            }
        }
    }

    let _ = fs::remove_file(&tmp_path);
    Err(format!(
        "rename temp file to {}: {}",
        path.display(),
        last_err.unwrap()
    ))
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

pub fn collect_files_recursive(
    root: &Path,
    dir: &Path,
    out: &mut Vec<String>,
    skip_symlinks: bool,
) -> Result<(), String> {
    let entries = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("read_dir {}: {e}", dir.display())),
    };
    for entry in entries {
        let entry = entry.map_err(|e| format!("dir entry: {e}"))?;
        let path = entry.path();
        let name = entry.file_name();
        // Such a name cannot be written down as a genome path, and would be mistaken for another.
        let Some(name) = name.to_str().filter(|n| !n.contains('\\')) else {
            if skip_symlinks {
                tracing::warn!("Left out a file whose name cannot be stored: {name:?}");
                continue;
            }
            return Err(format!("file name cannot be stored: {name:?}"));
        };
        if is_ignored_worktree_name(name) {
            continue;
        }
        let meta =
            fs::symlink_metadata(&path).map_err(|e| format!("metadata {}: {e}", path.display()))?;
        if meta.file_type().is_symlink() {
            if skip_symlinks {
                continue;
            }
            return Err(format!("symbolic link not allowed: {}", path.display()));
        }
        if meta.is_dir() {
            collect_files_recursive(root, &path, out, skip_symlinks)?;
        } else if meta.is_file() {
            let rel = path
                .strip_prefix(root)
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .replace('\\', "/");
            out.push(rel);
        }
    }
    Ok(())
}

pub fn prune_empty_dirs(dir: &Path, is_root: bool) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        if let Ok(meta) = fs::symlink_metadata(&path)
            && meta.is_dir()
            && !meta.file_type().is_symlink()
        {
            prune_empty_dirs(&path, false);
        }
    }
    if !is_root
        && fs::read_dir(dir)
            .map(|mut rd| rd.next().is_none())
            .unwrap_or(false)
    {
        let _ = fs::remove_dir(dir);
    }
}

pub fn changed_prefixes(
    old_tree: &BTreeMap<String, String>,
    new_tree: &BTreeMap<String, String>,
) -> Vec<String> {
    let mut changed = Vec::new();
    for (k, v) in new_tree {
        if old_tree.get(k) != Some(v) {
            changed.push(k.clone());
        }
    }
    for k in old_tree.keys() {
        if !new_tree.contains_key(k) {
            changed.push(k.clone());
        }
    }
    changed
}

pub fn touches_frame_or_bridge(
    old_tree: &BTreeMap<String, String>,
    new_tree: &BTreeMap<String, String>,
) -> bool {
    changed_prefixes(old_tree, new_tree)
        .iter()
        .any(|p| p.starts_with("frame/") || p.starts_with("bridge/"))
}

pub fn trim_ascii_whitespace(mut s: &[u8]) -> &[u8] {
    while let Some(&first) = s.first() {
        if first.is_ascii_whitespace() {
            s = &s[1..];
        } else {
            break;
        }
    }
    while let Some(&last) = s.last() {
        if last.is_ascii_whitespace() {
            s = &s[..s.len() - 1];
        } else {
            break;
        }
    }
    s
}

pub fn is_disk_full_error(err: &str) -> bool {
    let low = err.to_ascii_lowercase();
    low.contains("no space left")
        || low.contains("enospc")
        || low.contains("disk full")
        || low.contains("os error 28")
        || low.contains("not enough space")
        || low.contains("storagefull")
        || low.contains("quota exceeded")
}

/// Converts any low-level disk/filesystem error into a plain player-facing sentence with zero paths.
pub fn plain_disk_error(err: &str) -> String {
    if is_disk_full_error(err) {
        return "Your disk is full, so Evolutio could not save your changes. Free up some space and try again."
            .to_string();
    }
    let low = err.to_ascii_lowercase();
    if low.contains("permission denied") || low.contains("read-only file system") {
        return "Evolutio could not write to its data folder. Check disk permissions and try again."
            .to_string();
    }
    "Could not save to disk. Check that you have free disk space and try again.".to_string()
}

pub fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Pure-Rust UTC ISO-8601 timestamp.
pub fn now_iso8601() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86400) as i64;
    let rem = secs % 86400;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };

    format!("{y:04}-{m:02}-{d:02}T{hour:02}:{min:02}:{sec:02}Z")
}
