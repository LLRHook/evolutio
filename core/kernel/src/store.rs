use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::embed::embedded_initial_tree;
use crate::paths::{normalize_genome_path, resolve_under_root_no_symlinks};
use crate::security::random_hex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Fate {
    Born,
    Sibling,
    Stillborn,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Life {
    pub id: String,
    pub parent: Option<String>,
    pub wish: String,
    pub title: String,
    pub note: String,
    pub by: String,
    pub at: String,
    pub tree: BTreeMap<String, String>,
    pub fate: Fate,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub litter: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LifeSummary {
    pub id: String,
    pub parent: Option<String>,
    pub wish: String,
    pub title: String,
    pub note: String,
    pub by: String,
    pub at: String,
    pub fate: Fate,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub litter: Option<String>,
}

impl From<&Life> for LifeSummary {
    fn from(l: &Life) -> Self {
        Self {
            id: l.id.clone(),
            parent: l.parent.clone(),
            wish: l.wish.clone(),
            title: l.title.clone(),
            note: l.note.clone(),
            by: l.by.clone(),
            at: l.at.clone(),
            fate: l.fate,
            litter: l.litter.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MindKind {
    Anthropic,
    Command,
    Gemini,
    Openai,
}

impl MindKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            MindKind::Anthropic => "anthropic",
            MindKind::Command => "command",
            MindKind::Gemini => "gemini",
            MindKind::Openai => "openai",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MindConfig {
    pub id: String,
    pub name: String,
    pub kind: MindKind,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default = "default_command_timeout_secs")]
    pub timeout_secs: u64,
}

fn default_command_timeout_secs() -> u64 {
    120
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MindsFile {
    pub active: Option<String>,
    pub minds: Vec<MindConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Limits {
    #[serde(default = "default_rounds_per_wish")]
    pub rounds_per_wish: u32,
    #[serde(default = "default_game_wishes_per_hour")]
    pub game_wishes_per_hour: u32,
    #[serde(default = "default_ask_per_hour")]
    pub ask_per_hour: u32,
    #[serde(default = "default_ask_max_chars")]
    pub ask_max_chars: usize,
}

fn default_rounds_per_wish() -> u32 {
    24
}
fn default_game_wishes_per_hour() -> u32 {
    0
}
fn default_ask_per_hour() -> u32 {
    60
}
fn default_ask_max_chars() -> usize {
    8000
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            rounds_per_wish: default_rounds_per_wish(),
            game_wishes_per_hour: default_game_wishes_per_hour(),
            ask_per_hour: default_ask_per_hour(),
            ask_max_chars: default_ask_max_chars(),
        }
    }
}

pub struct Store {
    root: PathBuf,
    lives: Vec<Life>,
    lives_by_id: HashMap<String, usize>,
    current: String,
    /// Suppresses hand-edit watcher until this monotonic epoch ms passes.
    suppress_watch_until_ms: AtomicU64,
}

impl Store {
    pub fn default_data_dir() -> PathBuf {
        dirs::data_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Evolutio")
    }

    pub fn open(root: PathBuf) -> Result<Self, String> {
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

        let mut store = Self {
            root,
            lives: Vec::new(),
            lives_by_id: HashMap::new(),
            current: String::new(),
            suppress_watch_until_ms: AtomicU64::new(0),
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
            };
            let first_id = first_life.id.clone();
            store.append_life(first_life)?;
            store.set_current_life(&first_id, true)?;
        } else {
            // Load or repair `current` pointer.
            let cur_path = store.root.join("current");
            let loaded_cur = fs::read_to_string(&cur_path)
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|id| store.lives_by_id.contains_key(id));

            let chosen = match loaded_cur {
                Some(id) => id,
                None => store
                    .lives
                    .iter()
                    .rev()
                    .find(|l| l.fate == Fate::Born)
                    .or_else(|| store.lives.last())
                    .map(|l| l.id.clone())
                    .ok_or_else(|| "no valid life found in store".to_string())?,
            };
            store.current = chosen.clone();
            atomic_write(&cur_path, chosen.as_bytes())?;
            // Ensure working copy exists if empty.
            let genome_empty = fs::read_dir(store.genome_dir())
                .map(|mut d| d.next().is_none())
                .unwrap_or(true);
            if genome_empty {
                store.materialize_life(&chosen)?;
            }
        }

        // Ensure limits.json and minds.json exist.
        if !store.root.join("limits.json").exists() {
            store.save_limits(&Limits::default())?;
        }
        if !store.root.join("minds.json").exists() {
            store.save_minds(&MindsFile::default())?;
        }

        Ok(store)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn genome_dir(&self) -> PathBuf {
        self.root.join("genome")
    }

    pub fn nursery_dir(&self) -> PathBuf {
        self.root.join("nursery")
    }

    pub fn log_dir(&self) -> PathBuf {
        self.root.join("log")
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

    pub fn all_lives(&self) -> &[Life] {
        &self.lives
    }

    pub fn list_summaries(&self) -> Vec<LifeSummary> {
        self.lives.iter().map(LifeSummary::from).collect()
    }

    pub fn is_watch_suppressed(&self) -> bool {
        now_epoch_ms() < self.suppress_watch_until_ms.load(Ordering::Relaxed)
    }

    pub fn suppress_watch_for_ms(&self, ms: u64) {
        let until = now_epoch_ms().saturating_add(ms);
        self.suppress_watch_until_ms.store(until, Ordering::Relaxed);
    }

    fn repair_and_load_lives(&mut self) -> Result<(), String> {
        let path = self.root.join("lives.jsonl");
        if !path.exists() {
            return Ok(());
        }
        let raw = fs::read(&path).map_err(|e| format!("failed reading lives.jsonl: {e}"))?;
        let mut valid_len = 0usize;
        let mut offset = 0usize;
        let mut repaired = false;

        while offset < raw.len() {
            let line_end = raw[offset..]
                .iter()
                .position(|&b| b == b'\n')
                .map(|p| offset + p + 1)
                .unwrap_or(raw.len());
            let slice = &raw[offset..line_end];
            let trimmed = trim_ascii_whitespace(slice);
            if trimmed.is_empty() {
                valid_len = line_end;
                offset = line_end;
                continue;
            }
            match serde_json::from_slice::<Life>(trimmed) {
                Ok(life) => {
                    let idx = self.lives.len();
                    self.lives_by_id.insert(life.id.clone(), idx);
                    self.lives.push(life);
                    valid_len = line_end;
                    offset = line_end;
                }
                Err(_) => {
                    // Only repair a torn trailing line (anything remaining after valid lines).
                    repaired = true;
                    break;
                }
            }
        }

        if repaired || (!raw.is_empty() && !raw.ends_with(b"\n") && valid_len == raw.len()) {
            let mut clean = raw[..valid_len].to_vec();
            if !clean.is_empty() && !clean.ends_with(b"\n") {
                clean.push(b'\n');
            }
            atomic_write(&path, &clean)?;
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

    pub fn append_life(&mut self, life: Life) -> Result<Life, String> {
        let mut line =
            serde_json::to_string(&life).map_err(|e| format!("serialize life failed: {e}"))?;
        line.push('\n');

        let path = self.root.join("lives.jsonl");
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|e| format!("open lives.jsonl failed: {e}"))?;
        file.write_all(line.as_bytes())
            .map_err(|e| format!("write lives.jsonl failed: {e}"))?;
        file.sync_all()
            .map_err(|e| format!("sync lives.jsonl failed: {e}"))?;

        let idx = self.lives.len();
        self.lives_by_id.insert(life.id.clone(), idx);
        self.lives.push(life.clone());
        Ok(life)
    }

    pub fn set_current_life(&mut self, life_id: &str, materialize: bool) -> Result<(), String> {
        if !self.lives_by_id.contains_key(life_id) {
            return Err(format!("unknown life: {life_id}"));
        }
        atomic_write(&self.root.join("current"), life_id.as_bytes())?;
        self.current = life_id.to_string();
        if materialize {
            self.materialize_life(life_id)?;
        }
        Ok(())
    }

    pub fn materialize_life(&self, life_id: &str) -> Result<(), String> {
        let Some(life) = self.get_life(life_id) else {
            return Err(format!("unknown life: {life_id}"));
        };
        self.suppress_watch_for_ms(1500);
        let genome_dir = self.genome_dir();
        self.materialize_tree_to_dir(&life.tree, &genome_dir)?;
        self.suppress_watch_for_ms(1500);
        Ok(())
    }

    pub fn materialize_tree_to_dir(
        &self,
        tree: &BTreeMap<String, String>,
        target_dir: &Path,
    ) -> Result<(), String> {
        fs::create_dir_all(target_dir).map_err(|e| format!("create dir failed: {e}"))?;

        // Write/update all files in tree.
        for (rel, sha) in tree {
            let dest = resolve_under_root_no_symlinks(target_dir, rel)
                .map_err(|e| format!("path error for {rel}: {e}"))?;
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("create parent dir: {e}"))?;
            }
            let bytes = self.get_object(sha)?;
            // Skip rewriting identical files to minimize churn.
            let unchanged = fs::read(&dest).map(|cur| cur == bytes).unwrap_or(false);
            if !unchanged {
                atomic_write(&dest, &bytes)?;
            }
        }

        // Remove files in target_dir that are not in tree.
        let mut existing = Vec::new();
        collect_files_recursive(target_dir, target_dir, &mut existing)?;
        for rel in existing {
            if !tree.contains_key(&rel)
                && let Ok(full) = resolve_under_root_no_symlinks(target_dir, &rel)
            {
                let _ = fs::remove_file(full);
            }
        }
        prune_empty_dirs(target_dir, true);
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

    /// Reads a file from a nursery candidate directory, strictly rejecting traversal and symlinks.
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

    /// Snapshots a directory into the content-addressed object store and returns its tree.
    pub fn snapshot_dir_to_tree(&self, dir: &Path) -> Result<BTreeMap<String, String>, String> {
        let mut files = Vec::new();
        collect_files_recursive(dir, dir, &mut files)?;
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

    pub fn save_world_state(&self, life_id: &str, bytes: &[u8]) -> Result<(), String> {
        let norm = normalize_genome_path(life_id, false).map_err(|e| e.to_string())?;
        let dir = self.root.join("saves").join(norm);
        fs::create_dir_all(&dir).map_err(|e| format!("create save dir: {e}"))?;
        atomic_write(&dir.join("latest.bin"), bytes)
    }

    pub fn load_world_state(&self, life_id: &str) -> Result<Option<Vec<u8>>, String> {
        let mut cursor = Some(life_id.to_string());
        let mut visited = 0usize;
        while let Some(id) = cursor {
            if visited > 10_000 {
                break;
            }
            visited += 1;
            let save_path = self.root.join("saves").join(&id).join("latest.bin");
            if save_path.is_file() {
                let bytes = fs::read(&save_path).map_err(|e| format!("read save: {e}"))?;
                return Ok(Some(bytes));
            }
            cursor = self.get_life(&id).and_then(|l| l.parent.clone());
        }
        Ok(None)
    }

    pub fn save_portrait(&self, life_id: &str, bytes: &[u8], ext: &str) -> Result<(), String> {
        let ext = match ext {
            "webp" => "webp",
            "png" => "png",
            _ => return Err("unsupported portrait format".to_string()),
        };
        let norm = normalize_genome_path(life_id, false).map_err(|e| e.to_string())?;
        let path = self.root.join("portraits").join(format!("{norm}.{ext}"));
        atomic_write(&path, bytes)
    }

    pub fn load_portrait(&self, life_id: &str) -> Result<Option<(Vec<u8>, &'static str)>, String> {
        let norm = normalize_genome_path(life_id, false).map_err(|e| e.to_string())?;
        for (ext, mime) in [("webp", "image/webp"), ("png", "image/png")] {
            let path = self.root.join("portraits").join(format!("{norm}.{ext}"));
            if path.is_file() {
                let bytes = fs::read(&path).map_err(|e| format!("read portrait: {e}"))?;
                return Ok(Some((bytes, mime)));
            }
        }
        Ok(None)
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

pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("path has no parent: {}", path.display()))?;
    fs::create_dir_all(parent).map_err(|e| format!("create parent dir: {e}"))?;

    let file_name = path.file_name().and_then(|s| s.to_str()).unwrap_or("tmp");
    let tmp_path = parent.join(format!(".{file_name}.tmp.{}", random_hex(6)));
    {
        let mut f = File::create(&tmp_path)
            .map_err(|e| format!("create temp file {}: {e}", tmp_path.display()))?;
        f.write_all(bytes)
            .map_err(|e| format!("write temp file {}: {e}", tmp_path.display()))?;
        f.sync_all()
            .map_err(|e| format!("sync temp file {}: {e}", tmp_path.display()))?;
    }
    fs::rename(&tmp_path, path)
        .map_err(|e| format!("rename temp file to {}: {e}", path.display()))?;
    Ok(())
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

fn collect_files_recursive(root: &Path, dir: &Path, out: &mut Vec<String>) -> Result<(), String> {
    let entries = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("read_dir {}: {e}", dir.display())),
    };
    for entry in entries {
        let entry = entry.map_err(|e| format!("dir entry: {e}"))?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with('.') && name_str.contains(".tmp.") {
            continue;
        }
        let path = entry.path();
        let meta =
            fs::symlink_metadata(&path).map_err(|e| format!("metadata {}: {e}", path.display()))?;
        if meta.file_type().is_symlink() {
            return Err(format!("symbolic link not allowed: {}", path.display()));
        }
        if meta.is_dir() {
            collect_files_recursive(root, &path, out)?;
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

fn prune_empty_dirs(dir: &Path, is_root: bool) {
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

fn trim_ascii_whitespace(mut s: &[u8]) -> &[u8] {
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

pub fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Pure-Rust UTC ISO-8601 timestamp without pulling in chrono/time.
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

    // Howard Hinnant's civil_from_days algorithm.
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
