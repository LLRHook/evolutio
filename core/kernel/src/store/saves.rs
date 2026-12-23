use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::paths::{normalize_genome_path, resolve_under_root_no_symlinks};

use super::io::{self, atomic_write};
use super::{Limits, MindsFile, PendingWatchdog, Store};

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
            if !tree.contains_key(&rel)
                && let Ok(full) = resolve_under_root_no_symlinks(target_dir, &rel)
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
        let tree = self.current_life().tree.clone();
        self.materialize_tree_to_dir(&tree, &dir)?;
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
        self.snapshot_dir_to_tree_opts(dir, false)
    }

    pub fn snapshot_dir_to_tree_opts(
        &self,
        dir: &Path,
        skip_symlinks: bool,
    ) -> Result<BTreeMap<String, String>, String> {
        let mut files = Vec::new();
        io::collect_files_recursive(dir, dir, &mut files, skip_symlinks)?;
        let mut tree = BTreeMap::new();
        for rel in files {
            let norm = normalize_genome_path(&rel, false).map_err(|e| e.to_string())?;
            let full = resolve_under_root_no_symlinks(dir, &norm).map_err(|e| e.to_string())?;
            let bytes = fs::read(&full).map_err(|e| format!("read {norm}: {e}"))?;
            let sha = self.put_object(&bytes)?;
            tree.insert(norm, sha);
        }
        Ok(tree)
    }

    /// Saves world state strictly for a known life id, rotating any prior `latest.bin` to `previous.bin`.
    pub fn save_world_state(&self, life_id: &str, bytes: &[u8]) -> Result<(), String> {
        if !self.has_life(life_id) {
            return Err("unknown life id for save".to_string());
        }
        let dir = self.root.join("saves").join(life_id);
        fs::create_dir_all(&dir).map_err(|e| format!("create save dir: {e}"))?;
        let latest = dir.join("latest.bin");
        let previous = dir.join("previous.bin");
        if latest.is_file() {
            let _ = fs::copy(&latest, &previous);
        }
        atomic_write(&latest, bytes)
    }

    /// Loads world state strictly for a known life id (walking `parent` chain to nearest ancestor).
    pub fn load_world_state(&self, life_id: &str) -> Result<Option<Vec<u8>>, String> {
        if !self.has_life(life_id) {
            return Err("unknown life id for save".to_string());
        }
        let mut cursor = Some(life_id.to_string());
        let mut visited = 0usize;
        while let Some(id) = cursor {
            if visited > 10_000 {
                break;
            }
            visited += 1;
            let save_dir = self.root.join("saves").join(&id);
            let latest = save_dir.join("latest.bin");
            if latest.is_file()
                && let Ok(bytes) = fs::read(&latest)
            {
                return Ok(Some(bytes));
            }
            let prev = save_dir.join("previous.bin");
            if prev.is_file()
                && let Ok(bytes) = fs::read(&prev)
            {
                return Ok(Some(bytes));
            }
            cursor = self.get_life(&id).and_then(|l| l.parent.clone());
        }
        Ok(None)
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
