use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read};

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use serde::{Deserialize, Serialize};
use tar::EntryType;

use crate::core_rebuild::sync_core_for_life;
use crate::embed::embedded_initial_tree;
use crate::paths::{is_ignored_worktree_name, normalize_genome_path};
use crate::security::random_hex;
use crate::store::{Fate, Life, Store, now_iso8601};

pub const MAX_SEED_COMPRESSED_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_SEED_UNCOMPRESSED_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_SEED_ENTRIES: usize = 2_000;
pub const MAX_GENOME_FILE_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_WORLD_BIN_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_MANIFEST_BYTES: usize = 256 * 1024;
pub const MAX_PORTRAIT_BYTES: usize = 512 * 1024;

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
    pub restart_core: bool,
}

pub fn current_export_info(store: &Store) -> SeedExportInfo {
    let life = store.current_life();
    let has_world_save = store
        .load_world_state(&life.id)
        .ok()
        .flatten()
        .is_some_and(|b| !b.is_empty());
    let has_player_memory = life
        .tree
        .get("memory/player.md")
        .and_then(|sha| store.get_object(sha).ok())
        .is_some_and(|b| !String::from_utf8_lossy(&b).trim().is_empty());
    let embedded = embedded_initial_tree().unwrap_or_default();
    let core_changed_files = diff_changed_core_files(store, &life.tree, &embedded);
    SeedExportInfo {
        life: life.id.clone(),
        title: life.title.clone(),
        note: life.note.clone(),
        has_world_save,
        has_player_memory,
        core_changed_files,
    }
}

fn diff_changed_core_files(
    store: &Store,
    tree: &BTreeMap<String, String>,
    embedded: &BTreeMap<String, Vec<u8>>,
) -> Vec<String> {
    let mut changed = Vec::new();
    for (path, sha) in tree {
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
    let core_changed_files = diff_changed_core_files(store, &life.tree, &embedded);
    let core_changed_set: BTreeSet<&str> = core_changed_files.iter().map(String::as_str).collect();

    let world_bytes = if opts.include_world {
        store
            .load_world_state(&life.id)
            .map_err(|e| e.to_string())?
            .filter(|b| !b.is_empty() && b.len() <= MAX_WORLD_BIN_BYTES)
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
    if trimmed.is_empty() {
        "evolutio-seed".to_string()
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
            genome_files.insert(norm, buf);
        }
    }

    if genome_files.is_empty() {
        return Err("This seed contains no game files.".to_string());
    }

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

    // Independently check for any foreign `core/` files against the built-in embedded tree.
    let embedded = embedded_initial_tree()?;
    let mut core_changed_files = Vec::new();
    for (path, bytes) in &genome_files {
        if path.starts_with("core/") && embedded.get(path) != Some(bytes) {
            core_changed_files.push(path.clone());
        }
    }
    core_changed_files.sort();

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

    let includes_player_memory = genome_files.contains_key("memory/player.md");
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
    };

    Ok(ParsedSeed {
        inspection,
        genome_files,
        world_bin,
        portrait,
    })
}

/// Grows an untrusted seed into a brand-new lineage tree (`parent: None`, `by: "seed"`),
/// leaving the player's own game, lives, and saves completely untouched.
/// Foreign `core/` changes are stripped unless `allow_core_code` is explicitly true, and
/// core code is NEVER compiled or executed automatically on import.
pub fn grow_seed_into_store(
    store: &mut Store,
    parsed: ParsedSeed,
    allow_core_code: bool,
) -> Result<GrowSeedResult, String> {
    let embedded = embedded_initial_tree()?;

    // Start from the safe embedded core & baseline files, then overlay the seed's game files.
    // Never carry over the current player's personal files or saves into the new seed tree.
    let mut merged_bytes: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for (rel, bytes) in embedded {
        // Keep core/, bridge/, frame/, engine/, mind/, and blank default memory/player.md
        // as safe defaults if the seed omitted unchanged files.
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
    for (rel, bytes) in parsed.genome_files {
        if rel.starts_with("core/") && !allow_core_code {
            continue;
        }
        merged_bytes.insert(rel, bytes);
    }

    let mut tree = BTreeMap::new();
    for (rel, bytes) in merged_bytes {
        let norm = normalize_genome_path(&rel, false).map_err(|e| e.to_string())?;
        let sha = store.put_object(&bytes)?;
        tree.insert(norm, sha);
    }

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
        core_modified: false,
        custom_core_id: None,
    };

    store.append_life(life.clone())?;

    if let Some(world_bytes) = parsed.world_bin {
        store.save_world_state(&new_life_id, &world_bytes)?;
    }
    if let Some((portrait_bytes, ext)) = parsed.portrait {
        let _ = store.save_portrait(&new_life_id, &portrait_bytes, ext);
    }

    store.clear_pending_watchdog();
    store.set_current_life(&new_life_id, true)?;

    // Never compile or execute foreign core code on import; ensure built-in core runs if
    // the player was previously running a rebuilt core for a different tree.
    let restart_core = sync_core_for_life(store.root(), &life).unwrap_or(false);

    Ok(GrowSeedResult {
        life: new_life_id,
        title: parsed.inspection.title,
        includes_world: parsed.inspection.includes_world,
        core_code_included: has_foreign_core && allow_core_code,
        core_code_stripped: has_foreign_core && !allow_core_code,
        restart_core,
    })
}
