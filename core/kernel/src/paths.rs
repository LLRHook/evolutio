use std::path::{Path, PathBuf};

use percent_encoding::percent_decode_str;

const WINDOWS_RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "COM¹", "COM²", "COM³", "CONIN$", "CONOUT$", "LPT¹", "LPT²", "LPT³", "LPT1", "LPT2",
    "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathError {
    Empty,
    InvalidChars,
    AbsoluteOrDrive,
    Traversal,
    WindowsDevice,
    Symlink,
}

impl std::fmt::Display for PathError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PathError::Empty => write!(f, "path must not be empty"),
            PathError::InvalidChars => write!(f, "path contains forbidden characters"),
            PathError::AbsoluteOrDrive => {
                write!(f, "absolute paths and drive prefixes are forbidden")
            }
            PathError::Traversal => write!(f, "path traversal is forbidden"),
            PathError::WindowsDevice => write!(f, "reserved device names are forbidden"),
            PathError::Symlink => write!(f, "symbolic links are forbidden"),
        }
    }
}

impl std::error::Error for PathError {}

/// Returns true for dotfiles, editor backups/locks, OS metadata, and temp files that
/// should be ignored when watching or snapshotting `genome/`.
pub fn is_ignored_worktree_name(name: &str) -> bool {
    if name.is_empty() {
        return true;
    }
    if name.starts_with('.') {
        return true;
    }
    if name.ends_with('~')
        || (name.starts_with('#') && name.ends_with('#'))
        || name.ends_with(".swp")
        || name.ends_with(".swo")
        || name.ends_with(".swx")
        || name.ends_with(".tmp")
        || name.contains(".tmp.")
    {
        return true;
    }
    matches!(
        name.to_ascii_lowercase().as_str(),
        "thumbs.db" | "desktop.ini" | "ehthumbs.db"
    )
}

/// Validates and normalizes a relative genome path (file or subdirectory).
/// If `allow_empty` is true, `""` or `"."` normalizes to `""`.
pub fn normalize_genome_path(raw: &str, allow_empty: bool) -> Result<String, PathError> {
    if raw.is_empty() {
        return if allow_empty {
            Ok(String::new())
        } else {
            Err(PathError::Empty)
        };
    }

    if raw.bytes().any(|b| b == 0 || b < 0x20 || b == 0x7f) {
        return Err(PathError::InvalidChars);
    }

    // Reject backslashes outright so Windows traversal forms cannot slip through.
    if raw.contains('\\') {
        return Err(PathError::Traversal);
    }

    // Reject absolute paths and UNC/scheme-like prefixes.
    if raw.starts_with('/') {
        return Err(PathError::AbsoluteOrDrive);
    }

    // Reject drive letters (C:...) or alternate data streams (foo:bar).
    if raw.contains(':') {
        return Err(PathError::AbsoluteOrDrive);
    }

    // Reject characters that Windows filesystems cannot write so seeds & paths stay portable.
    if raw
        .chars()
        .any(|c| matches!(c, '<' | '>' | '"' | '|' | '?' | '*'))
    {
        return Err(PathError::InvalidChars);
    }

    let trimmed = raw.trim_end_matches('/');
    if trimmed.is_empty() {
        return if allow_empty {
            Ok(String::new())
        } else {
            Err(PathError::Empty)
        };
    }
    if trimmed == "." {
        return if allow_empty {
            Ok(String::new())
        } else {
            Err(PathError::Traversal)
        };
    }

    let mut clean_parts = Vec::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() {
            return Err(PathError::Traversal);
        }
        if seg == "." || seg == ".." {
            return Err(PathError::Traversal);
        }
        // Windows strips trailing dots/spaces which can bypass checks.
        if seg.ends_with('.') || seg.ends_with(' ') {
            return Err(PathError::InvalidChars);
        }
        if is_windows_device_name(seg) {
            return Err(PathError::WindowsDevice);
        }
        clean_parts.push(seg);
    }

    if clean_parts.is_empty() {
        return if allow_empty {
            Ok(String::new())
        } else {
            Err(PathError::Empty)
        };
    }

    Ok(clean_parts.join("/"))
}

/// Validates an HTTP URL path tail (possibly percent-encoded, even double-encoded) into a normalized relative path.
pub fn normalize_http_subpath(raw_url_path: &str, allow_empty: bool) -> Result<String, PathError> {
    if raw_url_path.contains('\\') || raw_url_path.contains('\0') {
        return Err(PathError::Traversal);
    }

    let decoded = percent_decode_str(raw_url_path)
        .decode_utf8()
        .map_err(|_| PathError::InvalidChars)?;

    let decoded_twice = percent_decode_str(&decoded)
        .decode_utf8()
        .map_err(|_| PathError::InvalidChars)?;
    if decoded_twice.contains("..") || decoded_twice.contains('\\') || decoded_twice.contains('\0')
    {
        return Err(PathError::Traversal);
    }

    let stripped = decoded.trim_start_matches('/');
    normalize_genome_path(stripped, allow_empty)
}

fn is_windows_device_name(segment: &str) -> bool {
    let stem = segment.split('.').next().unwrap_or(segment);
    let upper = stem.to_ascii_uppercase();
    WINDOWS_RESERVED.contains(&upper.as_str())
}

/// Resolves a normalized relative path under `root`, refusing any symlink along the chain.
pub fn resolve_under_root_no_symlinks(
    root: &Path,
    normalized_rel: &str,
) -> Result<PathBuf, PathError> {
    if !normalized_rel.is_empty() {
        normalize_genome_path(normalized_rel, false)?;
    }

    let mut cur = root.to_path_buf();
    if let Ok(meta) = std::fs::symlink_metadata(&cur)
        && meta.file_type().is_symlink()
    {
        return Err(PathError::Symlink);
    }

    for part in normalized_rel.split('/').filter(|s| !s.is_empty()) {
        cur.push(part);
        match std::fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(PathError::Symlink);
                }
            }
            // Nothing there, or a file where this path has a folder: no link to follow either way.
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) => {}
            Err(_) => return Err(PathError::InvalidChars),
        }
    }
    Ok(cur)
}
