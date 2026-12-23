use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::paths::{normalize_genome_path, resolve_under_root_no_symlinks};
use crate::security::random_hex;

use super::io::{self, atomic_write, now_epoch_ms, now_iso8601, sha256_hex};
use super::{
    HeldBirth, HeldWish, Limits, MindsFile, PendingWatchdog, SaveLoadError, SaveWhich, Store,
    WorldMoment,
};

const CHECKPOINT_MIN_SPACING_MS: u64 = 10 * 60 * 1000; // 10 minutes
const BUCKET_TEN_MIN_MS: u64 = 10 * 60 * 1000;
const BUCKET_HOUR_MS: u64 = 60 * 60 * 1000;
const BUCKET_DAY_MS: u64 = 24 * 60 * 60 * 1000;
const BUCKET_WEEK_MS: u64 = 7 * 24 * 60 * 60 * 1000;
const MAX_MOMENTS_COUNT: usize = 64;

impl Store {
    pub fn materialize_tree_to_dir(
        &self,
        tree: &BTreeMap<String, String>,
        target_dir: &Path,
    ) -> Result<(), String> {
        fs::create_dir_all(target_dir).map_err(|e| format!("create dir failed: {e}"))?;

        for (rel, sha) in tree {
            let dest = resolve_under_root_no_symlinks(target_dir, rel)
                .map_err(|e| format!("path error for {rel}: {e}"))?;
            // The version shown until now may have a file where this one has a folder, or the reverse.
            if dest.is_dir() {
                fs::remove_dir_all(&dest).map_err(|e| format!("replace folder: {e}"))?;
            }
            for above in dest.ancestors().skip(1) {
                if above == target_dir {
                    break;
                }
                if above.is_file() {
                    fs::remove_file(above).map_err(|e| format!("replace file: {e}"))?;
                }
            }
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("create parent dir: {e}"))?;
            }
            let bytes = self.get_object(sha)?;
            let unchanged = fs::read(&dest).map(|cur| cur == bytes).unwrap_or(false);
            if !unchanged {
                atomic_write(&dest, &bytes)?;
            }
        }

        let mut existing = Vec::new();
        io::collect_files_recursive(target_dir, target_dir, &mut existing, true)?;
        for rel in existing {
            // A file that cannot be read was never recorded, so it is not deleted either.
            if !tree.contains_key(&rel)
                && let Ok(full) = resolve_under_root_no_symlinks(target_dir, &rel)
                && fs::File::open(&full).is_ok()
            {
                let _ = fs::remove_file(full);
            }
        }
        io::prune_empty_dirs(target_dir, true);
        Ok(())
    }

    pub fn create_candidate_from_current(&self, candidate_id: &str) -> Result<PathBuf, String> {
        let norm_id = normalize_genome_path(candidate_id, false).map_err(|e| e.to_string())?;
        let dir = self.nursery_dir().join(norm_id);
        if dir.exists() {
            let _ = fs::remove_dir_all(&dir);
        }
        let cur = self.current_life().clone();
        self.materialize_tree_to_dir(&cur.tree, &dir)?;
        // If this version never changed core/, refresh core/ from the installed release's embedded
        // tree so an upgrade to a newer Evolutio never makes a future wish edit an old core.
        if !cur.core_modified
            && cur.custom_core_id.is_none()
            && let Ok(embedded) = crate::embed::embedded_initial_tree()
        {
            let _ = fs::remove_dir_all(dir.join("core"));
            for (rel, bytes) in embedded {
                if rel.starts_with("core/")
                    && let Ok(dest) = resolve_under_root_no_symlinks(&dir, &rel)
                {
                    if let Some(p) = dest.parent() {
                        let _ = fs::create_dir_all(p);
                    }
                    let _ = atomic_write(&dest, &bytes);
                }
            }
        }
        Ok(dir)
    }

    pub fn remove_candidate(&self, candidate_id: &str) {
        if let Ok(norm_id) = normalize_genome_path(candidate_id, false) {
            let dir = self.nursery_dir().join(norm_id);
            let _ = fs::remove_dir_all(dir);
        }
    }

    pub fn candidate_dir(&self, candidate_id: &str) -> Result<PathBuf, String> {
        let norm_id = normalize_genome_path(candidate_id, false).map_err(|e| e.to_string())?;
        if norm_id.contains('/') {
            return Err("invalid candidate id".to_string());
        }
        Ok(self.nursery_dir().join(norm_id))
    }

    pub fn read_candidate_file(
        &self,
        candidate_id: &str,
        rel_path: &str,
    ) -> Result<Option<Vec<u8>>, String> {
        let dir = self.candidate_dir(candidate_id)?;
        if !dir.is_dir() {
            return Ok(None);
        }
        let norm = normalize_genome_path(rel_path, false).map_err(|e| e.to_string())?;
        let full = resolve_under_root_no_symlinks(&dir, &norm).map_err(|e| e.to_string())?;
        match fs::read(&full) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("read candidate file failed: {e}")),
        }
    }

    /// Lists sorted `.js` filenames directly inside `game/rules/` for the current life,
    /// a named life, or a nursery candidate.
    pub fn list_rule_files(&self, at: Option<&str>) -> Result<Vec<String>, String> {
        let collect_from_tree = |tree: &BTreeMap<String, String>| -> Vec<String> {
            let mut out = Vec::new();
            for key in tree.keys() {
                if let Some(name) = key.strip_prefix("game/rules/")
                    && !name.contains('/')
                    && name.ends_with(".js")
                    && !crate::paths::is_ignored_worktree_name(name)
                {
                    out.push(name.to_string());
                }
            }
            out.sort();
            out
        };

        let Some(raw_id) = at.filter(|s| !s.is_empty()) else {
            return Ok(collect_from_tree(&self.current_life().tree));
        };

        let norm_id = normalize_genome_path(raw_id, false).map_err(|e| e.to_string())?;
        if norm_id.contains('/') {
            return Err("invalid identifier".to_string());
        }
        if let Some(life) = self.get_life(&norm_id) {
            return Ok(collect_from_tree(&life.tree));
        }

        let dir = self.candidate_dir(&norm_id)?;
        if !dir.is_dir() {
            return Ok(Vec::new());
        }
        let rules_dir =
            resolve_under_root_no_symlinks(&dir, "game/rules").map_err(|e| e.to_string())?;
        let Ok(rd) = fs::read_dir(&rules_dir) else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for entry in rd.flatten() {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if crate::paths::is_ignored_worktree_name(&name_str) || !name_str.ends_with(".js") {
                continue;
            }
            if let Ok(meta) = fs::symlink_metadata(entry.path())
                && meta.is_file()
            {
                out.push(name_str.to_string());
            }
        }
        out.sort();
        Ok(out)
    }

    pub fn snapshot_dir_to_tree(&self, dir: &Path) -> Result<BTreeMap<String, String>, String> {
        let (tree, unread) = self.snapshot(dir, false)?;
        match unread.first() {
            Some(rel) => Err(format!("read {rel} failed")),
            None => Ok(tree),
        }
    }

    /// What the player has in `genome/` right now. Links and names Evolutio cannot store are left
    /// out. The second part lists files that could not be read; they are not in the first.
    pub fn snapshot_hand_edits(&self) -> Result<(BTreeMap<String, String>, Vec<String>), String> {
        self.snapshot(&self.genome_dir(), true)
    }

    fn snapshot(
        &self,
        dir: &Path,
        keep_going: bool,
    ) -> Result<(BTreeMap<String, String>, Vec<String>), String> {
        let mut unread = Vec::new();
        let mut files = Vec::new();
        io::collect_files_recursive(dir, dir, &mut files, keep_going)?;
        let mut tree = BTreeMap::new();
        for rel in files {
            let norm = match normalize_genome_path(&rel, false) {
                Ok(norm) => norm,
                // One name that other systems cannot store must not cost the edits beside it. The
                // file itself stays where it is.
                Err(e) if keep_going => {
                    tracing::warn!("Left {rel} out of this version: {e}");
                    continue;
                }
                Err(e) => return Err(e.to_string()),
            };
            let full = resolve_under_root_no_symlinks(dir, &norm).map_err(|e| e.to_string())?;
            let Ok(bytes) = fs::read(&full) else {
                tracing::warn!("Could not read {norm}");
                unread.push(norm);
                continue;
            };
            let sha = self.put_object(&bytes)?;
            tree.insert(norm, sha);
        }
        Ok((tree, unread))
    }

    /// Returns true if any world save exists anywhere in the store (used for `/api/status` `fresh`).
    pub fn has_any_world_save(&self) -> bool {
        let saves_dir = self.root.join("saves");
        for life in &self.lives {
            let d = saves_dir.join(&life.id);
            if d.join("latest.bin").exists() || d.join("previous.bin").exists() {
                return true;
            }
        }
        !self.list_world_moments().is_empty()
    }

    /// Saves world state strictly for a known life id, rotating any prior distinct `latest.bin`
    /// to `previous.bin` and recording spaced checkpoints under `saves/moments/`.
    pub fn save_world_state(&self, life_id: &str, bytes: &[u8]) -> Result<(), String> {
        self.save_world_state_at(life_id, bytes, now_epoch_ms())
    }

    pub fn save_world_state_at(
        &self,
        life_id: &str,
        bytes: &[u8],
        now_ms: u64,
    ) -> Result<(), String> {
        if !self.has_life(life_id) {
            return Err("unknown life id for save".to_string());
        }
        let dir = self.root.join("saves").join(life_id);
        fs::create_dir_all(&dir).map_err(|e| format!("create save dir: {e}"))?;
        let latest = dir.join("latest.bin");
        let previous = dir.join("previous.bin");
        if latest.is_file()
            && let Ok(old_bytes) = fs::read(&latest)
            && old_bytes != bytes
        {
            atomic_write(&previous, &old_bytes)?;
        }
        atomic_write(&latest, bytes)?;
        // Spaced checkpoints are best-effort once `latest.bin` is safely written so a near-full
        // disk never breaks live saving when `latest.bin` itself succeeded.
        let _ = self.maybe_record_checkpoint(life_id, bytes, now_ms);
        Ok(())
    }

    /// Loads world state strictly for a known life id (walking `parent` chain to nearest ancestor).
    pub fn load_world_state(&self, life_id: &str) -> Result<Option<Vec<u8>>, String> {
        match self.load_world_state_which(life_id, SaveWhich::Latest) {
            Ok(opt) => Ok(opt),
            Err(SaveLoadError::InvalidLife) => Err("unknown life id for save".to_string()),
            Err(SaveLoadError::Io(e)) => Err(e),
        }
    }

    /// Truthful save loader distinguishing `Ok(None)` (no save exists) from `Err(SaveLoadError::Io)`
    /// (a save file exists on disk but could not be read).
    pub fn load_world_state_which(
        &self,
        life_id: &str,
        which: SaveWhich,
    ) -> Result<Option<Vec<u8>>, SaveLoadError> {
        if !self.has_life(life_id) {
            return Err(SaveLoadError::InvalidLife);
        }
        let mut cursor = Some(life_id.to_string());
        let mut visited = 0usize;
        let mut skipped_latest = false;

        while let Some(id) = cursor {
            if visited > 10_000 {
                break;
            }
            visited += 1;
            let save_dir = self.root.join("saves").join(&id);
            let latest = save_dir.join("latest.bin");
            let prev = save_dir.join("previous.bin");

            match which {
                SaveWhich::Latest => {
                    if latest.exists() {
                        return fs::read(&latest)
                            .map(Some)
                            .map_err(|e| SaveLoadError::Io(format!("read latest save: {e}")));
                    }
                    if prev.exists() {
                        return fs::read(&prev)
                            .map(Some)
                            .map_err(|e| SaveLoadError::Io(format!("read previous save: {e}")));
                    }
                }
                SaveWhich::Previous => {
                    if !skipped_latest && prev.exists() {
                        return fs::read(&prev)
                            .map(Some)
                            .map_err(|e| SaveLoadError::Io(format!("read previous save: {e}")));
                    }
                    if !skipped_latest && latest.exists() {
                        // This life has only `latest.bin` so far; look in its parent chain for the save before it.
                        skipped_latest = true;
                    } else if skipped_latest && latest.exists() {
                        return fs::read(&latest)
                            .map(Some)
                            .map_err(|e| SaveLoadError::Io(format!("read ancestor save: {e}")));
                    } else if skipped_latest && prev.exists() {
                        return fs::read(&prev).map(Some).map_err(|e| {
                            SaveLoadError::Io(format!("read ancestor previous save: {e}"))
                        });
                    }
                }
            }

            cursor = self.get_life(&id).and_then(|l| l.parent.clone());
        }
        Ok(None)
    }

    fn moments_dir(&self) -> PathBuf {
        self.root.join("saves").join("moments")
    }

    pub fn list_world_moments(&self) -> Vec<WorldMoment> {
        let index_path = self.moments_dir().join("index.json");
        let Ok(raw) = fs::read(&index_path) else {
            return Vec::new();
        };
        let mut items: Vec<WorldMoment> = serde_json::from_slice(&raw).unwrap_or_default();
        items.retain(|m| self.moments_dir().join(format!("{}.bin", m.id)).is_file());
        items.sort_by_key(|a| std::cmp::Reverse(a.at_ms));
        items
    }

    fn save_moments_index(&self, moments: &[WorldMoment]) -> Result<(), String> {
        let dir = self.moments_dir();
        fs::create_dir_all(&dir).map_err(|e| format!("create moments dir: {e}"))?;
        let bytes = serde_json::to_vec_pretty(moments).map_err(|e| e.to_string())?;
        atomic_write(&dir.join("index.json"), &bytes)
    }

    fn maybe_record_checkpoint(
        &self,
        life_id: &str,
        bytes: &[u8],
        now_ms: u64,
    ) -> Result<(), String> {
        let existing = self.list_world_moments();
        let sha = sha256_hex(bytes);
        if existing
            .first()
            .is_some_and(|m| m.life_id == life_id && m.sha256 == sha)
        {
            return Ok(());
        }
        let last_checkpoint_ms = existing
            .iter()
            .filter(|m| m.kind == "checkpoint")
            .map(|m| m.at_ms)
            .max();
        let should_record = match last_checkpoint_ms {
            None => true,
            Some(prev_ms) => now_ms.saturating_sub(prev_ms) >= CHECKPOINT_MIN_SPACING_MS,
        };
        if should_record {
            let _ = self.record_world_moment_at(life_id, "checkpoint", bytes, now_ms)?;
        }
        Ok(())
    }

    pub fn record_birth_moment(&self, life_id: &str, bytes: &[u8]) -> Result<WorldMoment, String> {
        self.record_world_moment_at(life_id, "birth", bytes, now_epoch_ms())
    }

    pub fn record_world_moment_at(
        &self,
        life_id: &str,
        kind: &str,
        bytes: &[u8],
        now_ms: u64,
    ) -> Result<WorldMoment, String> {
        if !self.has_life(life_id) {
            return Err("unknown life id for moment".to_string());
        }
        let dir = self.moments_dir();
        fs::create_dir_all(&dir).map_err(|e| format!("create moments dir: {e}"))?;

        let life_title = self
            .get_life(life_id)
            .map(|l| l.title.clone())
            .unwrap_or_else(|| "World".to_string());
        let moment = WorldMoment {
            id: format!("mom-{}", random_hex(6)),
            life_id: life_id.to_string(),
            life_title,
            kind: kind.to_string(),
            at_ms: now_ms,
            at: now_iso8601(),
            size_bytes: bytes.len() as u64,
            sha256: sha256_hex(bytes),
        };
        atomic_write(&dir.join(format!("{}.bin", moment.id)), bytes)?;

        let mut moments = self.list_world_moments();
        moments.push(moment.clone());
        self.prune_world_moments(&mut moments, now_ms);
        self.save_moments_index(&moments)?;
        Ok(moment)
    }

    /// Keeps spaced checkpoints (~10m, ~1h, ~1d, ~1w), birth saves, and replaced moments
    /// within the fixed total byte budget (`self.moments_max_bytes`).
    fn prune_world_moments(&self, moments: &mut Vec<WorldMoment>, now_ms: u64) {
        moments.sort_by_key(|a| std::cmp::Reverse(a.at_ms));

        // Step 1: Thin dense older checkpoints into spaced age buckets (10m, 1h, 1d, 1w).
        // Keep the newest checkpoint and the closest representative for each coarser age bucket.
        let targets = [
            BUCKET_TEN_MIN_MS,
            BUCKET_HOUR_MS,
            BUCKET_DAY_MS,
            BUCKET_WEEK_MS,
        ];
        let mut keep_checkpoints: BTreeSet<String> = BTreeSet::new();
        let checkpoints: Vec<&WorldMoment> =
            moments.iter().filter(|m| m.kind == "checkpoint").collect();
        if let Some(newest) = checkpoints.first() {
            keep_checkpoints.insert(newest.id.clone());
        }
        for (idx, &target_age) in targets.iter().enumerate() {
            let min_age = if idx == 0 {
                BUCKET_TEN_MIN_MS / 2
            } else {
                targets[idx - 1]
            };
            let max_age = if idx + 1 < targets.len() {
                targets[idx + 1]
            } else {
                u64::MAX
            };
            if let Some(best) = checkpoints
                .iter()
                .filter(|m| {
                    let age = now_ms.saturating_sub(m.at_ms);
                    age >= min_age && age < max_age
                })
                .min_by_key(|m| now_ms.saturating_sub(m.at_ms).abs_diff(target_age))
            {
                keep_checkpoints.insert(best.id.clone());
            }
        }
        // Keep checkpoints younger than 10 minutes or chosen as a bucket representative.
        let mut removed_ids = Vec::new();
        moments.retain(|m| {
            if m.kind != "checkpoint" {
                return true;
            }
            let age = now_ms.saturating_sub(m.at_ms);
            if age < BUCKET_TEN_MIN_MS || keep_checkpoints.contains(&m.id) {
                true
            } else {
                removed_ids.push(m.id.clone());
                false
            }
        });

        // Step 2: Enforce fixed total size budget and count cap.
        // Drop oldest surplus "birth" moments first (then oldest "replaced" moments) so frequent
        // births never push out the day-old and week-old checkpoints (Finding 13).
        let mut total_bytes: u64 = moments.iter().map(|m| m.size_bytes).sum();
        while moments.len() > 1
            && (total_bytes > self.moments_max_bytes || moments.len() > MAX_MOMENTS_COUNT)
        {
            let birth_count = moments.iter().filter(|m| m.kind == "birth").count();
            let evict_idx = if birth_count > 1 {
                moments.iter().rposition(|m| m.kind == "birth")
            } else {
                None
            }
            .or_else(|| moments.iter().rposition(|m| m.kind == "birth"))
            .or_else(|| moments.iter().rposition(|m| m.kind == "replaced"))
            .unwrap_or(moments.len() - 1);

            let evicted = moments.remove(evict_idx);
            total_bytes = total_bytes.saturating_sub(evicted.size_bytes);
            removed_ids.push(evicted.id);
        }

        let dir = self.moments_dir();
        for id in removed_ids {
            let _ = fs::remove_file(dir.join(format!("{id}.bin")));
        }
    }

    /// Brings back an earlier saved moment into the current life, keeping the replaced moment
    /// as a `"replaced"` entry so nothing is lost.
    pub fn restore_world_moment(
        &self,
        moment_id: &str,
    ) -> Result<(WorldMoment, Option<WorldMoment>), String> {
        let norm = normalize_genome_path(moment_id, false).map_err(|_| "Invalid moment id.")?;
        if norm.contains('/') {
            return Err("Invalid moment id.".to_string());
        }
        let moments = self.list_world_moments();
        let target = moments
            .into_iter()
            .find(|m| m.id == norm)
            .ok_or_else(|| "That saved moment is no longer available.".to_string())?;

        let moment_path = self.moments_dir().join(format!("{}.bin", target.id));
        let bytes = fs::read(&moment_path)
            .map_err(|_| "Could not read that saved moment from disk.".to_string())?;

        let cur_life = self.current_life_id().to_string();
        let cur_latest_path = self.root.join("saves").join(&cur_life).join("latest.bin");
        let replaced_moment = if cur_latest_path.is_file()
            && let Ok(existing) = fs::read(&cur_latest_path)
            && existing != bytes
        {
            Some(self.record_world_moment_at(&cur_life, "replaced", &existing, now_epoch_ms())?)
        } else {
            None
        };

        // Write restored bytes into current life's latest.bin (keeping prior latest in previous.bin).
        let dir = self.root.join("saves").join(&cur_life);
        fs::create_dir_all(&dir).map_err(|e| format!("create save dir: {e}"))?;
        if cur_latest_path.is_file()
            && let Ok(old_bytes) = fs::read(&cur_latest_path)
            && old_bytes != bytes
        {
            atomic_write(&dir.join("previous.bin"), &old_bytes)?;
        }
        atomic_write(&cur_latest_path, &bytes)?;

        Ok((target, replaced_moment))
    }

    pub fn load_held_wish(&self) -> Option<HeldWish> {
        let raw = fs::read(self.root.join("held_wish.json")).ok()?;
        let hw: HeldWish = serde_json::from_slice(&raw).ok()?;
        if hw.text.trim().is_empty() {
            return None;
        }
        Some(hw)
    }

    pub fn save_held_wish(&self, wish: &HeldWish) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(wish).map_err(|e| e.to_string())?;
        atomic_write(&self.root.join("held_wish.json"), &bytes)
    }

    pub fn clear_held_wish(&self) {
        let _ = fs::remove_file(self.root.join("held_wish.json"));
    }

    pub fn load_held_birth(&self) -> Option<HeldBirth> {
        let raw = fs::read(self.root.join("held_birth.json")).ok()?;
        serde_json::from_slice(&raw).ok()
    }

    pub fn save_held_birth(&self, held: &HeldBirth) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(held).map_err(|e| e.to_string())?;
        atomic_write(&self.root.join("held_birth.json"), &bytes)
    }

    pub fn clear_held_birth(&self) {
        let _ = fs::remove_file(self.root.join("held_birth.json"));
    }

    pub fn save_portrait(&self, life_id: &str, bytes: &[u8], ext: &str) -> Result<(), String> {
        if !self.has_life(life_id) {
            return Err("unknown life id".to_string());
        }
        let ext = match ext {
            "webp" => "webp",
            "png" => "png",
            _ => return Err("unsupported portrait format".to_string()),
        };
        let path = self.root.join("portraits").join(format!("{life_id}.{ext}"));
        atomic_write(&path, bytes)
    }

    pub fn load_portrait(&self, life_id: &str) -> Result<Option<(Vec<u8>, &'static str)>, String> {
        if !self.has_life(life_id) {
            return Ok(None);
        }
        for (ext, mime) in [("webp", "image/webp"), ("png", "image/png")] {
            let path = self.root.join("portraits").join(format!("{life_id}.{ext}"));
            if path.is_file() {
                let bytes = fs::read(&path).map_err(|e| format!("read portrait: {e}"))?;
                return Ok(Some((bytes, mime)));
            }
        }
        Ok(None)
    }

    pub fn has_portrait(&self, life_id: &str) -> bool {
        if !self.has_life(life_id) {
            return false;
        }
        ["webp", "png"].iter().any(|ext| {
            self.root
                .join("portraits")
                .join(format!("{life_id}.{ext}"))
                .is_file()
        })
    }

    pub fn save_pending_watchdog(&self, wd: &PendingWatchdog) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(wd).map_err(|e| e.to_string())?;
        atomic_write(&self.root.join("pending_watchdog.json"), &bytes)
    }

    pub fn load_pending_watchdog(&self) -> Option<PendingWatchdog> {
        let raw = fs::read(self.root.join("pending_watchdog.json")).ok()?;
        serde_json::from_slice(&raw).ok()
    }

    pub fn clear_pending_watchdog(&self) {
        let _ = fs::remove_file(self.root.join("pending_watchdog.json"));
    }

    pub fn load_minds(&self) -> Result<MindsFile, String> {
        let path = self.root.join("minds.json");
        if !path.exists() {
            return Ok(MindsFile::default());
        }
        let raw = fs::read(&path).map_err(|e| format!("read minds.json: {e}"))?;
        serde_json::from_slice(&raw).map_err(|e| format!("parse minds.json: {e}"))
    }

    pub fn save_minds(&self, minds: &MindsFile) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(minds).map_err(|e| e.to_string())?;
        atomic_write(&self.root.join("minds.json"), &bytes)
    }

    pub fn load_limits(&self) -> Result<Limits, String> {
        let path = self.root.join("limits.json");
        if !path.exists() {
            return Ok(Limits::default());
        }
        let raw = fs::read(&path).map_err(|e| format!("read limits.json: {e}"))?;
        serde_json::from_slice(&raw).map_err(|e| format!("parse limits.json: {e}"))
    }

    pub fn save_limits(&self, limits: &Limits) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(limits).map_err(|e| e.to_string())?;
        atomic_write(&self.root.join("limits.json"), &bytes)
    }

    pub fn read_remembered_port(&self) -> Option<u16> {
        fs::read_to_string(self.root.join("port"))
            .ok()
            .and_then(|s| s.trim().parse::<u16>().ok())
            .filter(|&p| p >= 1024)
    }

    pub fn write_remembered_port(&self, port: u16) -> Result<(), String> {
        atomic_write(&self.root.join("port"), port.to_string().as_bytes())
    }
}
