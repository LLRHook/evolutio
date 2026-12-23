pub mod io;
mod saves;
mod types;

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::embed::embedded_initial_tree;
use crate::paths::normalize_genome_path;
use crate::security::random_hex;

pub use self::io::{
    atomic_write, changed_prefixes, is_disk_full_error, now_epoch_ms, now_iso8601,
    plain_disk_error, sha256_hex, touches_frame_or_bridge,
};
pub use self::types::{
    CURRENT_STORE_FORMAT_VERSION, Fate, HeldBirth, HeldCandidate, HeldWish, Life, LifeSummary,
    Limits, MindConfig, MindKind, MindsFile, PendingWatchdog, SaveLoadError, SaveWhich, StoreMeta,
    WorldMoment,
};

/// Parses a `MAJOR.MINOR.PATCH` semver string (ignoring any `-prerelease`/`+build` suffix).
pub fn parse_semver_tuple(v: &str) -> Option<(u64, u64, u64)> {
    let core = v.trim().split(['-', '+']).next()?.trim();
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch))
}

/// Refuses to open a data folder created or updated by a newer version of Evolutio BEFORE
/// touching or modifying a single file on disk.
pub fn check_data_dir_compatibility(root: &Path) -> Result<(), String> {
    let meta_path = root.join("store.json");
    if !meta_path.exists() {
        return Ok(());
    }
    let raw = fs::read(&meta_path).map_err(|_| {
        "Could not read Evolutio's data version file. Nothing was changed.".to_string()
    })?;
    let meta: StoreMeta = serde_json::from_slice(&raw).map_err(|_| {
        "This world folder's version information could not be understood by this version of Evolutio. Nothing was changed. Please open it with a newer version of Evolutio."
            .to_string()
    })?;

    let newer_label = if meta.app_version.trim().is_empty() {
        format!("format {}", meta.format_version)
    } else {
        format!("Evolutio {}", meta.app_version.trim())
    };

    if meta.format_version > CURRENT_STORE_FORMAT_VERSION {
        return Err(format!(
            "This world folder was written by a newer version ({newer_label}). Nothing was changed. Please install {newer_label} or newer to open it."
        ));
    }

    // Allow a compatible custom core launched as EVOLUTIO_CORE_CHILD=1 by a matching-format launcher,
    // while refusing direct downgrade launches of an older binary against newer data.
    let is_launched_child = std::env::var_os("EVOLUTIO_CORE_CHILD").is_some();
    if !is_launched_child
        && let (Some(disk_v), Some(bin_v)) = (
            parse_semver_tuple(&meta.app_version),
            parse_semver_tuple(env!("CARGO_PKG_VERSION")),
        )
        && disk_v > bin_v
    {
        return Err(format!(
            "This world folder was written by a newer version ({newer_label}). Nothing was changed. Please install {newer_label} or newer to open it."
        ));
    }
    Ok(())
}

pub const DEFAULT_MOMENTS_MAX_BYTES: u64 = 128 * 1024 * 1024;

pub struct Store {
    root: PathBuf,
    lives: Vec<Life>,
    lives_by_id: HashMap<String, usize>,
    current: String,
    suppress_watch_until_ms: AtomicU64,
    moments_max_bytes: u64,
    _lock_file: Option<File>,
}

impl Store {
    pub fn default_data_dir() -> PathBuf {
        dirs::data_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Evolutio")
    }

    pub fn open(root: PathBuf) -> Result<Self, String> {
        // Check version compatibility BEFORE touching, creating, or locking anything on disk
        // so an older program opening newer data leaves every byte untouched.
        check_data_dir_compatibility(&root)?;

        let already_initialized = root.join("lives.jsonl").is_file();

        if !already_initialized {
            for sub in [
                "genome",
                "objects",
                "saves",
                "nursery",
                "portraits",
                "log",
                "cores",
            ] {
                fs::create_dir_all(root.join(sub))
                    .map_err(|e| format!("failed to create data dir {sub}: {e}"))?;
            }
        } else {
            // Best-effort directory check so startup still succeeds on a full disk.
            for sub in [
                "genome",
                "objects",
                "saves",
                "nursery",
                "portraits",
                "log",
                "cores",
            ] {
                if !root.join(sub).exists() {
                    let _ = fs::create_dir_all(root.join(sub));
                }
            }
        }

        // Acquire exclusive folder lock (B9) without failing on a full disk if lock file exists.
        let lock_file = acquire_folder_lock(&root)?;

        // Clean leftover nursery directories from any prior crash (best-effort).
        clean_leftover_nursery(&root.join("nursery"));

        let moments_max_bytes = std::env::var("EVOLUTIO_MOMENTS_MAX_BYTES")
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .filter(|&n| n >= 1024)
            .unwrap_or(DEFAULT_MOMENTS_MAX_BYTES);

        let mut store = Self {
            root,
            lives: Vec::new(),
            lives_by_id: HashMap::new(),
            current: String::new(),
            suppress_watch_until_ms: AtomicU64::new(0),
            moments_max_bytes,
            _lock_file: lock_file,
        };

        store.repair_and_load_lives()?;

        if store.lives.is_empty() {
            let initial = embedded_initial_tree()?;
            let mut tree = BTreeMap::new();
            for (rel, bytes) in initial {
                let norm = normalize_genome_path(&rel, false)
                    .map_err(|e| format!("embedded path {rel} invalid: {e}"))?;
                let sha = store.put_object(&bytes)?;
                tree.insert(norm, sha);
            }
            let first_life = Life {
                id: format!("life-{}", random_hex(6)),
                parent: None,
                wish: String::new(),
                title: "First light".to_string(),
                note: "The first cell, waiting in clear water.".to_string(),
                by: "first".to_string(),
                at: now_iso8601(),
                tree,
                fate: Fate::Born,
                litter: None,
                core_modified: false,
                custom_core_id: None,
            };
            let first_id = first_life.id.clone();
            store.append_life(first_life)?;
            store.set_current_life(&first_id, true)?;
            let _ = store.save_limits(&Limits::default());
            let _ = store.save_minds(&MindsFile::default());
            store.record_store_meta_best_effort();
        } else {
            // Starting an existing store requires NO disk write to succeed (B8 full-disk rule).
            let cur_path = store.root.join("current");
            let loaded_cur = fs::read_to_string(&cur_path)
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|id| store.lives_by_id.contains_key(id));

            let chosen = match loaded_cur {
                Some(id) => id,
                None => {
                    let fallback = store
                        .lives
                        .iter()
                        .rev()
                        .find(|l| l.fate == Fate::Born)
                        .or_else(|| store.lives.last())
                        .map(|l| l.id.clone())
                        .ok_or_else(|| "no valid life found in store".to_string())?;
                    // Best-effort repair of missing/corrupt `current` file.
                    let _ = atomic_write(&cur_path, fallback.as_bytes());
                    fallback
                }
            };
            store.current = chosen.clone();

            // Finding 19: If a previous process was killed mid-switch (e.g. SIGKILL while
            // updating `genome/`), finish or restore the switch cleanly before the watcher starts.
            if let Some(pending) = store.load_switching_marker() {
                let target_life = if pending.commit_target
                    && store.lives_by_id.contains_key(&pending.target_life)
                {
                    pending.target_life
                } else {
                    store.current.clone()
                };
                if store.materialize_life(&target_life).is_ok() {
                    if target_life != store.current {
                        let _ = atomic_write(&cur_path, target_life.as_bytes());
                        store.current = target_life;
                    }
                    store.clear_switching_marker();
                }
            } else {
                let genome_empty = fs::read_dir(store.genome_dir())
                    .map(|mut d| d.next().is_none())
                    .unwrap_or(true);
                if genome_empty {
                    let _ = store.materialize_life(&chosen);
                }
            }
            store.record_store_meta_best_effort();
        }

        Ok(store)
    }

    fn record_store_meta_best_effort(&self) {
        let meta_path = self.root.join("store.json");
        let cur_ver = env!("CARGO_PKG_VERSION");
        if let Ok(raw) = fs::read(&meta_path)
            && let Ok(existing) = serde_json::from_slice::<StoreMeta>(&raw)
        {
            let same_fmt = existing.format_version >= CURRENT_STORE_FORMAT_VERSION;
            let existing_newer_or_equal = match (
                parse_semver_tuple(&existing.app_version),
                parse_semver_tuple(cur_ver),
            ) {
                (Some(e), Some(c)) => e >= c,
                _ => existing.app_version == cur_ver,
            };
            if same_fmt && existing_newer_or_equal {
                return;
            }
        }
        let meta = StoreMeta {
            format_version: CURRENT_STORE_FORMAT_VERSION,
            app_version: cur_ver.to_string(),
        };
        if let Ok(bytes) = serde_json::to_vec_pretty(&meta) {
            let _ = atomic_write(&meta_path, &bytes);
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn set_moments_max_bytes(&mut self, max_bytes: u64) {
        self.moments_max_bytes = max_bytes.max(1024);
    }

    pub fn moments_max_bytes(&self) -> u64 {
        self.moments_max_bytes
    }

    pub fn genome_dir(&self) -> PathBuf {
        self.root.join("genome")
    }

    pub fn nursery_dir(&self) -> PathBuf {
        self.root.join("nursery")
    }

    pub fn current_life_id(&self) -> &str {
        &self.current
    }

    pub fn current_life(&self) -> &Life {
        let idx = self.lives_by_id[&self.current];
        &self.lives[idx]
    }

    pub fn get_life(&self, id: &str) -> Option<&Life> {
        self.lives_by_id.get(id).map(|&idx| &self.lives[idx])
    }

    pub fn has_life(&self, id: &str) -> bool {
        self.lives_by_id.contains_key(id)
    }

    pub fn all_lives(&self) -> &[Life] {
        &self.lives
    }

    pub fn list_summaries(&self) -> Vec<LifeSummary> {
        self.lives.iter().map(LifeSummary::from).collect()
    }

    pub fn is_watch_suppressed(&self) -> bool {
        now_epoch_ms() < self.suppress_watch_until_ms.load(Ordering::Relaxed)
    }

    pub fn suppress_watch_until_ms(&self) -> u64 {
        self.suppress_watch_until_ms.load(Ordering::Relaxed)
    }

    pub fn suppress_watch_for_ms(&self, ms: u64) {
        let until = now_epoch_ms().saturating_add(ms);
        self.suppress_watch_until_ms.store(until, Ordering::Relaxed);
    }

    /// Loads every valid line from `lives.jsonl`, skipping any damaged middle or trailing lines
    /// without dropping subsequent valid history. Saves a backup before repairing (best-effort on full disk).
    fn repair_and_load_lives(&mut self) -> Result<(), String> {
        let path = self.root.join("lives.jsonl");
        if !path.exists() {
            return Ok(());
        }
        let raw = fs::read(&path).map_err(|e| format!("failed reading lives.jsonl: {e}"))?;
        let mut valid_lines: Vec<Vec<u8>> = Vec::new();
        let mut damaged_count = 0usize;

        for slice in raw.split(|&b| b == b'\n') {
            let trimmed = io::trim_ascii_whitespace(slice);
            if trimmed.is_empty() {
                continue;
            }
            match serde_json::from_slice::<Life>(trimmed) {
                Ok(life) => {
                    if !self.lives_by_id.contains_key(&life.id) {
                        let idx = self.lives.len();
                        self.lives_by_id.insert(life.id.clone(), idx);
                        self.lives.push(life);
                        valid_lines.push(trimmed.to_vec());
                    }
                }
                Err(e) => {
                    damaged_count += 1;
                    tracing::warn!("Skipping damaged line in lives.jsonl: {e}");
                }
            }
        }

        if damaged_count > 0 {
            let backup_path = self
                .root
                .join(format!("lives.jsonl.bak.{}", now_epoch_ms()));
            // Keep a copy before repair (best-effort so full disk never blocks startup).
            let _ = fs::copy(&path, &backup_path);
            let mut clean = Vec::new();
            for line in valid_lines {
                clean.extend_from_slice(&line);
                clean.push(b'\n');
            }
            let _ = atomic_write(&path, &clean);
        }

        Ok(())
    }

    pub fn put_object(&self, data: &[u8]) -> Result<String, String> {
        let sha = sha256_hex(data);
        let obj_path = self.root.join("objects").join(&sha);
        if !obj_path.exists() {
            atomic_write(&obj_path, data)?;
        }
        Ok(sha)
    }

    pub fn get_object(&self, sha: &str) -> Result<Vec<u8>, String> {
        if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("invalid object digest".to_string());
        }
        let obj_path = self.root.join("objects").join(sha);
        fs::read(&obj_path).map_err(|e| format!("missing object {sha}: {e}"))
    }

    pub fn read_life_file(&self, life_id: &str, rel_path: &str) -> Result<Option<Vec<u8>>, String> {
        let norm = normalize_genome_path(rel_path, false).map_err(|e| e.to_string())?;
        let Some(life) = self.get_life(life_id) else {
            return Ok(None);
        };
        let Some(sha) = life.tree.get(&norm) else {
            return Ok(None);
        };
        Ok(Some(self.get_object(sha)?))
    }

    /// Appends a life to `lives.jsonl`. If write or sync fails (e.g. disk full), truncates
    /// back to the previous file length so no torn line is ever left behind.
    pub fn append_life(&mut self, life: Life) -> Result<Life, String> {
        let mut line =
            serde_json::to_string(&life).map_err(|e| format!("serialize life failed: {e}"))?;
        line.push('\n');

        let path = self.root.join("lives.jsonl");
        let mut file = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(&path)
            .map_err(|e| format!("open lives.jsonl failed: {e}"))?;
        let orig_len = file
            .metadata()
            .map_err(|e| format!("stat lives.jsonl failed: {e}"))?
            .len();

        let write_res = file
            .write_all(line.as_bytes())
            .and_then(|()| file.sync_all());
        if let Err(e) = write_res {
            let _ = file.set_len(orig_len);
            return Err(format!("append lives.jsonl failed: {e}"));
        }

        let idx = self.lives.len();
        self.lives_by_id.insert(life.id.clone(), idx);
        self.lives.push(life.clone());
        Ok(life)
    }

    /// Preserves any unrecorded files in `genome/` as a `Fate::Kept` life before `genome/` is overwritten.
    pub fn preserve_unrecorded_genome_edits(&mut self) -> Result<Option<String>, String> {
        let genome_dir = self.genome_dir();
        if !genome_dir.is_dir() {
            return Ok(None);
        }
        let Ok((mut live_tree, unread)) = self.snapshot_hand_edits() else {
            return Ok(None);
        };
        // One file that cannot be read must not cost the edits beside it: keep it as it was.
        for rel in unread {
            if let Some(sha) = self.current_life().tree.get(&rel) {
                live_tree.insert(rel, sha.clone());
            }
        }
        if live_tree.is_empty() {
            return Ok(None);
        }
        if self.current_life().tree == live_tree {
            return Ok(None);
        }
        // If this exact tree is already recorded in any life, no duplicate needed.
        if self.lives.iter().any(|l| l.tree == live_tree) {
            return Ok(None);
        }
        let parent_id = self.current.clone();
        let (parent_core_mod, parent_custom_core, parent_tree) = {
            let cur = self.current_life();
            (
                cur.core_modified,
                cur.custom_core_id.clone(),
                cur.tree.clone(),
            )
        };
        let core_changed = changed_prefixes(&parent_tree, &live_tree)
            .iter()
            .any(|p| p.starts_with("core/"));
        let kept_core_mod = (parent_core_mod || core_changed)
            && crate::core_rebuild::tree_differs_from_builtin_core(&live_tree);
        let kept_id = format!("life-{}", random_hex(6));
        let kept = Life {
            id: kept_id.clone(),
            parent: Some(parent_id),
            wish: String::new(),
            title: "Kept hand edit".to_string(),
            note: "Preserved automatically before updating the working folder.".to_string(),
            by: "hand".to_string(),
            at: now_iso8601(),
            tree: live_tree,
            fate: Fate::Kept,
            litter: None,
            core_modified: kept_core_mod,
            custom_core_id: parent_custom_core,
        };
        self.append_life(kept)?;
        Ok(Some(kept_id))
    }

    pub fn has_unrecorded_genome_changes(&self) -> bool {
        let genome_dir = self.genome_dir();
        if !genome_dir.is_dir() {
            return false;
        }
        // While a file cannot be read (an editor may hold it) there is nothing to try yet.
        let Ok((live_tree, unread)) = self.snapshot_hand_edits() else {
            return false;
        };
        unread.is_empty() && !live_tree.is_empty() && live_tree != self.current_life().tree
    }

    pub fn write_switching_marker(&self, target_life: &str, commit_target: bool) {
        let marker = SwitchingMarker {
            target_life: target_life.to_string(),
            commit_target,
        };
        if let Ok(bytes) = serde_json::to_vec(&marker) {
            let _ = atomic_write(&self.root.join("switching.json"), &bytes);
        }
    }

    fn load_switching_marker(&self) -> Option<SwitchingMarker> {
        let raw = fs::read(self.root.join("switching.json")).ok()?;
        serde_json::from_slice(&raw).ok()
    }

    pub fn clear_switching_marker(&self) {
        let _ = fs::remove_file(self.root.join("switching.json"));
    }

    /// Switches `current` to `life_id`.
    /// Files are materialized FIRST (after preserving any unrecorded hand edits as `Fate::Kept`)
    /// and `current` is written LAST so a failed write never moves `current`.
    /// A `switching.json` marker ensures SIGKILL mid-switch is finished cleanly at next start.
    pub fn set_current_life(&mut self, life_id: &str, materialize: bool) -> Result<(), String> {
        if !self.lives_by_id.contains_key(life_id) {
            return Err(format!("unknown life: {life_id}"));
        }
        if materialize {
            if !self.current.is_empty() {
                let _ = self.preserve_unrecorded_genome_edits();
            }
            self.write_switching_marker(life_id, true);
            if let Err(e) = self.materialize_life(life_id) {
                if !self.current.is_empty() {
                    let cur = self.current.clone();
                    let _ = self.materialize_life(&cur);
                }
                self.clear_switching_marker();
                return Err(e);
            }
        }
        if let Err(e) = atomic_write(&self.root.join("current"), life_id.as_bytes()) {
            // D5: If writing `current` fails, restore the previous version's files and remove
            // the switching marker so the failed switch can never take effect at the next start.
            if materialize {
                if !self.current.is_empty() {
                    let cur = self.current.clone();
                    let _ = self.materialize_life(&cur);
                }
                self.clear_switching_marker();
            }
            return Err(e);
        }
        self.current = life_id.to_string();
        if materialize {
            self.clear_switching_marker();
        }
        Ok(())
    }

    pub fn materialize_life(&self, life_id: &str) -> Result<(), String> {
        let Some(life) = self.get_life(life_id) else {
            return Err(format!("unknown life: {life_id}"));
        };
        self.suppress_watch_for_ms(1200);
        let genome_dir = self.genome_dir();
        let res = self.materialize_tree_to_dir(&life.tree, &genome_dir);
        self.suppress_watch_for_ms(1200);
        res
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct SwitchingMarker {
    target_life: String,
    commit_target: bool,
}

fn acquire_folder_lock(root: &Path) -> Result<Option<File>, String> {
    let lock_path = root.join(".lock");
    let file_res = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)
        .or_else(|_| OpenOptions::new().read(true).open(&lock_path));

    let Ok(file) = file_res else {
        // On a completely full disk where `.lock` did not exist yet, allow read-only startup.
        return Ok(None);
    };

    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => {
            Err("Evolutio is already open for this data folder.".to_string())
        }
        Err(TryLockError::Error(e)) => Err(format!("could not lock data folder: {e}")),
    }
}

fn clean_leftover_nursery(nursery_dir: &Path) {
    let Ok(rd) = fs::read_dir(nursery_dir) else {
        return;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_dir() {
            let _ = fs::remove_dir_all(p);
        } else {
            let _ = fs::remove_file(p);
        }
    }
}
