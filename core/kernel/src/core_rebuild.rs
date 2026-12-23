use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::embed::embedded_initial_tree;
use crate::minds::find_on_path;
use crate::paths::{is_ignored_worktree_name, resolve_under_root_no_symlinks};
use crate::security::random_hex;
use crate::store::{Life, atomic_write, changed_prefixes, sha256_hex};

/// Exit code emitted by a running kernel when a newly built core is ready to take over.
pub const RELAUNCH_EXIT_CODE: i32 = 75;
/// Exit code emitted when another Evolutio process already holds the data folder lock.
/// The launcher must never count this as a core failure.
pub const ALREADY_OPEN_EXIT_CODE: i32 = 76;
/// Default seconds a rebuilt kernel has to report itself alive before the launcher rolls back.
pub const DEFAULT_ALIVE_TIMEOUT_SECS: u64 = 20;
/// Default seconds of continuous page-heartbeat + window-loop health before a rebuilt core
/// marks itself `healthy` and clears its unfinished-start count (5 minutes; adjustable for tests).
pub const DEFAULT_HEALTHY_SECS: u64 = 300;
/// How long a core may take to end after it said `closed`. Closing a good core takes at most about
/// 6 seconds, even with a stuck background task.
const CLOSING_LIMIT: Duration = Duration::from_secs(10);
const MAX_COMPILER_DIAG_BYTES: usize = 8 * 1024;
const RUST_TOOLCHAIN_VERSION: &str = "1.100.1";
const RUSTUP_VERSION: &str = "1.29.4";

static STATUS_READY: AtomicBool = AtomicBool::new(false);
static STATUS_HEALTHY: AtomicBool = AtomicBool::new(false);
static STATUS_CLOSED: AtomicBool = AtomicBool::new(false);

fn build_staging_mutex() -> &'static tokio::sync::Mutex<()> {
    static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

pub fn is_already_open_error(msg: &str) -> bool {
    msg.contains("already open for this data folder")
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CoreOrigin {
    pub base_core_hash: String,
    pub base_app_version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CoreUpgradeNotice {
    pub new_version: String,
    pub new_core_hash: String,
    pub previous_version: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CoreState {
    pub active: Option<String>,
    pub previous: Option<String>,
    #[serde(default)]
    pub failures: u32,
    #[serde(default)]
    pub unproven: bool,
    /// Maps a life's `core/` content hash to the rebuilt `core_id` binary built from it.
    #[serde(default)]
    pub by_core_hash: BTreeMap<String, String>,
    /// The installed release's built-in core hash & version last seen by the launcher.
    #[serde(default)]
    pub installed_core_hash: Option<String>,
    #[serde(default)]
    pub installed_app_version: Option<String>,
    /// Records which built-in release each custom `core_id` was built from.
    #[serde(default)]
    pub core_origins: BTreeMap<String, CoreOrigin>,
    /// Shown once in Keeper -> Core when both the player and a newly installed release changed the core.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upgrade_notice: Option<CoreUpgradeNotice>,
    /// Release core hashes for which the upgrade notice has already been raised once.
    #[serde(default)]
    pub noticed_release_hashes: Vec<String>,
    /// Plain-language message shown once in the frame after a failing rebuilt core was reverted.
    /// Cleared from disk only after the page confirms it was shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_notice: Option<String>,
    /// The rebuilt core most recently reverted automatically, kept on disk so the player can
    /// switch back to it in one click from Keeper -> Core (e.g. after two power cuts).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_reverted_core: Option<String>,
    /// Snapshots of `core/` file hashes last explicitly approved by the player (keyed by `"last"` and `core_id`).
    #[serde(default)]
    pub approved_core_trees: BTreeMap<String, BTreeMap<String, String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CoreBuildKind {
    Engine,
    Kernel,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingCoreBuildInfo {
    pub id: String,
    pub wish: String,
    pub kind: CoreBuildKind,
    pub summary: String,
    pub files: Vec<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub queued_count: usize,
}

pub struct PendingCoreBuild {
    pub info: PendingCoreBuildInfo,
    pub decision_tx: oneshot::Sender<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolchainInfo {
    pub available: bool,
    pub source: String,
    pub cargo_path: String,
    pub has_wasm_target: bool,
    pub private_dir: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildCapabilities {
    pub can_build_engine: bool,
    pub can_build_kernel: bool,
    pub missing_engine: Vec<String>,
    pub missing_kernel: Vec<String>,
    pub kernel_install_size: String,
    pub kernel_install_hint: String,
    pub player_summary: String,
    pub mind_summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoreBuildArtifact {
    EngineOnly,
    Kernel { core_id: String },
}

pub fn cores_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("cores")
}

pub fn load_core_state(data_dir: &Path) -> CoreState {
    let state_path = cores_dir(data_dir).join("state.json");
    if let Ok(raw) = fs::read(&state_path)
        && let Ok(parsed) = serde_json::from_slice::<CoreState>(&raw)
    {
        return parsed;
    }
    // Compatibility fallback if only plain `cores/current` exists.
    let cur_path = cores_dir(data_dir).join("current");
    if let Ok(text) = fs::read_to_string(&cur_path) {
        let trimmed = text.trim().to_string();
        if !trimmed.is_empty() && trimmed != "builtin" {
            return CoreState {
                active: Some(trimmed),
                previous: None,
                failures: 0,
                unproven: false,
                by_core_hash: BTreeMap::new(),
                installed_core_hash: None,
                installed_app_version: None,
                core_origins: BTreeMap::new(),
                upgrade_notice: None,
                noticed_release_hashes: Vec::new(),
                fallback_notice: None,
                last_reverted_core: None,
                approved_core_trees: BTreeMap::new(),
            };
        }
    }
    CoreState::default()
}

/// Serializes read-modify-write updates to `cores/state.json` across launcher and child processes
/// so no writer can ever overwrite another writer's fresh state with a stale copy (B2).
fn with_core_state_lock<T, F>(data_dir: &Path, f: F) -> Result<T, String>
where
    F: FnOnce() -> Result<T, String>,
{
    let dir = cores_dir(data_dir);
    fs::create_dir_all(&dir).map_err(|e| format!("create cores dir: {e}"))?;
    let lock_path = dir.join(".state.lock");
    let lock_file = fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| format!("open core state lock: {e}"))?;
    lock_file
        .lock()
        .map_err(|e| format!("lock core state: {e}"))?;
    let res = f();
    let _ = lock_file.unlock();
    res
}

/// Centralized launcher helper (B2): always reloads `cores/state.json` fresh under lock, checks
/// that `active` is still `expected_active`, applies `f` to update only launcher fields, and saves
/// atomically. If `active` changed while the core ran, leaves the player's choice untouched.
pub fn update_launcher_core_state<F>(
    data_dir: &Path,
    expected_active: &str,
    f: F,
) -> Result<bool, String>
where
    F: FnOnce(&mut CoreState),
{
    with_core_state_lock(data_dir, || {
        let mut state = load_core_state(data_dir);
        if state.active.as_deref() != Some(expected_active) {
            return Ok(false);
        }
        f(&mut state);
        save_core_state(data_dir, &state)?;
        Ok(true)
    })
}

/// Switches from a rebuilt core that cannot be used to the previous working one. Returns `false`
/// when that could not be saved (a full disk, for instance): the caller must then run the
/// built-in core, because trying again would start the same broken core forever.
fn fall_back_from(data_dir: &Path, bad_core: &str, keep_for_restore: bool, notice: &str) -> bool {
    eprintln!("Evolutio: {notice}");
    let saved = update_launcher_core_state(data_dir, bad_core, |s| {
        let bad = s.active.take();
        s.active = s.previous.take();
        if keep_for_restore {
            s.last_reverted_core = bad;
        }
        s.failures = 0;
        s.unproven = false;
        s.fallback_notice = Some(notice.to_string());
    });
    if let Err(e) = &saved {
        tracing::warn!(
            "Could not save the switch to a working core ({e}); running the built-in core."
        );
    }
    saved.is_ok()
}

/// Waits for the background thread to end, but never longer than `limit`: a stuck task must not
/// keep a closed window's process, and with it the world folder's lock, alive.
pub fn join_within(handle: std::thread::JoinHandle<()>, limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    while !handle.is_finished() {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = handle.join();
    true
}

pub fn save_core_state(data_dir: &Path, state: &CoreState) -> Result<(), String> {
    let dir = cores_dir(data_dir);
    fs::create_dir_all(&dir).map_err(|e| format!("create cores dir: {e}"))?;
    let bytes = serde_json::to_vec_pretty(state).map_err(|e| e.to_string())?;
    atomic_write(&dir.join("state.json"), &bytes)?;
    let cur_text = state.active.as_deref().unwrap_or("builtin");
    atomic_write(&dir.join("current"), cur_text.as_bytes())?;
    Ok(())
}

pub fn core_binary_path(data_dir: &Path, core_id: &str) -> PathBuf {
    let exe_name = if cfg!(windows) {
        "evolutio.exe"
    } else {
        "evolutio"
    };
    cores_dir(data_dir).join(core_id).join(exe_name)
}

/// Deterministic content hash over all `core/` files in a life's tree.
pub fn core_tree_hash(tree: &BTreeMap<String, String>) -> String {
    let mut hasher = Sha256::new();
    for (path, sha) in tree {
        if path.starts_with("core/") {
            hasher.update(path.as_bytes());
            hasher.update(b"\0");
            hasher.update(sha.as_bytes());
            hasher.update(b"\n");
        }
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

pub fn builtin_core_tree() -> BTreeMap<String, String> {
    static CACHE: OnceLock<BTreeMap<String, String>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            let mut tree = BTreeMap::new();
            if let Ok(embedded) = embedded_initial_tree() {
                for (path, bytes) in embedded {
                    if path.starts_with("core/") {
                        tree.insert(path, sha256_hex(&bytes));
                    }
                }
            }
            tree
        })
        .clone()
}

pub fn core_subset(tree: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    tree.iter()
        .filter(|(k, _)| k.starts_with("core/"))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// Returns true whenever `tree`'s `core/` entries differ in any way (added, edited, or removed)
/// from the currently installed release's built-in `core/` tree.
pub fn tree_differs_from_builtin_core(tree: &BTreeMap<String, String>) -> bool {
    core_subset(tree) != builtin_core_tree()
}

/// Records the `core/` file map that the player explicitly approved to compile, so subsequent
/// rebuild permission prompts only need to list what changed since the last approved core
/// (while any unapproved seed or hand edits remain compared against the built-in core).
pub fn record_approved_core_tree(
    data_dir: &Path,
    candidate_tree: &BTreeMap<String, String>,
    core_id: Option<&str>,
) {
    let subset = core_subset(candidate_tree);
    let _ = with_core_state_lock(data_dir, || {
        let mut state = load_core_state(data_dir);
        state
            .approved_core_trees
            .insert("last".to_string(), subset.clone());
        if let Some(cid) = core_id {
            state.approved_core_trees.insert(cid.to_string(), subset);
        }
        save_core_state(data_dir, &state)
    });
}

/// Returns the `core/` baseline to compare a build candidate against when requesting permission:
/// the last core this player actually approved if the current version's `core/` matches it,
/// or the built-in release core otherwise (so unapproved seed/hand/prior-wish core files are
/// ALWAYS included in the permission diff).
pub fn approval_baseline_core_tree(
    data_dir: &Path,
    current_life: &Life,
) -> BTreeMap<String, String> {
    let state = load_core_state(data_dir);
    if let Some(ref cid) = current_life.custom_core_id
        && let Some(approved) = state.approved_core_trees.get(cid)
        && core_subset(&current_life.tree) == *approved
    {
        return approved.clone();
    }
    if current_life.core_modified
        && let Some(approved) = state.approved_core_trees.get("last")
        && core_subset(&current_life.tree) == *approved
    {
        return approved.clone();
    }
    builtin_core_tree()
}

pub fn builtin_core_hash() -> Option<String> {
    let tree = builtin_core_tree();
    if tree.is_empty() {
        None
    } else {
        Some(core_tree_hash(&tree))
    }
}

pub fn activate_rebuilt_core(data_dir: &Path, core_id: &str) -> Result<CoreState, String> {
    activate_rebuilt_core_for_tree(data_dir, core_id, None)
}

pub fn activate_rebuilt_core_for_tree(
    data_dir: &Path,
    core_id: &str,
    core_hash: Option<&str>,
) -> Result<CoreState, String> {
    let bin = core_binary_path(data_dir, core_id);
    if !bin.is_file() {
        return Err(format!("Rebuilt core binary not found: {}", bin.display()));
    }
    with_core_state_lock(data_dir, || {
        let mut cur = load_core_state(data_dir);
        if let Some(hash) = core_hash
            && !hash.is_empty()
        {
            cur.by_core_hash
                .insert(hash.to_string(), core_id.to_string());
        }
        let base_hash = cur
            .installed_core_hash
            .clone()
            .or_else(builtin_core_hash)
            .unwrap_or_default();
        let base_ver = cur
            .installed_app_version
            .clone()
            .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
        cur.core_origins.insert(
            core_id.to_string(),
            CoreOrigin {
                base_core_hash: base_hash.clone(),
                base_app_version: base_ver.clone(),
            },
        );
        let prev = if cur.active.as_deref() == Some(core_id) {
            cur.previous
        } else {
            cur.active
        };
        let next = CoreState {
            active: Some(core_id.to_string()),
            previous: prev,
            failures: 0,
            unproven: true,
            by_core_hash: cur.by_core_hash,
            installed_core_hash: cur.installed_core_hash.or(Some(base_hash)),
            installed_app_version: cur.installed_app_version.or(Some(base_ver)),
            core_origins: cur.core_origins,
            upgrade_notice: None,
            noticed_release_hashes: cur.noticed_release_hashes,
            fallback_notice: None,
            last_reverted_core: None,
            approved_core_trees: cur.approved_core_trees,
        };
        save_core_state(data_dir, &next)?;
        Ok(next)
    })
}

/// Switches `cores/current` to match `target_life`'s ownership:
/// - Any version whose core was never changed by the player (`!core_modified && custom_core_id.is_none()`)
///   ALWAYS runs on the installed program's built-in core (`None`), even after upgrading Evolutio.
/// - Only a core the player (or their mind) built (`custom_core_id`) is theirs and switches back on return.
///
/// Returns `Ok(true)` if the active core changed and a relaunch is required.
pub fn sync_core_for_life(data_dir: &Path, target_life: &Life) -> Result<bool, String> {
    with_core_state_lock(data_dir, || {
        let mut cur = load_core_state(data_dir);

        let desired_active: Option<String> = if let Some(ref cid) = target_life.custom_core_id {
            if core_binary_path(data_dir, cid).is_file() {
                Some(cid.clone())
            } else {
                let target_hash = core_tree_hash(&target_life.tree);
                cur.by_core_hash
                    .get(&target_hash)
                    .filter(|id| core_binary_path(data_dir, id).is_file())
                    .cloned()
            }
        } else if !target_life.core_modified {
            // Player never changed this version's core: always run on the installed release's core.
            None
        } else {
            // Player modified `core/` (e.g. engine-only `core/vita` change or legacy life without `custom_core_id`).
            let target_hash = core_tree_hash(&target_life.tree);
            if builtin_core_hash().as_deref() == Some(target_hash.as_str()) {
                None
            } else {
                cur.by_core_hash
                    .get(&target_hash)
                    .filter(|id| core_binary_path(data_dir, id).is_file())
                    .cloned()
            }
        };

        if desired_active == cur.active {
            return Ok(false);
        }

        cur.previous = cur.active.take();
        cur.active = desired_active.clone();
        cur.failures = 0;
        cur.unproven = desired_active.is_some();
        if desired_active.is_none() {
            cur.upgrade_notice = None;
        }
        save_core_state(data_dir, &cur)?;
        Ok(true)
    })
}

pub fn revert_to_builtin_core(data_dir: &Path) -> Result<CoreState, String> {
    with_core_state_lock(data_dir, || {
        let cur = load_core_state(data_dir);
        let next = CoreState {
            active: None,
            previous: None,
            failures: 0,
            unproven: false,
            by_core_hash: cur.by_core_hash,
            installed_core_hash: builtin_core_hash().or(cur.installed_core_hash),
            installed_app_version: Some(env!("CARGO_PKG_VERSION").to_string()),
            core_origins: cur.core_origins,
            upgrade_notice: None,
            noticed_release_hashes: cur.noticed_release_hashes,
            fallback_notice: None,
            last_reverted_core: None,
            approved_core_trees: cur.approved_core_trees,
        };
        save_core_state(data_dir, &next)?;
        Ok(next)
    })
}

/// Reactivates an existing rebuilt core binary kept on disk (e.g. after two power cuts caused
/// an automatic fallback) with a single click from Keeper -> Core (Decision A).
pub fn activate_existing_core(data_dir: &Path, core_id: &str) -> Result<CoreState, String> {
    if core_id.is_empty()
        || core_id.contains('/')
        || core_id.contains('\\')
        || core_id.contains("..")
    {
        return Err("Invalid core identifier.".to_string());
    }
    let bin = core_binary_path(data_dir, core_id);
    if !bin.is_file() {
        return Err("That rebuilt core is no longer installed on disk.".to_string());
    }
    with_core_state_lock(data_dir, || {
        let mut cur = load_core_state(data_dir);
        let prev = if cur.active.as_deref() == Some(core_id) {
            cur.previous.take()
        } else {
            cur.active.take()
        };
        cur.active = Some(core_id.to_string());
        cur.previous = prev;
        cur.failures = 0;
        cur.unproven = true;
        cur.fallback_notice = None;
        if cur.last_reverted_core.as_deref() == Some(core_id) {
            cur.last_reverted_core = None;
        }
        save_core_state(data_dir, &cur)?;
        Ok(cur)
    })
}

/// Reads any pending one-time fallback notice WITHOUT clearing it from disk.
/// Cleared only by `clear_fallback_notice` after the game frame confirms it was shown (D4).
pub fn peek_fallback_notice(data_dir: &Path) -> Option<String> {
    let unsaved = UNSAVED_NOTICE.lock().unwrap().clone();
    unsaved.or_else(|| load_core_state(data_dir).fallback_notice)
}

/// The same notice when it could not be saved because the disk refuses writes.
static UNSAVED_NOTICE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Clears `fallback_notice` from `cores/state.json` after the game frame confirms display (D4).
pub fn clear_fallback_notice(data_dir: &Path) -> Result<(), String> {
    *UNSAVED_NOTICE.lock().unwrap() = None;
    with_core_state_lock(data_dir, || {
        let mut cur = load_core_state(data_dir);
        if cur.fallback_notice.take().is_some() {
            save_core_state(data_dir, &cur)?;
        }
        Ok(())
    })
}

/// Dismisses the one-time release-upgrade notice in Keeper -> Core while keeping the player's custom core running.
pub fn dismiss_upgrade_notice(data_dir: &Path) -> Result<CoreState, String> {
    with_core_state_lock(data_dir, || {
        let mut cur = load_core_state(data_dir);
        if let Some(ref notice) = cur.upgrade_notice
            && !cur.noticed_release_hashes.contains(&notice.new_core_hash)
        {
            cur.noticed_release_hashes
                .push(notice.new_core_hash.clone());
        }
        cur.upgrade_notice = None;
        save_core_state(data_dir, &cur)?;
        Ok(cur)
    })
}

fn flush_core_status_file() {
    let path = match std::env::var("EVOLUTIO_CORE_STATUS_FILE") {
        Ok(p) if !p.trim().is_empty() => p,
        _ => return,
    };
    let mut out = String::new();
    if STATUS_READY.load(Ordering::SeqCst) {
        out.push_str("ready\n");
    }
    if STATUS_HEALTHY.load(Ordering::SeqCst) {
        out.push_str("healthy\n");
    }
    if STATUS_CLOSED.load(Ordering::SeqCst) {
        out.push_str("closed\n");
    }
    if !out.is_empty() {
        let _ = atomic_write(Path::new(&path), out.as_bytes());
    }
}

/// Signals to the launcher that Evolutio reached `ready`:
/// - In `serve` mode: right after the servers bind and start answering.
/// - In native window mode: only after the window's page has sent its first `/api/alive` heartbeat.
pub fn signal_core_ready() {
    if !STATUS_READY.swap(true, Ordering::SeqCst) {
        flush_core_status_file();
    }
}

/// Signals to the launcher that BOTH page heartbeats AND the native window event loop stayed
/// responsive continuously for `healthy_duration()` (default 5 minutes).
pub fn signal_core_healthy() {
    if !STATUS_HEALTHY.swap(true, Ordering::SeqCst) {
        flush_core_status_file();
    }
}

/// Signals to the launcher that the child ended intentionally (window close, Keeper relaunch,
/// or caught SIGTERM/SIGINT), clearing the unfinished-start count.
pub fn signal_core_closed() {
    if !STATUS_CLOSED.swap(true, Ordering::SeqCst) {
        flush_core_status_file();
    }
}

/// Writes a plain startup error from a child core so the launcher (never the child) can display
/// a native message box after the child exits immediately (D1).
pub fn write_child_startup_error(msg: &str) {
    if let Ok(path) = std::env::var("EVOLUTIO_STARTUP_ERROR_FILE")
        && !path.trim().is_empty()
    {
        let _ = atomic_write(Path::new(&path), msg.as_bytes());
    }
}

/// Strips `--recover` from CLI arguments so relaunches never pass `--recover` on (Decision C).
pub fn relaunch_args(raw_args: &[String]) -> Vec<String> {
    raw_args
        .iter()
        .filter(|a| a.as_str() != "--recover")
        .cloned()
        .collect()
}

pub fn alive_timeout() -> Duration {
    let secs = std::env::var("EVOLUTIO_CORE_ALIVE_TIMEOUT_SECS")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&n| n >= 1)
        .unwrap_or(DEFAULT_ALIVE_TIMEOUT_SECS);
    Duration::from_secs(secs)
}

pub fn healthy_duration() -> Duration {
    let secs = std::env::var("EVOLUTIO_CORE_HEALTHY_SECS")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&n| n >= 1)
        .unwrap_or(DEFAULT_HEALTHY_SECS);
    Duration::from_secs(secs)
}

#[derive(Debug, Default, Clone, Copy)]
struct CoreStatusProgress {
    ready: bool,
    healthy: bool,
    closed: bool,
}

fn read_core_status(path: &Path) -> CoreStatusProgress {
    let Ok(text) = fs::read_to_string(path) else {
        return CoreStatusProgress::default();
    };
    let mut progress = CoreStatusProgress::default();
    for tok in text.split_whitespace() {
        match tok {
            "ready" => progress.ready = true,
            "healthy" => progress.healthy = true,
            "closed" => progress.closed = true,
            _ => {}
        }
    }
    progress
}

/// Cleans up leftover `toolchain.staging-*` folders inside our locked `data_dir` and stale
/// `evolutio-cmd-*` folders in the system temp directory that are not in use by any running copy.
pub fn cleanup_stale_startup_dirs(data_dir: &Path) {
    // Left behind when Evolutio was closed during a rebuild.
    if let Ok(_no_build_running) = build_staging_mutex().try_lock() {
        let _ = fs::remove_dir_all(cores_dir(data_dir).join("staging"));
    }
    if let Ok(rd) = fs::read_dir(data_dir) {
        for entry in rd.flatten() {
            let name = entry.file_name();
            let s = name.to_string_lossy();
            if s.starts_with("toolchain.staging-") && entry.path().is_dir() {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }

    let tmp_root = std::env::temp_dir();
    if let Ok(rd) = fs::read_dir(&tmp_root) {
        let now = std::time::SystemTime::now();
        for entry in rd.flatten() {
            let name = entry.file_name();
            let s = name.to_string_lossy();
            if !s.starts_with("evolutio-cmd-") {
                continue;
            }
            let p = entry.path();
            if !p.is_dir() {
                continue;
            }
            let lock_path = tmp_root.join(format!("{s}.lock"));
            if lock_path.is_file() {
                if let Ok(f) = fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(&lock_path)
                    && f.try_lock().is_ok()
                {
                    let _ = f.unlock();
                    drop(f);
                    let _ = fs::remove_dir_all(&p);
                    let _ = fs::remove_file(&lock_path);
                }
            } else {
                // Legacy empty folder with no lock file: remove only if empty and older than 10 min.
                let is_empty = fs::read_dir(&p)
                    .map(|mut it| it.next().is_none())
                    .unwrap_or(false);
                let is_old = fs::metadata(&p)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| now.duration_since(t).ok())
                    .is_some_and(|age| age > Duration::from_secs(600));
                if is_empty && is_old {
                    let _ = fs::remove_dir_all(&p);
                }
            }
        }
    }
}

/// Self-launching supervisor.
///
/// - `--recover` ALWAYS runs the built-in program directly, never a rebuilt core.
/// - When already running as a launched child (`EVOLUTIO_CORE_CHILD=1`), starts a parent-death
///   guard so the child never outlives its launcher, and returns `None` to run this kernel.
/// - When `cores/current` is `builtin` (no rebuilt core active), returns `None` so the built-in
///   kernel runs directly in-process with zero extra child process.
/// - When `cores/current` names a rebuilt core, records an unfinished start atomically BEFORE
///   spawning the child, monitors the single `EVOLUTIO_CORE_STATUS_FILE` (`ready`, `healthy`,
///   `closed`), keeps immediate fallback before `ready`, and reverts after two unfinished starts
///   in a row while keeping the reverted core available for one-click restore in Keeper -> Core.
pub fn run_launcher_if_needed(data_dir: &Path, raw_args: &[String]) -> Option<i32> {
    if raw_args.iter().any(|a| a == "--recover") {
        // Recovery must never depend on a rebuilt core.
        return None;
    }

    if std::env::var_os("EVOLUTIO_CORE_CHILD").is_some() {
        spawn_parent_death_guard();
        return None;
    }

    let initial = load_core_state(data_dir);
    let my_hash = builtin_core_hash();
    let my_ver = env!("CARGO_PKG_VERSION").to_string();

    let Some(active_id) = initial.active.clone() else {
        if data_dir.join("lives.jsonl").is_file() {
            let _ = with_core_state_lock(data_dir, || {
                let mut cur = load_core_state(data_dir);
                if cur.active.is_some() {
                    return Ok(());
                }
                let changed = cur.installed_core_hash != my_hash
                    || cur.installed_app_version.as_deref() != Some(my_ver.as_str())
                    || cur.upgrade_notice.is_some();
                if changed {
                    cur.installed_core_hash = my_hash.clone();
                    cur.installed_app_version = Some(my_ver.clone());
                    cur.upgrade_notice = None;
                    save_core_state(data_dir, &cur)?;
                }
                Ok(())
            });
        }
        return None;
    };

    // Both the player (custom active core) and a newly installed release may have changed the core.
    // Keep the player's custom core running and record a one-time notice for Keeper -> Core.
    if let Some(ref new_hash) = my_hash {
        let _ = update_launcher_core_state(data_dir, &active_id, |st| {
            let origin = st.core_origins.get(&active_id).cloned();
            let prev_hash = origin
                .as_ref()
                .map(|o| o.base_core_hash.as_str())
                .or(st.installed_core_hash.as_deref());
            let prev_ver = origin
                .as_ref()
                .map(|o| o.base_app_version.clone())
                .or_else(|| st.installed_app_version.clone())
                .unwrap_or_else(|| "an earlier version".to_string());

            let release_core_changed = prev_hash.is_some_and(|h| !h.is_empty() && h != new_hash);
            if release_core_changed && !st.noticed_release_hashes.contains(new_hash) {
                st.upgrade_notice = Some(CoreUpgradeNotice {
                    new_version: my_ver.clone(),
                    new_core_hash: new_hash.clone(),
                    previous_version: prev_ver,
                });
                st.noticed_release_hashes.push(new_hash.clone());
                st.installed_core_hash = Some(new_hash.clone());
                st.installed_app_version = Some(my_ver.clone());
            } else if st.installed_core_hash.as_deref() != Some(new_hash.as_str())
                || st.installed_app_version.as_deref() != Some(my_ver.as_str())
            {
                st.installed_core_hash = Some(new_hash.clone());
                st.installed_app_version = Some(my_ver.clone());
            }
        });
    }

    run_launcher_loop(data_dir, raw_args)
}

/// How often (every 50 ms) a start looks again before it says "already open": a little longer than
/// a core takes to notice that its launcher is gone.
const LOCK_ATTEMPTS: u32 = 24;

/// Non-blocking check (with a brief grace window for a copy that is mid-exit) whether another
/// Evolutio process already holds `<data_dir>/.lock`. Called by the launcher before touching
/// `cores/state.json` so opening a second copy never counts as an unfinished start or reverts
/// an active rebuilt core (Decision D1).
fn is_data_dir_already_open(data_dir: &Path) -> bool {
    let lock_path = data_dir.join(".lock");
    if !lock_path.exists() {
        return false;
    }
    for attempt in 0..LOCK_ATTEMPTS {
        match fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&lock_path)
        {
            Ok(f) => match f.try_lock() {
                Ok(()) => {
                    let _ = f.unlock();
                    return false;
                }
                Err(_) => {
                    if attempt + 1 == LOCK_ATTEMPTS {
                        return true;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            },
            Err(_) => return false,
        }
    }
    true
}

/// Held by a launcher for as long as it looks after a rebuilt core, so two copies opened at the
/// same moment never both count a start or judge the same core. `Err` means another launcher has
/// it; `Ok(None)` means the lock file cannot be used here (a read-only disk, for instance).
fn hold_launcher_lock(cores: &Path) -> Result<Option<fs::File>, ()> {
    let Ok(file) = fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(cores.join(".launcher.lock"))
    else {
        return Ok(None);
    };
    for attempt in 0..LOCK_ATTEMPTS {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(50));
        }
        match file.try_lock() {
            Ok(()) => return Ok(Some(file)),
            Err(fs::TryLockError::WouldBlock) => {}
            Err(fs::TryLockError::Error(_)) => return Ok(None),
        }
    }
    Err(())
}

/// Runs the supervisor loop after a rebuilt core is active (either at startup or after an
/// in-process kernel requests relaunch via `relaunch_requested`).
/// Returns `None` if fallback reverted all the way back to the built-in kernel so the caller
/// can run the built-in kernel directly in-process.
pub fn run_launcher_loop(data_dir: &Path, raw_args: &[String]) -> Option<i32> {
    let timeout = alive_timeout();
    let cores = cores_dir(data_dir);
    let _ = fs::create_dir_all(&cores);
    let mut launch_args = relaunch_args(raw_args);
    let is_serve_mode = launch_args.iter().any(|a| a == "serve");
    let launcher_lock = hold_launcher_lock(&cores);

    loop {
        if launcher_lock.is_err() || is_data_dir_already_open(data_dir) {
            let msg = "Evolutio is already open for this world folder. Close the other Evolutio window before starting another one.";
            eprintln!("Evolutio could not start: {msg}");
            drop(launcher_lock);
            if !is_serve_mode {
                crate::window::show_startup_error("Evolutio could not start", msg);
            }
            return Some(ALREADY_OPEN_EXIT_CODE);
        }

        // At log-out the launcher is ended before it can read the last word of its core. If the
        // window loop had said `closed` by then, that start was a clean one.
        let status_file = cores.join(".status");
        let err_file = cores.join(".error");
        if read_core_status(&status_file).closed
            && let Some(id) = load_core_state(data_dir).active
        {
            let _ = update_launcher_core_state(data_dir, &id, |s| {
                s.failures = 0;
                s.unproven = false;
            });
        }
        let _ = fs::remove_file(&status_file);
        let _ = fs::remove_file(&err_file);

        let state = load_core_state(data_dir);
        let Some(active_id) = state.active.clone() else {
            // Reverted to built-in core: run in-process!
            return None;
        };

        let bin_path = core_binary_path(data_dir, &active_id);
        let bin_exists = bin_path.is_file();
        if state.failures >= 2 || !bin_exists {
            let notice = if !bin_exists {
                "Your own core could not be found, so Evolutio switched back to the last one that worked.".to_string()
            } else {
                "Your own core closed unexpectedly twice, so Evolutio switched back to the last one that worked. To try yours again, open Core.".to_string()
            };
            tracing::warn!(
                bad_core = %active_id,
                "Skipping rebuilt core after two unfinished starts (or missing binary) and falling back"
            );
            if !fall_back_from(data_dir, &active_id, bin_exists, &notice) {
                return None;
            }
            continue;
        }

        // Decision A (B1): Record the unfinished start on disk BEFORE spawning the child,
        // using our fresh-reload launcher helper (B2).
        let mut recorded_failures: u32 = 0;
        let counted = update_launcher_core_state(data_dir, &active_id, |s| {
            s.failures = s.failures.saturating_add(1);
            recorded_failures = s.failures;
        });
        if let Err(e) = counted {
            // Without the count a broken core could come back for ever, and the core could not
            // tell the launcher that it works either.
            tracing::warn!(
                "Could not record the start of {active_id} ({e}); using the built-in core."
            );
            let notice = "Evolutio could not write to its folder, so it opened with the core it came with. Your disk may be full. Free up some space and open Evolutio again to get your own core back.";
            *UNSAVED_NOTICE.lock().unwrap() = Some(notice.to_string());
            return None;
        }

        let mut cmd = Command::new(&bin_path);
        cmd.args(&launch_args)
            .env("EVOLUTIO_CORE_CHILD", "1")
            .env("EVOLUTIO_LAUNCHER_PID", std::process::id().to_string())
            .env("EVOLUTIO_CORE_STATUS_FILE", &status_file)
            .env("EVOLUTIO_STARTUP_ERROR_FILE", &err_file)
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit());

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let _ = fs::remove_file(&status_file);
                let _ = fs::remove_file(&err_file);
                let notice = "Your own core could not start, so Evolutio switched back to the last one that worked. To try yours again, open Core.".to_string();
                tracing::warn!("Could not start rebuilt core {active_id}: {e}; reverting.");
                if !fall_back_from(data_dir, &active_id, true, &notice) {
                    return None;
                }
                continue;
            }
        };

        // Wait up to `timeout` (default 20s) for the child to write `ready` to its status file.
        let deadline = Instant::now() + timeout;
        let mut became_ready = false;
        let mut early_exit: Option<i32> = None;

        loop {
            let progress = read_core_status(&status_file);
            if progress.ready {
                became_ready = true;
                break;
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    // One final check in case ready was written right before exit.
                    if read_core_status(&status_file).ready {
                        became_ready = true;
                    } else {
                        early_exit = Some(status.code().unwrap_or(1));
                    }
                    break;
                }
                Ok(None) => {}
                Err(_) => {
                    early_exit = Some(1);
                    break;
                }
            }
            if Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }

        if became_ready {
            let mut cleared_this_run = false;
            let mut closed_at: Option<Instant> = None;

            let exit_status = loop {
                let progress = read_core_status(&status_file);
                // A core that says `closed` but stays would keep the world folder locked, and no
                // later start could get in. Ending it here leaves the start counted as unfinished.
                if progress.closed
                    && closed_at.get_or_insert_with(Instant::now).elapsed() > CLOSING_LIMIT
                {
                    tracing::warn!(
                        "Rebuilt core {active_id} did not end after closing; ending it."
                    );
                    let _ = child.kill();
                    closed_at = Some(Instant::now());
                }
                if progress.healthy && !cleared_this_run {
                    cleared_this_run = true;
                    let _ = update_launcher_core_state(data_dir, &active_id, |s| {
                        s.failures = 0;
                        s.unproven = false;
                    });
                }
                match child.try_wait() {
                    Ok(Some(st)) => break Ok(st),
                    Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                    Err(e) => break Err(e),
                }
            };

            let final_progress = read_core_status(&status_file);
            let child_err = fs::read_to_string(&err_file)
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let _ = fs::remove_file(&status_file);
            let _ = fs::remove_file(&err_file);

            let exit_code = match exit_status {
                Ok(st) => st.code().unwrap_or(1),
                Err(_) => 1,
            };

            if exit_code == RELAUNCH_EXIT_CODE {
                // Switching cores resets the count itself. If the same core is still active, this
                // start stays counted, so a core that keeps asking to be restarted is replaced.
                tracing::info!("Relaunching into updated core...");
                launch_args = relaunch_args(&launch_args);
                continue;
            }

            if exit_code == ALREADY_OPEN_EXIT_CODE {
                if !cleared_this_run {
                    let _ = update_launcher_core_state(data_dir, &active_id, |s| {
                        s.failures = s.failures.saturating_sub(1);
                    });
                }
                drop(launcher_lock);
                if !is_serve_mode {
                    let msg = child_err
                        .unwrap_or_else(|| "Evolutio is already open for this data folder.".into());
                    crate::window::show_startup_error("Evolutio", &msg);
                }
                return Some(ALREADY_OPEN_EXIT_CODE);
            }

            // `closed` counts only from a core that then ended by itself, without an error.
            if final_progress.healthy || (final_progress.closed && exit_code == 0) {
                if !cleared_this_run {
                    let _ = update_launcher_core_state(data_dir, &active_id, |s| {
                        s.failures = 0;
                        s.unproven = false;
                    });
                }
                return Some(exit_code);
            }

            // Decision A (B1): Child exited (even with exit code 0!) without `healthy` or `closed`.
            // The unfinished-start count was already incremented before spawn; at two in a row,
            // switch back to the previous/built-in core immediately so the next start is clean.
            if recorded_failures >= 2 {
                let notice = "Your own core closed unexpectedly twice, so Evolutio switched back to the last one that worked. To try yours again, open Core.".to_string();
                let reverted = update_launcher_core_state(data_dir, &active_id, |s| {
                    if s.failures >= 2 {
                        let bad = s.active.take();
                        s.active = s.previous.take();
                        s.last_reverted_core = bad;
                        s.failures = 0;
                        s.unproven = false;
                        s.fallback_notice = Some(notice.clone());
                    }
                })
                .unwrap_or(false);
                if reverted {
                    tracing::warn!(
                        "Rebuilt core {active_id} had two unfinished starts in a row (exit {exit_code}); reverted."
                    );
                    eprintln!("Evolutio: {notice}");
                }
            } else {
                tracing::warn!(
                    "Rebuilt core {active_id} ended without reaching healthy or closed (exit {exit_code}, unfinished starts: {recorded_failures}/2)."
                );
            }
            return Some(exit_code);
        }

        // Did NOT reach `ready`: either crashed early, already-open, or hung past alive timeout.
        let child_err = fs::read_to_string(&err_file)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let _ = fs::remove_file(&status_file);
        let _ = fs::remove_file(&err_file);

        if early_exit == Some(ALREADY_OPEN_EXIT_CODE) {
            // Undo the pre-start count; another copy already holds the lock (B1 + D1).
            let _ = update_launcher_core_state(data_dir, &active_id, |s| {
                s.failures = s.failures.saturating_sub(1);
            });
            drop(launcher_lock);
            if !is_serve_mode {
                let msg = child_err
                    .unwrap_or_else(|| "Evolutio is already open for this data folder.".into());
                crate::window::show_startup_error("Evolutio", &msg);
            }
            return Some(ALREADY_OPEN_EXIT_CODE);
        }

        if early_exit == Some(RELAUNCH_EXIT_CODE) {
            // The start still counts as unfinished: a core that only ever asks to be restarted
            // must not go round forever.
            launch_args = relaunch_args(&launch_args);
            continue;
        }

        if early_exit.is_none() {
            let _ = child.kill();
            let _ = child.wait();
            let notice = format!(
                "Your own core did not answer within {} seconds, so Evolutio switched back to the last one that worked. To try yours again, open Core.",
                timeout.as_secs()
            );
            tracing::warn!(
                "Rebuilt core {active_id} did not become ready within {}s; reverting.",
                timeout.as_secs()
            );
            if !fall_back_from(data_dir, &active_id, true, &notice) {
                return None;
            }
            continue;
        }

        let code = early_exit.unwrap_or(1);
        let notice = "Your own core stopped while starting, so Evolutio switched back to the last one that worked. To try yours again, open Core.".to_string();
        tracing::warn!("Rebuilt core {active_id} exited before ready (code {code}); reverting.");
        if !fall_back_from(data_dir, &active_id, true, &notice) {
            return None;
        }
    }
}

fn spawn_parent_death_guard() {
    #[cfg(unix)]
    {
        let Ok(expected) = std::env::var("EVOLUTIO_LAUNCHER_PID")
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .ok_or(())
        else {
            return;
        };
        let _ = std::thread::Builder::new()
            .name("evolutio-parent-guard".to_string())
            .spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_millis(150));
                    if std::os::unix::process::parent_id() != expected {
                        // At log-out both are asked to end at once: leave the window loop a moment
                        // to say `closed`.
                        std::thread::sleep(Duration::from_millis(400));
                        std::process::exit(0);
                    }
                }
            });
    }
}

/// Classifies changes under `core/` between `baseline_tree` and `candidate_tree`.
pub fn classify_core_changes(
    baseline_tree: &BTreeMap<String, String>,
    candidate_tree: &BTreeMap<String, String>,
) -> Option<(CoreBuildKind, Vec<String>)> {
    let mut core_files: Vec<String> = changed_prefixes(baseline_tree, candidate_tree)
        .into_iter()
        .filter(|p| p.starts_with("core/"))
        .collect();
    core_files.sort();
    if core_files.is_empty() {
        return None;
    }
    let touches_kernel = core_files
        .iter()
        .any(|p| p.starts_with("core/kernel/") || p == "core/Cargo.toml" || p == "core/Cargo.lock");
    let kind = if touches_kernel {
        CoreBuildKind::Kernel
    } else {
        CoreBuildKind::Engine
    };
    Some((kind, core_files))
}

pub fn plain_core_change_summary(kind: CoreBuildKind, files: &[String]) -> String {
    describe_core_permission_details(kind, files, &[]).0
}

/// Builds the truthful plain-language summary and explicit risk warnings for a core rebuild
/// permission request, naming build scripts, dependency changes, and code from a shared seed.
pub fn describe_core_permission_details(
    kind: CoreBuildKind,
    files: &[String],
    seed_core_files: &[String],
) -> (String, Vec<String>) {
    let n = files.len();
    let noun = if n == 1 { "file" } else { "files" };
    let mut summary = match kind {
        CoreBuildKind::Engine => format!(
            "The mind wants to rebuild the simulation engine ({n} {noun} different from the last approved core). The game will keep running without restarting."
        ),
        CoreBuildKind::Kernel => format!(
            "The mind wants to rebuild Evolutio's own core ({n} {noun} different from the last approved core). If it passes its self-test, Evolutio will switch to it and fall back automatically if it does not start cleanly."
        ),
    };

    let build_scripts: Vec<&str> = files
        .iter()
        .map(String::as_str)
        .filter(|p| p.ends_with("/build.rs") || *p == "build.rs")
        .collect();
    let dep_files: Vec<&str> = files
        .iter()
        .map(String::as_str)
        .filter(|p| {
            p.ends_with("/Cargo.toml")
                || *p == "core/Cargo.toml"
                || p.ends_with("/Cargo.lock")
                || *p == "core/Cargo.lock"
        })
        .collect();
    let seed_set: BTreeSet<&str> = seed_core_files.iter().map(String::as_str).collect();
    let from_seed: Vec<&str> = files
        .iter()
        .map(String::as_str)
        .filter(|p| seed_set.contains(*p))
        .collect();

    // Decision D2: Every core rebuild compiles and runs native code (build scripts, custom
    // `build = ...`, proc-macros, or kernel code), so ALWAYS show the plain native-code warning.
    let mut warnings = vec![
        "Rebuilding Rust code compiles and runs native code that can do anything on your computer."
            .to_string(),
    ];
    if !build_scripts.is_empty() {
        warnings.push(format!(
            "Includes a Rust build script ({}) that runs native code on your computer during compilation. It can also read files that are not listed here and build them in, now and in later rebuilds.",
            build_scripts.join(", ")
        ));
    }
    if !dep_files.is_empty() {
        warnings.push(format!(
            "Changes Rust dependencies or build configuration ({}).",
            dep_files.join(", ")
        ));
    }
    if !from_seed.is_empty() {
        warnings.push(format!(
            "Includes Rust code that came from a shared seed ({}).",
            from_seed.join(", ")
        ));
    }
    if !warnings.is_empty() {
        summary.push(' ');
        summary.push_str(&warnings.join(" "));
    }
    (summary, warnings)
}

/// Finds a working Rust toolchain: a complete, runnable private `<data>/toolchain` first,
/// falling back to system `cargo` if the private folder is missing or was interrupted mid-install.
pub fn detect_toolchain(data_dir: &Path) -> ToolchainInfo {
    let private_root = data_dir.join("toolchain");
    let cargo_name = if cfg!(windows) { "cargo.exe" } else { "cargo" };
    let private_cargo = private_root.join("cargo").join("bin").join(cargo_name);
    let private_rustup = private_root.join("rustup");
    let private_cargo_home = private_root.join("cargo");

    let private_ok = private_cargo.is_file()
        && probe_rustc_sysroot(
            &private_cargo,
            Some(&private_rustup),
            Some(&private_cargo_home),
        )
        .is_some();

    let (cargo_path, source, rustup_home, cargo_home) = if private_ok {
        (
            Some(private_cargo),
            "private".to_string(),
            Some(private_rustup),
            Some(private_cargo_home),
        )
    } else if let Some(found) = find_system_cargo() {
        (Some(found), "system".to_string(), None, None)
    } else {
        (None, "missing".to_string(), None, None)
    };

    let has_wasm_target = cargo_path.as_ref().is_some_and(|c| {
        check_wasm_target_installed(c, rustup_home.as_deref(), cargo_home.as_deref())
    });

    ToolchainInfo {
        available: cargo_path.is_some(),
        source,
        cargo_path: cargo_path
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default(),
        has_wasm_target,
        private_dir: private_root.to_string_lossy().into_owned(),
    }
}

/// Checks everything required for engine-only (`core/vita`) and full kernel (`core/kernel`)
/// rebuilds BEFORE starting any build, producing plain-language guidance for both the player
/// and the AI mind.
pub fn detect_build_capabilities(data_dir: &Path) -> BuildCapabilities {
    let tc = detect_toolchain(data_dir);
    let mut missing_engine = Vec::new();
    if !tc.available {
        missing_engine
            .push("Rust compiler (about 200 MB private download in Keeper -> Core)".to_string());
    } else if !tc.has_wasm_target {
        missing_engine.push("Rust WebAssembly target (wasm32-unknown-unknown)".to_string());
    }
    let can_build_engine = missing_engine.is_empty();

    let (mut missing_kernel, kernel_install_size, kernel_install_hint) =
        detect_platform_kernel_prereqs();
    if !tc.available {
        missing_kernel.insert(0, "Rust compiler".to_string());
    }
    let can_build_kernel = missing_kernel.is_empty();

    let player_summary = if can_build_engine && can_build_kernel {
        "This computer has everything needed to rebuild both the simulation engine and Evolutio's core."
            .to_string()
    } else if can_build_engine && !can_build_kernel {
        let missing_list = missing_kernel.join(", ");
        format!(
            "Simulation engine rebuilds work now (they need only Rust), and normal wishes always work. Rebuilding Evolutio's own core needs extra system build tools that are missing here: {missing_list} ({kernel_install_size}). {kernel_install_hint}"
        )
    } else if !can_build_engine && can_build_kernel {
        "Normal wishes always work without Rust. To rebuild the simulation engine or core, download Evolutio's private Rust toolchain below (about 200 MB); your system build tools are already ready."
            .to_string()
    } else {
        let missing_list = missing_kernel.join(", ");
        format!(
            "Normal wishes always work without extra tools. Engine-only simulation rebuilds need only Evolutio's private Rust toolchain (about 200 MB below). Full core rebuilds also need system build tools ({missing_list}; {kernel_install_size}). {kernel_install_hint}"
        )
    };

    let mind_summary = if can_build_engine && can_build_kernel {
        "Core rebuild capabilities: both simulation engine (core/vita) and full kernel (core/kernel) rebuilds are available on this computer (with player permission in Keeper -> Core).".to_string()
    } else if can_build_engine && !can_build_kernel {
        let missing_list = missing_kernel.join(", ");
        format!(
            "Core rebuild capabilities: simulation engine rebuilds (core/vita) ARE available (with player permission). Full kernel rebuilds (core/kernel) are NOT available on this computer because {missing_list} is not installed ({kernel_install_size}). Do not edit core/kernel or promise kernel changes; fulfill wishes using game/ files or core/vita instead."
        )
    } else if !can_build_engine && !can_build_kernel {
        let missing_list = missing_kernel.join(", ");
        format!(
            "Core rebuild capabilities: Rust is not installed yet (the player can download a private ~200 MB toolchain in Keeper -> Core for core/vita engine changes). Full kernel rebuilds (core/kernel) are NOT available on this computer because {missing_list} is not installed ({kernel_install_size}). Do not promise core/kernel rebuilds; prefer game/ files."
        )
    } else {
        "Core rebuild capabilities: Rust is not installed yet (the player can download a private ~200 MB toolchain in Keeper -> Core if a wish truly needs core/vita or core/kernel). Prefer game/ files unless a core change is genuinely needed.".to_string()
    };

    BuildCapabilities {
        can_build_engine,
        can_build_kernel,
        missing_engine,
        missing_kernel,
        kernel_install_size,
        kernel_install_hint,
        player_summary,
        mind_summary,
    }
}

fn detect_platform_kernel_prereqs() -> (Vec<String>, String, String) {
    let force_missing = std::env::var("EVOLUTIO_FORCE_MISSING_KERNEL_TOOLS")
        .ok()
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));

    #[cfg(target_os = "linux")]
    {
        let mut missing = Vec::new();
        let has_cc = !force_missing
            && (find_on_path("cc").is_some()
                || find_on_path("gcc").is_some()
                || find_on_path("clang").is_some());
        if !has_cc {
            missing.push("C compiler and linker (cc/gcc/clang)".to_string());
        }
        let has_pkg_config = !force_missing && find_on_path("pkg-config").is_some();
        if !has_pkg_config {
            missing.push("pkg-config".to_string());
            missing.push("GTK 3 development headers (gtk+-3.0)".to_string());
            missing.push("WebKitGTK 4.1 development headers (webkit2gtk-4.1)".to_string());
        } else {
            let has_gtk = Command::new("pkg-config")
                .args(["--exists", "gtk+-3.0"])
                .status()
                .is_ok_and(|s| s.success());
            if !has_gtk {
                missing.push("GTK 3 development headers (gtk+-3.0)".to_string());
            }
            let has_webkit = Command::new("pkg-config")
                .args(["--exists", "webkit2gtk-4.1"])
                .status()
                .is_ok_and(|s| s.success());
            if !has_webkit {
                missing.push("WebKitGTK 4.1 development headers (webkit2gtk-4.1)".to_string());
            }
        }
        (
            missing,
            "about 150-250 MB".to_string(),
            "Install on Debian/Ubuntu: sudo apt install build-essential pkg-config libgtk-3-dev libwebkit2gtk-4.1-dev (Fedora: gcc pkgconf-pkg-config gtk3-devel webkit2gtk4.1-devel; Arch: base-devel gtk3 webkit2gtk-4.1).".to_string(),
        )
    }

    #[cfg(target_os = "macos")]
    {
        let mut missing = Vec::new();
        let has_clt = !force_missing
            && Command::new("xcode-select")
                .arg("-p")
                .status()
                .is_ok_and(|s| s.success())
            && Command::new("xcrun")
                .args(["--find", "clang"])
                .status()
                .is_ok_and(|s| s.success());
        if !has_clt {
            missing.push("Apple Command Line Tools (clang and macOS SDK)".to_string());
        }
        (
            missing,
            "about 700 MB".to_string(),
            "Install by running: xcode-select --install".to_string(),
        )
    }

    #[cfg(target_os = "windows")]
    {
        let mut missing = Vec::new();
        let has_msvc = !force_missing && detect_windows_msvc_linker();
        if !has_msvc {
            missing.push("Microsoft C++ Build Tools (link.exe and Windows SDK)".to_string());
        }
        (
            missing,
            "about 3-6 GB".to_string(),
            "Install Visual Studio Build Tools with the \"Desktop development with C++\" workload."
                .to_string(),
        )
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = force_missing;
        (
            vec!["system C compiler and native window headers".to_string()],
            "varies by platform".to_string(),
            "Install your system C compiler and native window development packages.".to_string(),
        )
    }
}

#[cfg(target_os = "windows")]
fn detect_windows_msvc_linker() -> bool {
    if find_on_path("link").is_some() {
        return true;
    }
    let vswhere =
        PathBuf::from(r"C:\Program Files (x86)\Microsoft Visual Studio\Installer\vswhere.exe");
    if vswhere.is_file() {
        if let Ok(out) = Command::new(vswhere)
            .args([
                "-latest",
                "-products",
                "*",
                "-requires",
                "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
                "-property",
                "installationPath",
            ])
            .output()
        {
            if out.status.success() && !String::from_utf8_lossy(&out.stdout).trim().is_empty() {
                return true;
            }
        }
    }
    false
}

fn find_system_cargo() -> Option<PathBuf> {
    if let Ok(env_cargo) = std::env::var("CARGO") {
        let p = PathBuf::from(env_cargo.trim());
        if p.is_file() {
            return Some(p);
        }
    }
    if let Some(p) = find_on_path("cargo") {
        return Some(p);
    }
    if let Some(home) = dirs::home_dir() {
        let exe = if cfg!(windows) { "cargo.exe" } else { "cargo" };
        for cand in [
            home.join(".cargo").join("bin").join(exe),
            home.join(".local")
                .join("share")
                .join("mise")
                .join("shims")
                .join(exe),
        ] {
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

/// Runs a small program that prints one line. `None` if it fails or takes longer than `limit`:
/// a broken Rust installation must not leave a wish waiting for ever.
fn first_line_within(mut cmd: Command, limit: Duration) -> Option<String> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    if !status.success() {
        return None;
    }
    let mut line = String::new();
    let out = child.stdout.take()?;
    std::io::BufRead::read_line(&mut std::io::BufReader::new(out), &mut line).ok()?;
    Some(line.trim().to_string())
}

fn probe_rustc_sysroot(
    cargo_path: &Path,
    rustup_home: Option<&Path>,
    cargo_home: Option<&Path>,
) -> Option<PathBuf> {
    let rustc_name = if cfg!(windows) { "rustc.exe" } else { "rustc" };
    let rustc = cargo_path
        .parent()
        .map(|d| d.join(rustc_name))
        .filter(|p| p.is_file())
        .or_else(|| {
            if rustup_home.is_some() {
                None
            } else {
                find_on_path("rustc")
            }
        })?;

    let mut cmd = Command::new(&rustc);
    cmd.args(["--print", "sysroot"]);
    if let Some(rh) = rustup_home {
        cmd.env("RUSTUP_HOME", rh)
            .env("RUSTUP_TOOLCHAIN", RUST_TOOLCHAIN_VERSION);
    }
    if let Some(ch) = cargo_home {
        cmd.env("CARGO_HOME", ch);
    }
    cmd.env_remove("RUSTC");
    let sysroot = first_line_within(cmd, Duration::from_secs(20))?;
    if sysroot.is_empty() {
        None
    } else {
        Some(PathBuf::from(sysroot))
    }
}

fn check_wasm_target_installed(
    cargo_path: &Path,
    rustup_home: Option<&Path>,
    cargo_home: Option<&Path>,
) -> bool {
    let Some(sysroot) = probe_rustc_sysroot(cargo_path, rustup_home, cargo_home) else {
        return false;
    };
    sysroot
        .join("lib")
        .join("rustlib")
        .join("wasm32-unknown-unknown")
        .is_dir()
}

/// Privately downloads pinned `rustup-init` (`RUSTUP_VERSION`), verifies its SHA-256 checksum
/// before executing it, installs into a temporary sibling staging folder, verifies the installed
/// toolchain works, and atomically renames it into `<data>/toolchain/` so an interrupted install
/// can never leave broken proxies behind.
pub async fn install_private_toolchain(
    client: &reqwest::Client,
    data_dir: &Path,
    cancel: CancellationToken,
) -> Result<ToolchainInfo, String> {
    let (triple, expected_sha256) = host_rustup_spec().ok_or_else(|| {
        "Automatic toolchain download is not available for this system.".to_string()
    })?;
    let bin_name = if cfg!(windows) {
        "rustup-init.exe"
    } else {
        "rustup-init"
    };
    let base_url = std::env::var("EVOLUTIO_RUSTUP_ARCHIVE_BASE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "https://static.rust-lang.org/rustup/archive".to_string());
    let url = format!(
        "{}/{RUSTUP_VERSION}/{triple}/{bin_name}",
        base_url.trim_end_matches('/')
    );
    let private_root = data_dir.join("toolchain");
    let staging_root = data_dir.join(format!("toolchain.staging-{}", random_hex(5)));
    let rustup_home = staging_root.join("rustup");
    let cargo_home = staging_root.join("cargo");
    fs::create_dir_all(&staging_root)
        .map_err(|e| format!("create toolchain staging folder: {e}"))?;

    let init_path = staging_root.join(bin_name);
    let resp = tokio::select! {
        _ = cancel.cancelled() => {
            let _ = fs::remove_dir_all(&staging_root);
            return Err("Stopped.".to_string());
        }
        r = client.get(&url).timeout(Duration::from_secs(120)).send() => {
            match r {
                Ok(v) => v,
                Err(_) => {
                    let _ = fs::remove_dir_all(&staging_root);
                    return Err("Could not download the Rust toolchain installer. Check your internet connection.".to_string());
                }
            }
        }
    };
    if !resp.status().is_success() {
        let code = resp.status().as_u16();
        let _ = fs::remove_dir_all(&staging_root);
        return Err(format!(
            "Could not download the Rust toolchain installer (status {code})."
        ));
    }

    let mut stream = resp.bytes_stream();
    let mut bytes = Vec::new();
    const MAX_RUSTUP_INIT_BYTES: usize = 64 * 1024 * 1024;
    loop {
        let next = tokio::select! {
            _ = cancel.cancelled() => {
                let _ = fs::remove_dir_all(&staging_root);
                return Err("Stopped.".to_string());
            }
            chunk = stream.next() => chunk,
        };
        let Some(chunk_res) = next else {
            break;
        };
        let Ok(chunk) = chunk_res else {
            let _ = fs::remove_dir_all(&staging_root);
            return Err("Download of the Rust toolchain installer was interrupted.".to_string());
        };
        if bytes.len().saturating_add(chunk.len()) > MAX_RUSTUP_INIT_BYTES {
            let _ = fs::remove_dir_all(&staging_root);
            return Err(
                "The downloaded Rust toolchain installer was unexpectedly large.".to_string(),
            );
        }
        bytes.extend_from_slice(&chunk);
    }

    let actual_sha256 = sha256_hex(&bytes);
    if !actual_sha256.eq_ignore_ascii_case(expected_sha256) {
        let _ = fs::remove_dir_all(&staging_root);
        return Err(
            "The downloaded Rust toolchain installer failed its SHA-256 checksum check and was not run."
                .to_string(),
        );
    }

    if let Err(e) = atomic_write(&init_path, &bytes) {
        let _ = fs::remove_dir_all(&staging_root);
        return Err(e);
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(e) = fs::set_permissions(&init_path, fs::Permissions::from_mode(0o755)) {
            let _ = fs::remove_dir_all(&staging_root);
            return Err(format!("chmod rustup-init: {e}"));
        }
    }

    let mut cmd = tokio::process::Command::new(&init_path);
    cmd.args([
        "-y",
        "--no-modify-path",
        "--profile",
        "minimal",
        "--default-toolchain",
        RUST_TOOLCHAIN_VERSION,
        "--target",
        "wasm32-unknown-unknown",
    ])
    .env("RUSTUP_HOME", &rustup_home)
    .env("CARGO_HOME", &cargo_home)
    .env_remove("RUSTUP_TOOLCHAIN")
    .env_remove("RUSTC")
    .env_remove("CARGO")
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .kill_on_drop(true);

    let output = tokio::select! {
        _ = cancel.cancelled() => {
            let _ = fs::remove_dir_all(&staging_root);
            return Err("Stopped.".to_string());
        }
        out = cmd.output() => match out {
            Ok(v) => v,
            Err(e) => {
                let _ = fs::remove_dir_all(&staging_root);
                return Err(format!("Could not run rustup-init: {e}"));
            }
        }
    };
    let _ = fs::remove_file(&init_path);
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let _ = fs::remove_dir_all(&staging_root);
        return Err(format!(
            "Private Rust toolchain install failed: {}",
            trim_compiler_errors(&stderr, 1024)
        ));
    }

    // Verify the staged toolchain actually works before replacing `<data>/toolchain`.
    let cargo_name = if cfg!(windows) { "cargo.exe" } else { "cargo" };
    let staged_cargo = cargo_home.join("bin").join(cargo_name);
    if !check_wasm_target_installed(&staged_cargo, Some(&rustup_home), Some(&cargo_home)) {
        let _ = fs::remove_dir_all(&staging_root);
        return Err(
            "Private Rust toolchain finished installing, but WebAssembly support could not be verified."
                .to_string(),
        );
    }

    let backup_root = data_dir.join(format!("toolchain.old-{}", random_hex(5)));
    let had_old = private_root.exists();
    if had_old && let Err(e) = fs::rename(&private_root, &backup_root) {
        let _ = fs::remove_dir_all(&staging_root);
        return Err(format!("Could not replace old toolchain folder: {e}"));
    }
    if let Err(e) = fs::rename(&staging_root, &private_root) {
        if had_old {
            let _ = fs::rename(&backup_root, &private_root);
        }
        let _ = fs::remove_dir_all(&staging_root);
        return Err(format!("Could not activate private toolchain folder: {e}"));
    }
    if had_old {
        let _ = fs::remove_dir_all(&backup_root);
    }

    Ok(detect_toolchain(data_dir))
}

/// Pinned `rustup` 1.29.4 host triples and their official SHA-256 digests from static.rust-lang.org.
pub fn host_rustup_spec() -> Option<(&'static str, &'static str)> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some((
            "x86_64-unknown-linux-gnu",
            "dd881cd289f588cae10e098b675fe77e2dc66cba7246a2ef2381f33a0f363c13",
        )),
        ("linux", "aarch64") => Some((
            "aarch64-unknown-linux-gnu",
            "62688ed6e38d7331725d3d7d6029811188350be85d74f07f6edf22929a8a9125",
        )),
        ("macos", "aarch64") => Some((
            "aarch64-apple-darwin",
            "217d1f3386b158fa54c14e234bf59b060abfb955d511e2603e94ace0467796f8",
        )),
        ("macos", "x86_64") => Some((
            "x86_64-apple-darwin",
            "f97e49b1b02ec47930267463c8f1167971e1cef8b664ef98eabb891cdd420d40",
        )),
        ("windows", "x86_64") => Some((
            "x86_64-pc-windows-msvc",
            "0dc87b5146cae6cc2f7dd73ba0c44d5937cdbb50b3937d6a5bb3b9a8f303876b",
        )),
        ("windows", "aarch64") => Some((
            "aarch64-pc-windows-msvc",
            "0d1c9c7694cc96d5d578fbc014b0dad3ee9672759a8647e2db36198ba9fa8297",
        )),
        _ => None,
    }
}

/// Builds the simulation wasm engine (and, when `CoreBuildKind::Kernel`, the kernel binary + `--self-test`).
pub async fn run_core_build(
    data_dir: &Path,
    candidate_dir: &Path,
    kind: CoreBuildKind,
    also_build_engine: bool,
    cancel: CancellationToken,
) -> Result<CoreBuildArtifact, String> {
    run_core_build_verified(
        data_dir,
        candidate_dir,
        kind,
        also_build_engine,
        None,
        cancel,
    )
    .await
}

/// Builds the simulation wasm engine / kernel after staging ONLY shipped `genome/` files and
/// verifying that every staged `core/` file matches `expected_core_hashes` (Decision D2).
pub async fn run_core_build_verified(
    data_dir: &Path,
    candidate_dir: &Path,
    kind: CoreBuildKind,
    also_build_engine: bool,
    expected_core_hashes: Option<&BTreeMap<String, String>>,
    cancel: CancellationToken,
) -> Result<CoreBuildArtifact, String> {
    let tc = detect_toolchain(data_dir);
    let caps = detect_build_capabilities(data_dir);
    if !tc.available {
        return Err(
            "No Rust compiler was found on this computer. Normal wishes still work, and you can download a private Rust toolchain (~200 MB) in Keeper -> Core for simulation engine rebuilds."
                .to_string(),
        );
    }

    let need_wasm = kind == CoreBuildKind::Engine || also_build_engine;
    if need_wasm && !tc.has_wasm_target {
        return Err(
            "The Rust toolchain is missing the WebAssembly target (wasm32-unknown-unknown). Open Keeper -> Core to install a private toolchain."
                .to_string(),
        );
    }

    if kind == CoreBuildKind::Kernel && !caps.can_build_kernel {
        return Err(caps.player_summary);
    }

    let _build_lock = tokio::select! {
        _ = cancel.cancelled() => return Err("Stopped.".to_string()),
        g = build_staging_mutex().lock() => g,
    };

    // Use a stable staging path so `CARGO_ENCODED_RUSTFLAGS` stays identical across rebuilds,
    // allowing Cargo to reuse cached third-party crates while still stripping all local paths.
    let staging = cores_dir(data_dir).join("staging");
    let content_hash = prepare_workspace_staging(candidate_dir, &staging, expected_core_hashes)?;

    let target_dir = std::env::var("EVOLUTIO_CORE_TARGET_DIR")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| cores_dir(data_dir).join("target"));

    let res = run_core_build_in_staging(
        data_dir,
        candidate_dir,
        &staging,
        &target_dir,
        &content_hash,
        &tc,
        kind,
        need_wasm,
        cancel,
    )
    .await;

    let _ = fs::remove_dir_all(&staging);
    res
}

#[allow(clippy::too_many_arguments)]
async fn run_core_build_in_staging(
    data_dir: &Path,
    candidate_dir: &Path,
    staging: &Path,
    target_dir: &Path,
    content_hash: &str,
    tc: &ToolchainInfo,
    kind: CoreBuildKind,
    need_wasm: bool,
    cancel: CancellationToken,
) -> Result<CoreBuildArtifact, String> {
    if need_wasm {
        invalidate_workspace_crate_cache(
            &target_dir.join("wasm32-unknown-unknown").join("release"),
            "vita",
        );
        let wasm_args = [
            "build",
            "-p",
            "vita",
            "--target",
            "wasm32-unknown-unknown",
            "--release",
        ];
        run_cargo(
            staging,
            target_dir,
            data_dir,
            content_hash,
            tc,
            &wasm_args,
            &cancel,
        )
        .await?;

        let wasm_src = target_dir
            .join("wasm32-unknown-unknown")
            .join("release")
            .join("vita.wasm");
        if !wasm_src.is_file() {
            return Err(
                "The simulation engine build finished without producing vita.wasm.".to_string(),
            );
        }
        let wasm_bytes =
            fs::read(&wasm_src).map_err(|e| format!("Failed reading built vita.wasm: {e}"))?;
        atomic_write(&candidate_dir.join("engine/vita.wasm"), &wasm_bytes)?;
        // Also update staged genome/engine/vita.wasm if we are about to embed it into a kernel rebuild.
        atomic_write(&staging.join("genome/engine/vita.wasm"), &wasm_bytes)?;
    }

    if kind == CoreBuildKind::Engine {
        return Ok(CoreBuildArtifact::EngineOnly);
    }

    let use_release = match std::env::var("EVOLUTIO_REBUILD_PROFILE").ok().as_deref() {
        Some("debug") => false,
        Some("release") => true,
        _ => !cfg!(debug_assertions),
    };
    let profile_dir = if use_release { "release" } else { "debug" };
    // Ensure Cargo never returns a stale cached binary when rebuilding older-mtime source trees
    // in a shared target directory: invalidate only the workspace crate fingerprints while
    // preserving third-party dependency caches.
    invalidate_workspace_crate_cache(&target_dir.join(profile_dir), "evolutio");
    invalidate_workspace_crate_cache(&target_dir.join(profile_dir), "vita");

    let kernel_args: Vec<&str> = if use_release {
        vec!["build", "-p", "evolutio", "--release"]
    } else {
        vec!["build", "-p", "evolutio"]
    };
    run_cargo(
        staging,
        target_dir,
        data_dir,
        content_hash,
        tc,
        &kernel_args,
        &cancel,
    )
    .await?;

    let exe_name = if cfg!(windows) {
        "evolutio.exe"
    } else {
        "evolutio"
    };
    let built_bin = target_dir.join(profile_dir).join(exe_name);
    if !built_bin.is_file() {
        return Err("The core build finished without producing the evolutio binary.".to_string());
    }

    let core_id = format!("core-{}", random_hex(5));
    let dest_bin = core_binary_path(data_dir, &core_id);
    if let Some(parent) = dest_bin.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create core dir: {e}"))?;
    }
    fs::copy(&built_bin, &dest_bin).map_err(|e| format!("copy rebuilt core: {e}"))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&dest_bin, fs::Permissions::from_mode(0o755));
    }

    // Step 4 of docs/ARCHITECTURE.md: run `--self-test` on the newly built binary!
    let self_test = tokio::select! {
        _ = cancel.cancelled() => {
            let _ = fs::remove_dir_all(dest_bin.parent().unwrap_or(data_dir));
            return Err("Stopped.".to_string());
        }
        out = tokio::process::Command::new(&dest_bin)
            .arg("--self-test")
            .env("EVOLUTIO_CORE_CHILD", "1")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .output() => out.map_err(|e| format!("Could not run self-test on rebuilt core: {e}"))?,
    };
    let stdout = String::from_utf8_lossy(&self_test.stdout);
    let stderr = String::from_utf8_lossy(&self_test.stderr);
    if !self_test.status.success() || !stdout.contains("self-test ok") {
        let _ = fs::remove_dir_all(dest_bin.parent().unwrap_or(data_dir));
        let detail = trim_compiler_errors(&format!("{stdout}\n{stderr}"), 2048);
        return Err(format!("Rebuilt core failed --self-test:\n{detail}"));
    }

    Ok(CoreBuildArtifact::Kernel { core_id })
}

/// Removes Cargo fingerprint and final output entries for a single workspace crate inside
/// `profile_dir` so builds depend strictly on staged content, never on file timestamps.
fn invalidate_workspace_crate_cache(profile_dir: &Path, crate_name: &str) {
    let prefix = format!("{crate_name}-");
    let lib_prefix = format!("lib{crate_name}-");
    for sub in [".fingerprint", "build", "deps"] {
        let dir = profile_dir.join(sub);
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let name = entry.file_name();
            let s = name.to_string_lossy();
            if s.starts_with(&prefix) || s.starts_with(&lib_prefix) {
                let p = entry.path();
                if p.is_dir() {
                    let _ = fs::remove_dir_all(p);
                } else {
                    let _ = fs::remove_file(p);
                }
            }
        }
    }
    for file in [
        crate_name.to_string(),
        format!("{crate_name}.exe"),
        format!("{crate_name}.wasm"),
        format!("{crate_name}.d"),
    ] {
        let _ = fs::remove_file(profile_dir.join(file));
    }
}

fn build_remapped_rustflags(
    staging: &Path,
    target_dir: &Path,
    data_dir: &Path,
    tc: &ToolchainInfo,
) -> String {
    let mut flags: Vec<String> = Vec::new();
    if let Ok(encoded) = std::env::var("CARGO_ENCODED_RUSTFLAGS")
        && !encoded.is_empty()
    {
        flags.extend(encoded.split('\x1f').map(String::from));
    } else if let Ok(raw) = std::env::var("RUSTFLAGS") {
        flags.extend(raw.split_whitespace().map(String::from));
    }

    let mut pairs: Vec<(PathBuf, &'static str)> = Vec::new();
    // Least-specific prefixes first, most-specific last (rustc applies the last matching remap).
    if let Some(home) = dirs::home_dir() {
        pairs.push((home, "/user"));
    }
    if let Ok(ch) = std::env::var("CARGO_HOME")
        && !ch.trim().is_empty()
    {
        pairs.push((PathBuf::from(ch), "/cargo"));
    }
    if let Ok(rh) = std::env::var("RUSTUP_HOME")
        && !rh.trim().is_empty()
    {
        pairs.push((PathBuf::from(rh), "/rustup"));
    }
    let private_root = data_dir.join("toolchain");
    let private_cargo_dir = private_root.join("cargo");
    let private_rustup_dir = private_root.join("rustup");
    pairs.push((private_cargo_dir.clone(), "/cargo"));
    pairs.push((private_rustup_dir.clone(), "/rustup"));
    pairs.push((private_root.clone(), "/toolchain"));
    let (rh_opt, ch_opt) = if tc.source == "private" {
        (
            Some(private_rustup_dir.as_path()),
            Some(private_cargo_dir.as_path()),
        )
    } else {
        (None, None)
    };
    if let Some(sysroot) = probe_rustc_sysroot(Path::new(&tc.cargo_path), rh_opt, ch_opt) {
        pairs.push((sysroot, "/rustc"));
    }
    pairs.push((data_dir.to_path_buf(), "/evolutio-data"));
    pairs.push((target_dir.to_path_buf(), "/target"));
    pairs.push((staging.to_path_buf(), "/evolutio"));

    let mut seen: BTreeSet<String> = BTreeSet::new();
    for (p, alias) in pairs {
        let mut variants = vec![p.clone()];
        if let Ok(canon) = fs::canonicalize(&p)
            && canon != p
        {
            variants.push(canon);
        }
        for v in variants {
            let s = v.to_string_lossy().into_owned();
            if s.is_empty() {
                continue;
            }
            let arg = format!("--remap-path-prefix={s}={alias}");
            if seen.insert(arg.clone()) {
                flags.push(arg);
            }
        }
    }

    flags.join("\x1f")
}

async fn run_cargo(
    staging: &Path,
    target_dir: &Path,
    data_dir: &Path,
    content_hash: &str,
    tc: &ToolchainInfo,
    args: &[&str],
    cancel: &CancellationToken,
) -> Result<(), String> {
    let encoded_flags = build_remapped_rustflags(staging, target_dir, data_dir, tc);
    let mut cmd = tokio::process::Command::new(&tc.cargo_path);
    cmd.current_dir(staging)
        .args(args)
        .env("CARGO_TARGET_DIR", target_dir)
        .env("EVOLUTIO_BUILD_CONTENT_HASH", content_hash)
        .env("CARGO_ENCODED_RUSTFLAGS", &encoded_flags)
        .env_remove("RUSTFLAGS")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if tc.source == "private" {
        let root = data_dir.join("toolchain");
        let bin_dir = root.join("cargo").join("bin");
        let mut paths = vec![bin_dir];
        if let Some(existing) = std::env::var_os("PATH") {
            paths.extend(std::env::split_paths(&existing));
        }
        if let Ok(joined) = std::env::join_paths(paths) {
            cmd.env("PATH", joined);
        }
        cmd.env("RUSTUP_HOME", root.join("rustup"))
            .env("CARGO_HOME", root.join("cargo"))
            .env("RUSTUP_TOOLCHAIN", RUST_TOOLCHAIN_VERSION)
            .env_remove("RUSTC")
            .env_remove("CARGO");
    }

    let output = tokio::select! {
        _ = cancel.cancelled() => return Err("Stopped.".to_string()),
        out = cmd.output() => out.map_err(|e| format!("Could not start Rust compiler: {e}"))?,
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let combined = if stderr.trim().is_empty() {
            stdout.into_owned()
        } else {
            stderr.into_owned()
        };
        return Err(trim_compiler_errors(&combined, MAX_COMPILER_DIAG_BYTES));
    }
    Ok(())
}

/// Writes the shipped `genome/` files (NEVER the player's or candidate's `genome/`) plus the
/// candidate's `core/` files into a clean Cargo workspace staging folder with fresh file
/// timestamps. When `expected_core_hashes` is provided, verifies right before building that every
/// staged `core/` file matches the exact approved hashes (Decision D2).
fn prepare_workspace_staging(
    candidate_dir: &Path,
    staging: &Path,
    expected_core_hashes: Option<&BTreeMap<String, String>>,
) -> Result<String, String> {
    let _ = fs::remove_dir_all(staging);
    fs::create_dir_all(staging.join("genome"))
        .map_err(|e| format!("create staging genome: {e}"))?;
    fs::create_dir_all(staging.join("core")).map_err(|e| format!("create staging core: {e}"))?;

    let mut staged_hashes: BTreeMap<String, String> = BTreeMap::new();
    let mut staged_core_hashes: BTreeMap<String, String> = BTreeMap::new();

    // Decision D2: Stage ONLY the shipped `genome/` files, NEVER the player's `genome/`.
    let shipped = embedded_initial_tree()?;
    for (rel, bytes) in shipped {
        if rel.starts_with("core/") {
            continue;
        }
        let dest = resolve_under_root_no_symlinks(&staging.join("genome"), &rel)
            .map_err(|e| e.to_string())?;
        if let Some(p) = dest.parent() {
            fs::create_dir_all(p).map_err(|e| format!("mkdir {}: {e}", p.display()))?;
        }
        fs::write(&dest, &bytes).map_err(|e| format!("write shipped {rel}: {e}"))?;
        staged_hashes.insert(format!("genome/{rel}"), sha256_hex(&bytes));
    }

    // Stage ONLY `core/` from candidate_dir.
    let cand_core = candidate_dir.join("core");
    if !cand_core.is_dir() {
        return Err("Candidate is missing core/.".to_string());
    }
    copy_core_tree_filtered(
        candidate_dir,
        &cand_core,
        staging,
        &mut staged_hashes,
        &mut staged_core_hashes,
    )?;

    let core_cargo = candidate_dir.join("core/Cargo.toml");
    if !core_cargo.is_file() {
        return Err("Candidate is missing core/Cargo.toml.".to_string());
    }
    let cargo_bytes = fs::read(&core_cargo).map_err(|e| format!("read core/Cargo.toml: {e}"))?;
    let cargo_sha = sha256_hex(&cargo_bytes);
    fs::write(staging.join("Cargo.toml"), &cargo_bytes)
        .map_err(|e| format!("stage workspace Cargo.toml: {e}"))?;
    staged_hashes.insert("Cargo.toml".to_string(), cargo_sha.clone());
    staged_core_hashes.insert("core/Cargo.toml".to_string(), cargo_sha);

    let core_lock = candidate_dir.join("core/Cargo.lock");
    if core_lock.is_file()
        && let Ok(lock_bytes) = fs::read(&core_lock)
    {
        let lock_sha = sha256_hex(&lock_bytes);
        let _ = fs::write(staging.join("Cargo.lock"), &lock_bytes);
        staged_hashes.insert("Cargo.lock".to_string(), lock_sha.clone());
        staged_core_hashes.insert("core/Cargo.lock".to_string(), lock_sha);
    }

    // Decision D2: Refuse immediately if anything under `core/` changed after permission was asked.
    if let Some(expected) = expected_core_hashes
        && staged_core_hashes != *expected
    {
        let _ = fs::remove_dir_all(staging);
        return Err(
            "Core files changed after permission was requested, so the build was refused."
                .to_string(),
        );
    }

    let mut hasher = Sha256::new();
    for (k, v) in staged_hashes {
        hasher.update(k.as_bytes());
        hasher.update(b"\0");
        hasher.update(v.as_bytes());
        hasher.update(b"\n");
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    Ok(out)
}

fn copy_core_tree_filtered(
    root: &Path,
    dir: &Path,
    staging: &Path,
    staged_hashes: &mut BTreeMap<String, String>,
    staged_core_hashes: &mut BTreeMap<String, String>,
) -> Result<(), String> {
    let rd = fs::read_dir(dir).map_err(|e| format!("read {}: {e}", dir.display()))?;
    for entry in rd.flatten() {
        let name = entry.file_name();
        let name_s = name.to_string_lossy();
        if is_ignored_worktree_name(&name_s) || name_s == "target" {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            copy_core_tree_filtered(root, &path, staging, staged_hashes, staged_core_hashes)?;
        } else if meta.is_file() {
            let rel = path
                .strip_prefix(root)
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .replace('\\', "/");
            if !rel.starts_with("core/") || rel == "core/Cargo.toml" || rel == "core/Cargo.lock" {
                continue;
            }
            let dest = resolve_under_root_no_symlinks(staging, &rel).map_err(|e| e.to_string())?;
            if let Some(p) = dest.parent() {
                fs::create_dir_all(p).map_err(|e| format!("mkdir {}: {e}", p.display()))?;
            }
            let bytes = fs::read(&path).map_err(|e| format!("read {rel}: {e}"))?;
            // Write fresh bytes (never preserve stale mtime) so cargo sees current content.
            fs::write(&dest, &bytes).map_err(|e| format!("write {rel}: {e}"))?;
            let sha = sha256_hex(&bytes);
            staged_hashes.insert(rel.clone(), sha.clone());
            staged_core_hashes.insert(rel, sha);
        }
    }
    Ok(())
}

/// Strips noisy cargo progress lines and keeps the useful compiler error diagnostics within `max_bytes`.
pub fn trim_compiler_errors(raw: &str, max_bytes: usize) -> String {
    let mut kept = Vec::new();
    for line in raw.lines() {
        let t = line.trim_start();
        if t.starts_with("Compiling ")
            || t.starts_with("Checking ")
            || t.starts_with("Downloading ")
            || t.starts_with("Downloaded ")
            || t.starts_with("Updating ")
            || t.starts_with("Fresh ")
            || t.starts_with("Locking ")
            || t.starts_with("Blocking waiting for file lock")
        {
            continue;
        }
        kept.push(line);
    }
    let joined = kept.join("\n").trim().to_string();
    if joined.len() <= max_bytes {
        return joined;
    }
    let mut out = String::new();
    for line in joined.lines() {
        if out.len() + line.len() + 1 > max_bytes.saturating_sub(80) {
            out.push_str("\n... (compiler output trimmed; fix the first errors above)");
            break;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn staging_never_follows_links() {
        let tmp = tempfile::TempDir::new().unwrap();
        let cand = tmp.path().join("candidate");
        let outside = tmp.path().join("outside");
        fs::create_dir_all(cand.join("core/vita/src")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(cand.join("core/Cargo.toml"), "[workspace]\n").unwrap();
        fs::write(cand.join("core/vita/src/lib.rs"), "// mine\n").unwrap();
        fs::write(outside.join("other.rs"), "// not named in the request\n").unwrap();
        std::os::unix::fs::symlink(
            outside.join("other.rs"),
            cand.join("core/vita/src/linked.rs"),
        )
        .unwrap();
        std::os::unix::fs::symlink(&outside, cand.join("core/vita/src/linked")).unwrap();

        let staging = tmp.path().join("staging");
        prepare_workspace_staging(&cand, &staging, None).unwrap();
        assert!(staging.join("core/vita/src/lib.rs").is_file());
        assert!(!staging.join("core/vita/src/linked.rs").exists());
        assert!(!staging.join("core/vita/src/linked").exists());
    }

    #[cfg(unix)]
    #[test]
    fn small_programs_have_a_time_limit() {
        let sh = |script: &str| {
            let mut c = Command::new("sh");
            c.args(["-c", script]);
            c
        };
        assert_eq!(
            first_line_within(sh("echo /some/where"), Duration::from_secs(20)).as_deref(),
            Some("/some/where")
        );
        assert_eq!(
            first_line_within(sh("exit 1"), Duration::from_secs(20)),
            None
        );
        let t0 = Instant::now();
        assert_eq!(
            first_line_within(sh("exec sleep 60"), Duration::from_millis(300)),
            None
        );
        assert!(t0.elapsed() < Duration::from_secs(20));
    }
}
