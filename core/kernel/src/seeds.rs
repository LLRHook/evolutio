use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use icu_normalizer::ComposingNormalizerBorrowed;
use serde::{Deserialize, Serialize};
use tar::EntryType;

use crate::core_rebuild::sync_core_for_life;
use crate::embed::embedded_initial_tree;
use crate::paths::{is_ignored_worktree_name, normalize_genome_path};
use crate::security::random_hex;
use crate::store::{Fate, Life, Store, is_disk_full_error, now_iso8601, plain_disk_error};

pub const MAX_SEED_COMPRESSED_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_SEED_UNCOMPRESSED_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_SEED_ENTRIES: usize = 2_000;
pub const MAX_GENOME_FILE_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_WORLD_BIN_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_MANIFEST_BYTES: usize = 256 * 1024;
pub const MAX_PORTRAIT_BYTES: usize = 512 * 1024;
// Common filesystems stop at 255.
pub const MAX_PATH_COMPONENT_BYTES: usize = 240;
pub const MAX_PATH_DEPTH: usize = 32;
pub const MAX_PATH_TOTAL_BYTES: usize = 512;

/// Normalizes a path via Unicode NFC + full case folding (so `Ä`/`ä`, `é` NFC/NFD, `ß`/`SS`,
/// and `Rules`/`rules` produce identical keys across macOS, Windows, and Linux filesystems).
fn unicode_fold_path(path: &str) -> String {
    let nfc = ComposingNormalizerBorrowed::new_nfc();
    let step1 = nfc.normalize(path);
    let mut folded = String::with_capacity(step1.len());
    // Lower case first, so that `ẞ` becomes `ß` and then `ss` like every other spelling of it.
    for ch in step1.chars().flat_map(char::to_lowercase) {
        folded.extend(ch.to_uppercase().flat_map(char::to_lowercase));
    }
    nfc.normalize(&folded).into_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeedManifest {
    pub format_version: u32,
    #[serde(default)]
    pub app_version: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub exported_at: String,
    #[serde(default)]
    pub includes_world: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub world_omitted_reason: Option<String>,
    #[serde(default)]
    pub includes_player_memory: bool,
    #[serde(default)]
    pub includes_core_changes: bool,
    #[serde(default)]
    pub core_changed_files: Vec<String>,
    #[serde(default)]
    pub file_count: usize,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportSeedOptions {
    #[serde(default)]
    pub include_world: bool,
    #[serde(default)]
    pub include_player_memory: bool,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SeedExportInfo {
    pub life: String,
    pub title: String,
    pub note: String,
    pub has_world_save: bool,
    pub world_size_bytes: usize,
    pub world_too_large_for_export: bool,
    pub has_player_memory: bool,
    pub core_changed_files: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SeedInspection {
    pub title: String,
    pub note: String,
    pub app_version: String,
    pub file_count: usize,
    pub total_bytes: usize,
    pub includes_world: bool,
    pub includes_player_memory: bool,
    pub includes_core_changes: bool,
    pub core_changed_files: Vec<String>,
    pub includes_mind_guides: bool,
    pub mind_guide_files: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ParsedSeed {
    pub inspection: SeedInspection,
    pub genome_files: BTreeMap<String, Vec<u8>>,
    pub world_bin: Option<Vec<u8>>,
    pub portrait: Option<(Vec<u8>, &'static str)>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GrowSeedResult {
    pub life: String,
    pub title: String,
    pub includes_world: bool,
    pub core_code_included: bool,
    pub core_code_stripped: bool,
    pub mind_guides_included: bool,
    pub mind_guides_stripped: bool,
    pub restart_core: bool,
}

pub fn current_export_info(store: &Store) -> SeedExportInfo {
    let life = store.current_life();
    let world_size_bytes = store
        .load_world_state(&life.id)
        .ok()
        .flatten()
        .map(|b| b.len())
        .unwrap_or(0);
    let has_world_save = world_size_bytes > 0;
    let world_too_large_for_export = world_size_bytes > MAX_WORLD_BIN_BYTES;
    let has_player_memory = life
        .tree
        .get("memory/player.md")
        .and_then(|sha| store.get_object(sha).ok())
        .is_some_and(|b| !String::from_utf8_lossy(&b).trim().is_empty());
    let embedded = embedded_initial_tree().unwrap_or_default();
    let core_changed_files = diff_changed_core_files(store, life, &embedded);
    SeedExportInfo {
        life: life.id.clone(),
        title: life.title.clone(),
        note: life.note.clone(),
        has_world_save,
        world_size_bytes,
        world_too_large_for_export,
        has_player_memory,
        core_changed_files,
    }
}

/// The core files the player's game changed. A core nobody changed may still differ from this
/// program's: it is the one of the release that made the version.
fn diff_changed_core_files(
    store: &Store,
    life: &Life,
    embedded: &BTreeMap<String, Vec<u8>>,
) -> Vec<String> {
    let mut changed = Vec::new();
    if !life.core_modified && life.custom_core_id.is_none() {
        return changed;
    }
    for (path, sha) in &life.tree {
        if !path.starts_with("core/") {
            continue;
        }
        let Ok(bytes) = store.get_object(sha) else {
            continue;
        };
        if embedded.get(path) != Some(&bytes) {
            changed.push(path.clone());
        }
    }
    changed.sort();
    changed
}

/// Exports the current life into a single `.evolutio` (gzipped tar) archive.
/// `memory/player.md` is NEVER exported unless `opts.include_player_memory` is explicitly true.
pub fn export_current_seed(
    store: &Store,
    opts: &ExportSeedOptions,
) -> Result<(Vec<u8>, String, SeedManifest), String> {
    let life = store.current_life();
    let embedded = embedded_initial_tree()?;
    let core_changed_files = diff_changed_core_files(store, life, &embedded);
    let core_changed_set: BTreeSet<&str> = core_changed_files.iter().map(String::as_str).collect();

    let mut world_omitted_reason: Option<String> = None;
    let world_bytes = if opts.include_world {
        match store
            .load_world_state(&life.id)
            .map_err(|e| e.to_string())?
        {
            Some(b) if b.len() > MAX_WORLD_BIN_BYTES => {
                let mb = b.len() / (1024 * 1024);
                world_omitted_reason = Some(format!(
                    "The living world save ({mb} MiB) was left out because seeds can include worlds up to 32 MiB."
                ));
                None
            }
            Some(b) if !b.is_empty() => Some(b),
            _ => None,
        }
    } else {
        None
    };
    let portrait = store
        .load_portrait(&life.id)?
        .filter(|(b, _)| !b.is_empty() && b.len() <= MAX_PORTRAIT_BYTES);

    let mut exported_files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut includes_player_memory = false;

    for (rel, sha) in &life.tree {
        if rel == "memory/player.md" {
            if !opts.include_player_memory {
                continue;
            }
            includes_player_memory = true;
        }
        if rel.starts_with("core/") && !core_changed_set.contains(rel.as_str()) {
            // Omit unchanged Rust core files so seeds stay compact and clean.
            continue;
        }
        let bytes = store.get_object(sha)?;
        exported_files.push((rel.clone(), bytes));
    }

    let title = opts
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&life.title)
        .chars()
        .take(80)
        .collect::<String>();
    let note = opts
        .note
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&life.note)
        .chars()
        .take(240)
        .collect::<String>();

    let manifest = SeedManifest {
        format_version: 1,
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        title: if title.is_empty() {
            "Evolutio seed".to_string()
        } else {
            title
        },
        note,
        exported_at: now_iso8601(),
        includes_world: world_bytes.is_some(),
        world_omitted_reason,
        includes_player_memory,
        includes_core_changes: !core_changed_files.is_empty(),
        core_changed_files,
        file_count: exported_files.len(),
    };

    let manifest_bytes =
        serde_json::to_vec_pretty(&manifest).map_err(|e| format!("serialize manifest: {e}"))?;

    let encoder = GzEncoder::new(Vec::new(), Compression::default());
    let mut builder = tar::Builder::new(encoder);

    append_tar_file(&mut builder, "manifest.json", &manifest_bytes)?;
    for (rel, bytes) in &exported_files {
        append_tar_file(&mut builder, &format!("genome/{rel}"), bytes)?;
    }
    if let Some(ref w) = world_bytes {
        append_tar_file(&mut builder, "world.bin", w)?;
    }
    if let Some((ref p, mime)) = portrait {
        let name = if mime == "image/webp" {
            "portrait.webp"
        } else {
            "portrait.png"
        };
        append_tar_file(&mut builder, name, p)?;
    }

    let encoder = builder
        .into_inner()
        .map_err(|e| format!("finish seed archive: {e}"))?;
    let archive_bytes = encoder
        .finish()
        .map_err(|e| format!("compress seed archive: {e}"))?;

    if archive_bytes.len() > MAX_SEED_COMPRESSED_BYTES {
        return Err("This seed is larger than the 32 MiB size limit.".to_string());
    }

    let filename = format!("{}.evolutio", slugify_filename(&manifest.title));
    Ok((archive_bytes, filename, manifest))
}

/// Where an exported seed may go, best first, each with the name a player knows it by.
pub fn seed_folders() -> Vec<(PathBuf, &'static str)> {
    let home = dirs::home_dir();
    let downloads = dirs::download_dir().or_else(|| Some(home.as_ref()?.join("Downloads")));
    [(downloads, "Downloads folder"), (home, "home folder")]
        .into_iter()
        .filter_map(|(dir, name)| Some((dir?, name)))
        .filter(|(dir, _)| dir.is_dir())
        .collect()
}

/// Saves a seed in the first folder that takes it, never over a file that is already there.
/// Returns the file's name and the folder's.
pub fn save_seed_file(
    bytes: &[u8],
    filename: &str,
    folders: &[(PathBuf, &'static str)],
) -> Result<(String, &'static str), String> {
    for (dir, folder) in folders {
        match write_new_file(dir, filename, bytes) {
            Ok(name) => return Ok((name, folder)),
            Err(e) if is_disk_full_error(&e.to_string()) => {
                return Err(plain_disk_error(&e.to_string()));
            }
            Err(e) => tracing::warn!("seed not saved in the {folder}: {e}"),
        }
    }
    Err("Evolutio could not save the seed in your Downloads folder or your home folder. Check that new files are allowed there and try again.".to_string())
}

fn write_new_file(dir: &Path, filename: &str, bytes: &[u8]) -> std::io::Result<String> {
    let (stem, ending) = filename.rsplit_once('.').unwrap_or((filename, "evolutio"));
    let mut n = 1;
    let (name, mut file) = loop {
        let name = match n {
            1 => filename.to_string(),
            _ => format!("{stem} ({n}).{ending}"),
        };
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dir.join(&name))
        {
            Ok(file) => break (name, file),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 10_000 => n += 1,
            Err(e) => return Err(e),
        }
    };
    if let Err(e) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(dir.join(&name));
        return Err(e);
    }
    Ok(name)
}

fn append_tar_file<W: std::io::Write>(
    builder: &mut tar::Builder<W>,
    path: &str,
    bytes: &[u8],
) -> Result<(), String> {
    let mut header = tar::Header::new_gnu();
    header.set_size(bytes.len() as u64);
    header.set_mode(0o644);
    header.set_mtime(0);
    header.set_cksum();
    builder
        .append_data(&mut header, path, bytes)
        .map_err(|e| format!("append {path}: {e}"))
}

fn slugify_filename(title: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
        if out.len() >= 40 {
            break;
        }
    }
    let trimmed = out.trim_matches('-');
    let device = match trimmed.len() {
        3 => ["con", "prn", "aux", "nul"].contains(&trimmed),
        4 => ["com", "lpt"].contains(&&trimmed[..3]) && trimmed.as_bytes()[3].is_ascii_digit(),
        _ => false,
    };
    if trimmed.is_empty() {
        "evolutio-seed".to_string()
    } else if device {
        // Windows keeps these names for itself.
        format!("{trimmed}-seed")
    } else {
        trimmed.to_string()
    }
}

/// Validates and parses an untrusted `.evolutio` archive with strict size, entry, symlink,
/// and path limits. Never writes to disk and never trusts manifest claims about core code.
pub fn parse_untrusted_seed(compressed: &[u8]) -> Result<ParsedSeed, String> {
    if compressed.is_empty() {
        return Err("The seed file is empty.".to_string());
    }
    if compressed.len() > MAX_SEED_COMPRESSED_BYTES {
        return Err("This seed file is larger than the 32 MiB limit.".to_string());
    }

    let decoder = GzDecoder::new(Cursor::new(compressed));
    // Cap total decompressed stream bytes to stop gzip bombs before they can consume memory.
    let limited = decoder.take((MAX_SEED_UNCOMPRESSED_BYTES as u64) + 1);
    let mut archive = tar::Archive::new(limited);

    let entries = archive
        .entries()
        .map_err(|_| "This file is not a valid .evolutio seed archive.".to_string())?;

    let mut seen_paths = BTreeSet::new();
    let mut seen_lower_paths = BTreeSet::new();
    let mut entry_count = 0usize;
    let mut total_uncompressed = 0usize;
    let mut manifest_raw: Option<Vec<u8>> = None;
    let mut world_bin: Option<Vec<u8>> = None;
    let mut portrait: Option<(Vec<u8>, &'static str)> = None;
    let mut genome_files: BTreeMap<String, Vec<u8>> = BTreeMap::new();

    for entry_res in entries {
        let mut entry = entry_res.map_err(|_| {
            "This seed archive is damaged or exceeded the 64 MiB limit.".to_string()
        })?;
        entry_count += 1;
        if entry_count > MAX_SEED_ENTRIES {
            return Err(format!(
                "This seed contains more than {MAX_SEED_ENTRIES} entries and was refused."
            ));
        }

        let etype = entry.header().entry_type();
        match etype {
            EntryType::Symlink | EntryType::Link => {
                return Err("This seed contains links, which are not allowed.".to_string());
            }
            EntryType::Directory => continue,
            EntryType::Regular | EntryType::Continuous => {}
            _ => {
                return Err(
                    "This seed contains unsupported special files and was refused.".to_string(),
                );
            }
        }

        let clean_top = {
            let raw_path_bytes = entry.path_bytes();
            let raw_path = std::str::from_utf8(&raw_path_bytes).map_err(|_| {
                "This seed contains a non-UTF-8 file path and was refused.".to_string()
            })?;
            if raw_path.starts_with('/')
                || raw_path.contains('\\')
                || raw_path.contains('\0')
                || raw_path.contains("..")
            {
                return Err(format!("Unsafe path in seed refused: {raw_path}"));
            }
            let clean = raw_path.trim_start_matches("./").to_string();
            if clean.is_empty() || !seen_paths.insert(clean.clone()) {
                return Err(format!("Duplicate or empty path in seed: {raw_path}"));
            }
            if !seen_lower_paths.insert(unicode_fold_path(&clean)) {
                return Err(format!(
                    "Paths differing only by letter case or Unicode form are not allowed in seeds: {raw_path}"
                ));
            }
            if clean.len() > MAX_PATH_TOTAL_BYTES {
                return Err(
                    "This seed contains a path that is too long and was refused.".to_string(),
                );
            }
            let segs: Vec<&str> = clean.split('/').collect();
            if segs.len() > MAX_PATH_DEPTH {
                return Err(
                    "This seed contains folders nested too deeply and was refused.".to_string(),
                );
            }
            if segs.iter().any(|s| s.len() > MAX_PATH_COMPONENT_BYTES) {
                return Err(format!(
                    "This seed contains a file or folder name longer than {MAX_PATH_COMPONENT_BYTES} bytes and was refused."
                ));
            }
            clean
        };

        let declared_size = entry
            .header()
            .size()
            .map_err(|_| "Corrupt entry header in seed.".to_string())?;
        let per_file_limit = if clean_top == "manifest.json" {
            MAX_MANIFEST_BYTES
        } else if clean_top == "world.bin" {
            MAX_WORLD_BIN_BYTES
        } else if clean_top == "portrait.webp" || clean_top == "portrait.png" {
            MAX_PORTRAIT_BYTES
        } else if clean_top.starts_with("genome/") {
            MAX_GENOME_FILE_BYTES
        } else {
            return Err(format!("Unexpected file in seed refused: {clean_top}"));
        };

        if declared_size > per_file_limit as u64 {
            return Err(format!("File {clean_top} in seed exceeds its size limit."));
        }

        let mut buf = Vec::new();
        entry
            .by_ref()
            .take((per_file_limit as u64) + 1)
            .read_to_end(&mut buf)
            .map_err(|_| "Seed decompression failed or exceeded safety limits.".to_string())?;
        if buf.len() > per_file_limit {
            return Err(format!("File {clean_top} in seed exceeds its size limit."));
        }

        total_uncompressed = total_uncompressed.saturating_add(buf.len());
        if total_uncompressed > MAX_SEED_UNCOMPRESSED_BYTES {
            return Err(
                "This seed expands past the 64 MiB safety limit and was refused.".to_string(),
            );
        }

        if clean_top == "manifest.json" {
            manifest_raw = Some(buf);
        } else if clean_top == "world.bin" {
            world_bin = Some(buf);
        } else if clean_top == "portrait.webp" {
            if buf.len() >= 12 && &buf[0..4] == b"RIFF" && &buf[8..12] == b"WEBP" {
                portrait = Some((buf, "webp"));
            }
        } else if clean_top == "portrait.png" {
            if buf.len() >= 8 && &buf[0..8] == b"\x89PNG\r\n\x1a\n" {
                portrait = Some((buf, "png"));
            }
        } else if let Some(rel_raw) = clean_top.strip_prefix("genome/") {
            let norm = normalize_genome_path(rel_raw, false)
                .map_err(|e| format!("Unsafe path in seed ({rel_raw}): {e}"))?;
            if norm.split('/').any(is_ignored_worktree_name) {
                return Err(format!("Hidden or backup path in seed refused: {norm}"));
            }
            if let Some(first_seg) = norm.split('/').next() {
                let folded = unicode_fold_path(first_seg);
                if matches!(
                    folded.as_str(),
                    "core" | "game" | "frame" | "bridge" | "engine" | "mind" | "memory"
                ) && first_seg != folded
                {
                    return Err(format!(
                        "Case-colliding folder name in seed refused: {norm}"
                    ));
                }
            }
            if genome_files.contains_key(&norm) {
                return Err(format!("Duplicate path in seed: {norm}"));
            }
            genome_files.insert(norm, buf);
        }
    }

    if genome_files.is_empty() {
        return Err("This seed contains no game files.".to_string());
    }

    // Validate the whole archive BEFORE accepting it: refuse any file/folder prefix conflicts
    // or case-insensitive collisions (both within the seed and against baseline embedded paths).
    let embedded = embedded_initial_tree()?;
    validate_seed_paths_conflict_free(&genome_files, &embedded)?;

    let manifest: Option<SeedManifest> = match manifest_raw {
        Some(raw) => Some(
            serde_json::from_slice(&raw)
                .map_err(|_| "The seed manifest is damaged or unreadable.".to_string())?,
        ),
        None => None,
    };
    if let Some(ref m) = manifest
        && m.format_version != 1
    {
        return Err(format!(
            "Unsupported seed format version {}.",
            m.format_version
        ));
    }

    // Independently check for any foreign `core/` or `mind/` files against the built-in embedded tree.
    let mut core_changed_files = Vec::new();
    let mut mind_guide_files = Vec::new();
    for (path, bytes) in &genome_files {
        if path.starts_with("core/") && embedded.get(path) != Some(bytes) {
            core_changed_files.push(path.clone());
        } else if path.starts_with("mind/") && embedded.get(path) != Some(bytes) {
            mind_guide_files.push(path.clone());
        }
    }
    core_changed_files.sort();
    mind_guide_files.sort();

    let title = manifest
        .as_ref()
        .map(|m| m.title.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("Shared seed")
        .chars()
        .take(80)
        .collect::<String>();
    let note = manifest
        .as_ref()
        .map(|m| m.note.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("Grown from a shared seed.")
        .chars()
        .take(240)
        .collect::<String>();
    let app_version = manifest
        .as_ref()
        .map(|m| m.app_version.clone())
        .unwrap_or_default();

    let includes_player_memory = genome_files
        .keys()
        .any(|k| k == "memory" || k.starts_with("memory/"));
    let inspection = SeedInspection {
        title,
        note,
        app_version,
        file_count: genome_files.len(),
        total_bytes: total_uncompressed,
        includes_world: world_bin.is_some(),
        includes_player_memory,
        includes_core_changes: !core_changed_files.is_empty(),
        core_changed_files,
        includes_mind_guides: !mind_guide_files.is_empty(),
        mind_guide_files,
    };

    Ok(ParsedSeed {
        inspection,
        genome_files,
        world_bin,
        portrait,
    })
}

fn validate_seed_paths_conflict_free(
    seed_files: &BTreeMap<String, Vec<u8>>,
    embedded: &BTreeMap<String, Vec<u8>>,
) -> Result<(), String> {
    let mut all_paths: BTreeMap<String, String> = BTreeMap::new();
    for k in embedded.keys() {
        if k.starts_with("core/")
            || k.starts_with("bridge/")
            || k.starts_with("frame/")
            || k.starts_with("engine/")
            || k.starts_with("mind/")
            || k == "memory/player.md"
        {
            all_paths.insert(unicode_fold_path(k), k.clone());
        }
    }
    let mut seed_folded = BTreeSet::new();
    for k in seed_files.keys() {
        let folded = unicode_fold_path(k);
        if !seed_folded.insert(folded.clone()) {
            return Err(format!(
                "Paths differing only by letter case or Unicode form are not allowed in seeds: {k}"
            ));
        }
        if let Some(existing) = all_paths.get(&folded)
            && existing != k
        {
            return Err(format!(
                "Path {k} collides with {existing} when letter case or Unicode form is ignored."
            ));
        }
        all_paths.insert(folded, k.clone());
    }

    // Track every folder prefix using its Unicode-folded key AND original spelling so
    // `game/Rules/a.js` + `game/rules/b.js` are refused as colliding folder names, AND a
    // top-level file named `game`, `core`, `frame`, `bridge`, `engine`, `mind`, or `memory`
    // is refused cleanly before touching disk.
    let mut dir_prefixes: BTreeMap<String, String> = BTreeMap::new();
    for reserved_dir in [
        "core", "game", "frame", "bridge", "engine", "mind", "memory",
    ] {
        dir_prefixes.insert(reserved_dir.to_string(), reserved_dir.to_string());
    }
    for orig in all_paths.values() {
        let mut cursor = orig.as_str();
        while let Some((dir, _)) = cursor.rsplit_once('/') {
            let folded_dir = unicode_fold_path(dir);
            if let Some(prev_dir) = dir_prefixes.get(&folded_dir) {
                if prev_dir != dir {
                    return Err(format!(
                        "Folder names {dir} and {prev_dir} collide when letter case or Unicode form is ignored."
                    ));
                }
            } else {
                dir_prefixes.insert(folded_dir, dir.to_string());
            }
            cursor = dir;
        }
    }
    for (folded_path, orig) in &all_paths {
        if dir_prefixes.contains_key(folded_path) {
            return Err(format!(
                "Seed has both a file and a folder named \"{orig}\" and was refused."
            ));
        }
    }
    Ok(())
}

/// Grows an untrusted seed into a brand-new lineage tree (`parent: None`, `by: "seed"`),
/// leaving the player's own game, lives, and saves completely untouched.
/// Foreign `core/` changes are stripped unless `allow_core_code` is explicitly true,
/// foreign `mind/` guides are stripped unless `allow_mind_guides` is explicitly true,
/// stranger `memory/player.md` is NEVER used, and core code is NEVER compiled on import.
pub fn grow_seed_into_store(
    store: &mut Store,
    parsed: ParsedSeed,
    allow_core_code: bool,
) -> Result<GrowSeedResult, String> {
    grow_seed_into_store_with_options(store, parsed, allow_core_code, false)
}

pub fn grow_seed_into_store_with_options(
    store: &mut Store,
    parsed: ParsedSeed,
    allow_core_code: bool,
    allow_mind_guides: bool,
) -> Result<GrowSeedResult, String> {
    let embedded = embedded_initial_tree()?;
    validate_seed_paths_conflict_free(&parsed.genome_files, &embedded)?;

    // Start from the safe embedded core & baseline files, then overlay the seed's game files.
    // Never carry over the current player's personal files or saves into the new seed tree,
    // and NEVER use a stranger's `memory/player.md`.
    let mut merged_bytes: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for (rel, bytes) in embedded {
        if rel.starts_with("core/")
            || rel.starts_with("bridge/")
            || rel.starts_with("frame/")
            || rel.starts_with("engine/")
            || rel.starts_with("mind/")
            || rel == "memory/player.md"
        {
            merged_bytes.insert(rel, bytes);
        }
    }

    let has_foreign_core = parsed.inspection.includes_core_changes;
    let has_foreign_mind = parsed.inspection.includes_mind_guides;
    for (rel, bytes) in parsed.genome_files {
        if rel == "memory" || rel.starts_with("memory/") {
            // Everything under memory/ from a stranger's seed is always left out.
            continue;
        }
        if rel.starts_with("core/") && !allow_core_code {
            continue;
        }
        if rel.starts_with("mind/") && !allow_mind_guides {
            continue;
        }
        merged_bytes.insert(rel, bytes);
    }

    let mut tree = BTreeMap::new();
    for (rel, bytes) in merged_bytes {
        let norm = normalize_genome_path(&rel, false).map_err(|e| e.to_string())?;
        let sha = store.put_object(&bytes).map_err(|e| plain_disk_error(&e))?;
        tree.insert(norm, sha);
    }

    // Finding 3: Write files into `genome/` BEFORE recording the version in `lives.jsonl`.
    // Preserve any unrecorded player hand edits first, suppress the watcher, and if ANY step
    // fails, restore the previous version's files before returning so the watcher never sees
    // half-written seed files. Never expose local filesystem paths in player-facing errors.
    let prev_life_id = store.current_life_id().to_string();
    store.suppress_watch_for_ms(5000);
    if !prev_life_id.is_empty() {
        let _ = store.preserve_unrecorded_genome_edits();
    }

    let genome_dir = store.genome_dir();
    store.write_switching_marker(&prev_life_id, false);
    if let Err(e) = store.materialize_tree_to_dir(&tree, &genome_dir) {
        let _ = store.materialize_life(&prev_life_id);
        store.clear_switching_marker();
        store.suppress_watch_for_ms(5000);
        return Err(plain_disk_error(&e));
    }

    let core_modified = crate::core_rebuild::tree_differs_from_builtin_core(&tree);
    let new_life_id = format!("life-{}", random_hex(6));
    let life = Life {
        id: new_life_id.clone(),
        parent: None, // New independent tree! Never overwrites or branches over the player's game.
        wish: String::new(),
        title: parsed.inspection.title.clone(),
        note: parsed.inspection.note.clone(),
        by: "seed".to_string(),
        at: now_iso8601(),
        tree: tree.clone(),
        fate: Fate::Born,
        litter: None,
        core_modified,
        custom_core_id: None,
    };

    if let Err(e) = store.append_life(life.clone()) {
        let _ = store.materialize_life(&prev_life_id);
        store.clear_switching_marker();
        store.suppress_watch_for_ms(5000);
        return Err(plain_disk_error(&e));
    }

    if let Some(world_bytes) = parsed.world_bin
        && let Err(e) = store.save_world_state(&new_life_id, &world_bytes)
    {
        let _ = store.materialize_life(&prev_life_id);
        store.clear_switching_marker();
        store.suppress_watch_for_ms(5000);
        return Err(plain_disk_error(&e));
    }
    if let Some((portrait_bytes, ext)) = parsed.portrait {
        let _ = store.save_portrait(&new_life_id, &portrait_bytes, ext);
    }

    store.clear_pending_watchdog();
    if let Err(e) = store.set_current_life(&new_life_id, false) {
        let _ = store.materialize_life(&prev_life_id);
        store.clear_switching_marker();
        store.suppress_watch_for_ms(5000);
        return Err(plain_disk_error(&e));
    }
    store.clear_switching_marker();
    store.suppress_watch_for_ms(2000);

    // Never compile or execute foreign core code on import; ensure built-in core runs if
    // the player was previously running a rebuilt core for a different tree.
    let restart_core = sync_core_for_life(store.root(), &life).unwrap_or(false);

    Ok(GrowSeedResult {
        life: new_life_id,
        title: parsed.inspection.title,
        includes_world: parsed.inspection.includes_world,
        core_code_included: has_foreign_core && allow_core_code,
        core_code_stripped: has_foreign_core && !allow_core_code,
        mind_guides_included: has_foreign_mind && allow_mind_guides,
        mind_guides_stripped: has_foreign_mind && !allow_mind_guides,
        restart_core,
    })
}

#[cfg(test)]
mod tests {
    use super::slugify_filename;

    #[test]
    fn a_seed_gets_a_file_name_every_system_takes() {
        for (title, name) in [
            ("Amber Reef!", "amber-reef"),
            ("Nul", "nul-seed"),
            ("COM1", "com1-seed"),
            ("Comb", "comb"),
            ("Конь", "evolutio-seed"),
        ] {
            assert_eq!(slugify_filename(title), name);
        }
    }
}
